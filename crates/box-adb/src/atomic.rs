//! Atomic local file replacement (used for screenshots and other artifacts).

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Write `data` to `path` through a unique temporary sibling file and an atomic rename.
///
/// The temporary file name includes the process id, a monotonic counter and a
/// nanosecond timestamp, and is opened with `create_new` so concurrent writers
/// cannot collide with each other and a pre-planted symlink cannot redirect the
/// write. On error the temporary file is removed and the previous destination
/// is left untouched.
pub fn write_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .ok_or_else(|| format!("invalid output path: {}", path.display()))?
        .to_string_lossy()
        .into_owned();
    let (tmp, mut file) = create_temp_sibling(dir, &file_name)?;

    let write_result = (|| -> Result<(), String> {
        file.write_all(data)
            .map_err(|e| format!("write {}: {e}", tmp.display()))?;
        file.sync_all()
            .map_err(|e| format!("sync {}: {e}", tmp.display()))?;
        Ok(())
    })();
    if let Err(error) = write_result {
        let _ = fs::remove_file(&tmp);
        return Err(error);
    }
    drop(file);
    if let Err(error) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!(
            "rename {} -> {}: {error}",
            tmp.display(),
            path.display()
        ));
    }
    Ok(())
}

fn create_temp_sibling(dir: &Path, file_name: &str) -> Result<(PathBuf, File), String> {
    let mut last_error = String::new();
    for _ in 0..16 {
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default();
        let tmp = dir.join(format!(
            ".{file_name}.tmp-{}-{counter}-{nanos}",
            std::process::id()
        ));
        match OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(file) => return Ok((tmp, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                last_error = error.to_string();
            }
            Err(error) => return Err(format!("create {}: {error}", tmp.display())),
        }
    }
    Err(format!(
        "could not create a unique temporary file in {}: {last_error}",
        dir.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::Barrier;

    fn tmp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "box-atomic-{}-{name}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or_default()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn write_atomic_replaces_file_and_leaves_no_temp() {
        let dir = tmp_dir("replace");
        let path = dir.join("shot.jpg");
        fs::write(&path, b"old").unwrap();
        write_atomic(&path, b"new-bytes").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new-bytes");
        let entries: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["shot.jpg".to_owned()]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn concurrent_writers_do_not_collide() {
        const WRITERS: usize = 8;
        let dir = tmp_dir("concurrent");
        let path = Arc::new(dir.join("shot.jpg"));
        let barrier = Arc::new(Barrier::new(WRITERS));
        let handles: Vec<_> = (0..WRITERS)
            .map(|index| {
                let path = Arc::clone(&path);
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    let payload = format!("writer-{index}").into_bytes();
                    barrier.wait();
                    write_atomic(&path, &payload).map(|()| payload)
                })
            })
            .collect();
        let payloads: Vec<Vec<u8>> = handles
            .into_iter()
            .map(|handle| handle.join().unwrap().unwrap())
            .collect();
        let final_bytes = fs::read(path.as_path()).unwrap();
        assert!(
            payloads.contains(&final_bytes),
            "final bytes {:?} must be one complete writer payload",
            String::from_utf8_lossy(&final_bytes)
        );
        let entries: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["shot.jpg".to_owned()]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn invalid_path_is_rejected() {
        assert!(write_atomic(Path::new(""), b"x").is_err());
    }
}
