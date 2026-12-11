use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Fully writes and syncs a destination-local stage, then publishes it without
/// overwriting existing files. Final names never expose partially written bytes.
pub fn write_unique_sibling(input: &Path, suffix: &str, bytes: &[u8]) -> io::Result<PathBuf> {
    let stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("image");
    let extension = input.extension().and_then(|s| s.to_str()).unwrap_or("png");
    write_numbered(bytes, |index| {
        let number = if index == 1 {
            String::new()
        } else {
            format!("-{index}")
        };
        input.with_file_name(format!("{stem}{suffix}{number}.{extension}"))
    })
}

fn write_numbered(bytes: &[u8], candidate: impl Fn(u64) -> PathBuf) -> io::Result<PathBuf> {
    publish_numbered(candidate, |file| file.write_all(bytes))
}

fn publish_numbered(
    candidate: impl Fn(u64) -> PathBuf,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<PathBuf> {
    let first = candidate(1);
    let folder = first
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut stage = tempfile::Builder::new()
        .prefix(".squo-publish-")
        .suffix(".tmp")
        .tempfile_in(folder)?;
    write(stage.as_file_mut())?;
    stage.as_file().sync_all()?;

    for index in 1..=u64::MAX {
        let path = candidate(index);
        // Keep the complete stage across name collisions. Never reserve the
        // final path with an empty file, even when another publisher races us.
        match stage.persist_noclobber(&path) {
            Ok(_) => return Ok(path),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                stage = error.file;
            }
            Err(error) => return Err(error.error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "No available output filename",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn final_name_is_absent_until_the_entire_stage_is_written() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("output.png");
        let path = publish_numbered(
            |_| target.clone(),
            |file| {
                file.write_all(b"first half")?;
                assert!(!target.exists());
                file.write_all(b" and second half")?;
                assert!(!target.exists());
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(path, target);
        assert_eq!(fs::read(&target).unwrap(), b"first half and second half");
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn interrupted_stage_write_leaves_no_output_or_temporary_file() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("output.png");
        let error = publish_numbered(
            |_| target.clone(),
            |file| {
                file.write_all(b"partial")?;
                Err(io::Error::other("injected write failure"))
            },
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Other);
        assert!(!target.exists());
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
    }

    #[test]
    fn collisions_created_during_staging_are_never_overwritten() {
        let directory = tempfile::tempdir().unwrap();
        let first = directory.path().join("output.png");
        let next = directory.path().join("output-2.png");
        let path = publish_numbered(
            |index| {
                if index == 1 {
                    first.clone()
                } else {
                    next.clone()
                }
            },
            |file| {
                file.write_all(b"complete output")?;
                fs::write(&first, b"concurrent output")
            },
        )
        .unwrap();
        assert_eq!(path, next);
        assert_eq!(fs::read(first).unwrap(), b"concurrent output");
        assert_eq!(fs::read(next).unwrap(), b"complete output");
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 2);
    }

    #[test]
    fn failed_publication_cleans_the_stage_and_keeps_existing_outputs() {
        let directory = tempfile::tempdir().unwrap();
        let occupied = directory.path().join("existing.png");
        fs::write(&occupied, b"existing").unwrap();
        let error = write_numbered(b"complete output", |index| {
            if index == 1 {
                occupied.clone()
            } else {
                directory.path().join("missing/output.png")
            }
        })
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert_eq!(fs::read(occupied).unwrap(), b"existing");
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn reserves_names_and_preserves_existing_outputs_past_the_old_limit() {
        let directory = tempfile::tempdir().unwrap();
        let occupied = directory.path().join("existing.png");
        let next = directory.path().join("new.png");
        fs::write(&occupied, b"existing").unwrap();
        let result = write_numbered(b"new", |index| {
            if index <= 10_000 {
                occupied.clone()
            } else {
                next.clone()
            }
        })
        .unwrap();
        assert_eq!(result, next);
        assert_eq!(fs::read(occupied).unwrap(), b"existing");
        assert_eq!(fs::read(next).unwrap(), b"new");
    }

    #[test]
    fn concurrent_writers_keep_every_output_and_the_source() {
        let directory = tempfile::tempdir().unwrap();
        let input = directory.path().join("image.jpeg");
        fs::write(&input, b"source").unwrap();
        let paths = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..8)
                .map(|value| {
                    let input = &input;
                    scope.spawn(move || {
                        let path = write_unique_sibling(input, ".squo", &[value]).unwrap();
                        assert_eq!(fs::read(&path).unwrap(), [value]);
                        path
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap())
                .collect::<std::collections::HashSet<_>>()
        });
        assert_eq!(paths.len(), 8);
        assert!(paths.contains(&directory.path().join("image.squo.jpeg")));
        assert!(paths.contains(&directory.path().join("image.squo-8.jpeg")));
        assert_eq!(fs::read(input).unwrap(), b"source");
    }
}
