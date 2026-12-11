use squo_core::detect_path_kind;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Default)]
pub(super) struct Discovery {
    pub files: Vec<PathBuf>,
    pub errors: Vec<(PathBuf, String)>,
    seen: HashSet<PathBuf>,
}

/// Preserve argument order and sort each directory. Resolve duplicate file paths
/// before execution. Discovered links (including Windows junctions) are skipped.
pub(super) fn discover(paths: &[PathBuf], recursive: bool, cancelled: &AtomicBool) -> Discovery {
    let mut result = Discovery::default();
    for path in paths {
        result.visit(path, recursive, true, cancelled);
    }
    result
}

impl Discovery {
    fn visit(&mut self, path: &Path, recursive: bool, explicit: bool, cancelled: &AtomicBool) {
        if cancelled.load(Ordering::Acquire) {
            return;
        }
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) => {
                self.errors.push((path.into(), error.to_string()));
                return;
            }
        };
        if is_link(&metadata) {
            if explicit {
                self.errors
                    .push((path.into(), "Links are not supported as inputs".to_string()));
            }
            return;
        }
        if metadata.is_dir() {
            let entries = match fs::read_dir(path) {
                Ok(entries) => entries,
                Err(error) => {
                    self.errors.push((path.into(), error.to_string()));
                    return;
                }
            };
            let mut children = Vec::new();
            for entry in entries {
                if cancelled.load(Ordering::Acquire) {
                    return;
                }
                match entry {
                    Ok(entry) => children.push(entry.path()),
                    Err(error) => self.errors.push((path.into(), error.to_string())),
                }
            }
            children.sort();
            for child in children {
                match fs::symlink_metadata(&child) {
                    Ok(metadata) if metadata.is_dir() && !recursive => {}
                    _ => self.visit(&child, recursive, false, cancelled),
                }
            }
        } else if metadata.is_file() {
            match detect_path_kind(path).filter(|kind| kind.is_supported()) {
                Some(_) => match fs::canonicalize(path) {
                    Ok(canonical) => {
                        if self.seen.insert(canonical.clone()) {
                            self.files.push(path.to_path_buf());
                        }
                    }
                    Err(error) => self.errors.push((path.into(), error.to_string())),
                },
                None if explicit => match fs::canonicalize(path) {
                    Ok(canonical) => {
                        if self.seen.insert(canonical) {
                            self.files.push(path.to_path_buf());
                        }
                    }
                    Err(error) => self.errors.push((path.into(), error.to_string())),
                },
                None => {}
            }
        } else if explicit {
            self.errors.push((
                path.into(),
                "Input is not a regular file or folder".to_string(),
            ));
        }
    }
}

fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn discover(paths: &[PathBuf], recursive: bool) -> Discovery {
        super::discover(paths, recursive, &AtomicBool::new(false))
    }
    #[test]
    fn sorted_top_level_inputs_are_deduplicated_and_recursion_is_explicit() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("nested")).unwrap();
        for name in ["b.png", "a.jpg", "notes.txt", "nested/c.png"] {
            fs::write(dir.path().join(name), b"input").unwrap();
        }
        let paths = vec![dir.path().into(), dir.path().join("a.jpg")];
        let top = discover(&paths, false);
        assert!(top.errors.is_empty());
        assert_eq!(
            top.files
                .iter()
                .map(|path| path.file_name().unwrap().to_str().unwrap())
                .collect::<Vec<_>>(),
            ["a.jpg", "b.png"]
        );
        assert_eq!(discover(&paths, true).files.len(), 3);
    }
    #[cfg(windows)]
    #[test]
    fn recursion_does_not_follow_directory_junctions() {
        let dir = tempfile::tempdir().unwrap();
        let linked = dir.path().join("loop");
        let status = std::process::Command::new("cmd.exe")
            .args(["/c", "mklink", "/J"])
            .arg(&linked)
            .arg(dir.path())
            .output()
            .unwrap();
        assert!(
            status.status.success(),
            "junction creation failed: {} {}",
            String::from_utf8_lossy(&status.stdout),
            String::from_utf8_lossy(&status.stderr)
        );
        fs::write(dir.path().join("a.png"), b"input").unwrap();
        assert_eq!(discover(&[dir.path().into()], true).files.len(), 1);
        assert_eq!(
            discover(std::slice::from_ref(&linked), true).errors.len(),
            1
        );
        fs::remove_dir(linked).unwrap();
    }
}
