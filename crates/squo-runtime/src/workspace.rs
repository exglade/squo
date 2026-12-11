//! Private, leased staging directories. Cleanup is best effort and never based
//! on age: active parent/worker leases and uncertain directories are preserved.
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};

pub fn default_root() -> PathBuf {
    #[cfg(unix)]
    // Unix temp roots can be shared across users; the writable guard must not be.
    let namespace = format!("squo-{}", unsafe { libc::geteuid() });
    #[cfg(not(unix))]
    let namespace = "squo";
    std::env::temp_dir().join(namespace).join("jobs")
}

/// Field order closes the lease before TempDir attempts Windows cleanup.
#[derive(Debug)]
pub struct JobWorkspace {
    _lease: File,
    directory: tempfile::TempDir,
}

impl JobWorkspace {
    pub fn create() -> std::io::Result<Self> {
        Self::create_in(&default_root())
    }

    /// Custom roots also support destination-local atomic publication stages.
    pub fn create_in(root: &Path) -> std::io::Result<Self> {
        fs::create_dir_all(root)?;
        let guard = workspace_guard(root)?;
        guard.lock()?;
        let mut builder = tempfile::Builder::new();
        builder.prefix("job-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let directory = builder.tempdir_in(root)?;
        let lease = OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(directory.path().join("lease.lock"))?;
        lease.lock_shared()?;
        Ok(Self {
            _lease: lease,
            directory,
        })
    }

    pub fn path(&self) -> &Path {
        self.directory.path()
    }

    pub fn lease_path(&self) -> PathBuf {
        self.path().join("lease.lock")
    }
}

/// Remove at most 64 abandoned workspaces. Enumeration skips live/uncertain
/// entries without consuming that budget, so they cannot starve recovery.
/// Only known, unlocked workspaces immediately beneath the resolved root may
/// be deleted. Busy recovery guards are skipped.
pub fn cleanup_abandoned(root: &Path) -> std::io::Result<usize> {
    if !root.exists() {
        return Ok(0);
    }
    let guard = workspace_guard(root)?;
    if guard.try_lock().is_err() {
        return Ok(0);
    }
    let canonical_root = fs::canonicalize(root)?;
    let mut removed = 0;
    for entry in fs::read_dir(root)?.flatten() {
        if !entry.file_name().to_string_lossy().starts_with("job-")
            || !entry
                .file_type()
                .is_ok_and(|kind| kind.is_dir() && !kind.is_symlink())
        {
            continue;
        }
        let path = entry.path();
        // Verify the resolved absolute target before any recursive deletion.
        let Ok(target) = fs::canonicalize(&path) else {
            continue;
        };
        if target.parent() != Some(canonical_root.as_path())
            || target.file_name() != Some(entry.file_name().as_os_str())
        {
            continue;
        }
        let Ok(lease) = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path.join("lease.lock"))
        else {
            continue;
        };
        if lease.try_lock().is_err() {
            continue;
        }
        drop(lease);
        if fs::remove_dir_all(&target).is_ok() {
            removed += 1;
            if removed == 64 {
                break;
            }
        }
    }
    Ok(removed)
}

fn workspace_guard(root: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root.join("workspaces.lock"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_preserves_live_and_uncertain_workspaces_and_recovers_abandoned_jobs() {
        let root = tempfile::tempdir().unwrap();
        let live = JobWorkspace::create_in(root.path()).unwrap();
        fs::write(live.path().join("output.png"), b"active").unwrap();
        let JobWorkspace {
            _lease: parent,
            directory,
        } = JobWorkspace::create_in(root.path()).unwrap();
        let abandoned = directory.keep();
        let worker = OpenOptions::new()
            .read(true)
            .write(true)
            .open(abandoned.join("lease.lock"))
            .unwrap();
        worker.lock_shared().unwrap();
        let uncertain = root.path().join("job-uncertain");
        fs::create_dir(&uncertain).unwrap();
        fs::write(uncertain.join("keep"), b"unknown owner").unwrap();
        assert_eq!(cleanup_abandoned(root.path()).unwrap(), 0);
        drop(parent);
        assert_eq!(
            cleanup_abandoned(root.path()).unwrap(),
            0,
            "worker lease survives parent loss"
        );
        drop(worker);
        assert_eq!(cleanup_abandoned(root.path()).unwrap(), 1);
        assert!(!abandoned.exists());
        assert!(live.path().join("output.png").exists());
        assert!(uncertain.join("keep").exists());
        let live_path = live.path().to_owned();
        drop(live);
        assert!(!live_path.exists());
    }

    #[test]
    fn recovery_skips_a_busy_guard_and_unknown_files() {
        let root = tempfile::tempdir().unwrap();
        let guard = workspace_guard(root.path()).unwrap();
        guard.lock().unwrap();
        assert_eq!(cleanup_abandoned(root.path()).unwrap(), 0);
        drop(guard);
        fs::write(root.path().join("job-file"), b"unknown file").unwrap();
        assert_eq!(cleanup_abandoned(root.path()).unwrap(), 0);
        assert_eq!(
            fs::read(root.path().join("job-file")).unwrap(),
            b"unknown file"
        );
    }

    #[test]
    fn recovery_reaches_past_live_entries_and_bounds_deletions() {
        let root = tempfile::tempdir().unwrap();
        for _ in 0..130 {
            let JobWorkspace { _lease, directory } = JobWorkspace::create_in(root.path()).unwrap();
            let _ = directory.keep();
        }
        // Protect the exact prefix the old entry budget would keep revisiting.
        let live: Vec<_> = fs::read_dir(root.path())
            .unwrap()
            .take(64)
            .map(Result::unwrap)
            .filter(|entry| entry.file_type().unwrap().is_dir())
            .map(|entry| {
                let lease = OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(entry.path().join("lease.lock"))
                    .unwrap();
                lease.lock_shared().unwrap();
                (entry.path(), lease)
            })
            .collect();
        assert_eq!(cleanup_abandoned(root.path()).unwrap(), 64);
        assert_eq!(
            cleanup_abandoned(root.path()).unwrap(),
            130 - live.len() - 64
        );
        assert_eq!(cleanup_abandoned(root.path()).unwrap(), 0);
        assert!(live.iter().all(|(path, _)| path.exists()));
    }
}
