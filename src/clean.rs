use crate::fsutil::{is_reparse, is_strictly_inside, lexical_normalize};
use crate::model::{
    Category, CategoryStat, CleanProgress, CleanReport, DeleteScope, LocationHit, SkippedFile,
};
use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use walkdir::WalkDir;

const STORED_SKIPS: usize = 30;

pub fn clean(
    drive: &str,
    locations: &[LocationHit],
    scan_elapsed: Duration,
    cancel: &AtomicBool,
    mut progress: impl FnMut(CleanProgress),
) -> CleanReport {
    let started = Instant::now();
    let bytes_found = locations
        .iter()
        .flat_map(|location| &location.entries)
        .map(|entry| entry.bytes)
        .sum();
    let bytes_selected = locations
        .iter()
        .flat_map(|location| &location.entries)
        .filter(|entry| entry.selected)
        .map(|entry| entry.bytes)
        .sum();
    let files_selected = locations
        .iter()
        .flat_map(|location| &location.entries)
        .filter(|entry| entry.selected)
        .count() as u64;
    let files_total: u64 = locations
        .iter()
        .flat_map(|location| &location.entries)
        .filter(|entry| entry.selected)
        .map(|entry| entry.paths.len() as u64)
        .sum();

    let mut files_done = 0u64;
    let mut files_deleted = 0u64;
    let mut files_skipped = 0u64;
    let mut bytes_freed = 0u64;
    let mut skips = Vec::new();
    let mut by_category: HashMap<Category, CategoryStat> = HashMap::new();
    let mut canceled = false;
    let mut emptied = Vec::<PathBuf>::new();

    'locations: for location in locations {
        for entry in &location.entries {
            if !entry.selected {
                continue;
            }
            for path in &entry.paths {
                if cancel.load(Ordering::Relaxed) {
                    canceled = true;
                    break 'locations;
                }
                let current = path.display().to_string();
                match delete_one(&location.scope, path) {
                    Ok(freed) => {
                        files_deleted += 1;
                        bytes_freed += freed;
                        let stat = by_category
                            .entry(location.category)
                            .or_insert(CategoryStat {
                                category: location.category,
                                bytes_freed: 0,
                                files_deleted: 0,
                            });
                        stat.bytes_freed += freed;
                        stat.files_deleted += 1;
                        if let DeleteScope::Contents(dir) = &location.scope {
                            if !emptied.iter().any(|existing| existing == dir) {
                                emptied.push(dir.clone());
                            }
                        }
                    }
                    Err(reason) => {
                        files_skipped += 1;
                        if skips.len() < STORED_SKIPS {
                            skips.push(SkippedFile {
                                path: current.clone(),
                                reason: reason.to_string(),
                            });
                        }
                    }
                }
                files_done += 1;
                if files_done.is_multiple_of(32) || files_done == files_total {
                    progress(CleanProgress {
                        files_done,
                        files_total,
                        current: current.clone(),
                        bytes_freed,
                    });
                }
            }
        }
    }

    if !canceled {
        for dir in emptied {
            remove_empty_dirs(&dir);
        }
    }

    let mut categories: Vec<_> = by_category.into_values().collect();
    categories.sort_by_key(|stat| stat.category.index());

    progress(CleanProgress {
        files_done,
        files_total,
        current: String::new(),
        bytes_freed,
    });

    CleanReport {
        drive: drive.to_owned(),
        canceled,
        scan_elapsed,
        clean_elapsed: started.elapsed(),
        bytes_found,
        bytes_selected,
        bytes_freed,
        files_selected,
        files_deleted,
        files_skipped,
        skips,
        categories,
    }
}

enum SkipReason {
    OutsideRoot,
    ReparsePoint,
    Missing,
    NotAFile,
    Io(String),
}

impl fmt::Display for SkipReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SkipReason::OutsideRoot => formatter.write_str("outside the cache folder"),
            SkipReason::ReparsePoint => formatter.write_str("link or junction"),
            SkipReason::Missing => formatter.write_str("already gone"),
            SkipReason::NotAFile => formatter.write_str("not a file"),
            SkipReason::Io(message) => formatter.write_str(message),
        }
    }
}

fn delete_one(scope: &DeleteScope, path: &Path) -> Result<u64, SkipReason> {
    if is_reparse(path) {
        return Err(SkipReason::ReparsePoint);
    }
    match scope {
        DeleteScope::File(file) => {
            if lexical_normalize(path) != lexical_normalize(file) {
                return Err(SkipReason::OutsideRoot);
            }
        }
        DeleteScope::Contents(root) => {
            if is_reparse(root) || !is_strictly_inside(root, path) {
                return Err(SkipReason::OutsideRoot);
            }
        }
    }

    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == ErrorKind::NotFound => return Err(SkipReason::Missing),
        Err(err) => return Err(SkipReason::Io(err.to_string())),
    };
    if !meta.is_file() || is_reparse(path) {
        return Err(if is_reparse(path) {
            SkipReason::ReparsePoint
        } else {
            SkipReason::NotAFile
        });
    }
    let len = meta.len();
    match fs::remove_file(path) {
        Ok(()) => Ok(len),
        Err(err) if err.kind() == ErrorKind::NotFound => Err(SkipReason::Missing),
        Err(err) => Err(SkipReason::Io(err.to_string())),
    }
}

fn remove_empty_dirs(root: &Path) {
    if is_reparse(root) {
        return;
    }
    let mut dirs = Vec::new();
    let walker = WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| entry.depth() == 0 || !is_reparse(entry.path()));
    for entry in walker.flatten() {
        if entry.depth() > 0 && entry.file_type().is_dir() && !is_reparse(entry.path()) {
            dirs.push(entry.path().to_path_buf());
        }
    }
    dirs.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
    for dir in dirs {
        if is_strictly_inside(root, &dir) {
            let _ = fs::remove_dir(&dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::clean;
    use crate::model::{environment_at, CleanEntry, DeleteScope};
    use crate::scan::scan_drive;
    use std::fs;
    use std::path::Path;
    use std::sync::atomic::AtomicBool;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn scratch() -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("eeraser-clean-{nanos}"));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn write(path: &Path, bytes: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn clean_deletes_only_selected_files_inside_the_cache() {
        let drive = scratch();
        let env = environment_at(&drive);
        let temp = env.profiles[0].temp.clone();
        write(&temp.join("nested").join("gone.tmp"), b"delete-me");
        write(&temp.join("keep.tmp"), b"keep");
        let outside = drive.join("outside.txt");
        write(&outside, b"outside");
        let secret = drive.join("secret.txt");
        write(&secret, b"secret");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&secret, temp.join("link")).unwrap();

        let mut result = scan_drive(&env, &drive, &AtomicBool::new(false), |_| {});
        let temp_hit = result
            .locations
            .iter_mut()
            .find(|location| location.label == "User temporary files")
            .unwrap();
        for entry in &mut temp_hit.entries {
            if entry.display_name == "keep.tmp" {
                entry.selected = false;
            }
        }
        temp_hit.entries.push(CleanEntry {
            display_name: "outside.txt".to_owned(),
            relative: "outside.txt".to_owned(),
            paths: vec![outside.clone()],
            bytes: 7,
            selected: true,
        });
        #[cfg(unix)]
        temp_hit.entries.push(CleanEntry {
            display_name: "link".to_owned(),
            relative: "link".to_owned(),
            paths: vec![temp.join("link")],
            bytes: 6,
            selected: true,
        });

        let report = clean(
            &result.drive,
            &result.locations,
            result.elapsed,
            &AtomicBool::new(false),
            |_| {},
        );

        assert!(!temp.join("nested").join("gone.tmp").exists());
        assert!(!temp.join("nested").exists());
        assert!(temp.join("keep.tmp").exists());
        assert!(temp.exists());
        assert!(outside.exists());
        assert_eq!(fs::read(&secret).unwrap(), b"secret");
        #[cfg(unix)]
        assert!(temp.join("link").exists());
        assert!(report.bytes_freed >= b"delete-me".len() as u64);
        assert!(report.files_skipped >= 1);
        assert!(report
            .skips
            .iter()
            .any(|skip| skip.path.ends_with("outside.txt")));

        let _ = fs::remove_dir_all(&drive);
    }

    #[test]
    fn clean_removes_a_recycle_pair_and_leaves_the_folder() {
        let drive = scratch();
        let env = environment_at(&drive);
        let bin = drive.join("$Recycle.Bin").join("S-1-5-21");
        write(&bin.join("desktop.ini"), b"ini");
        let mut info = Vec::new();
        info.extend_from_slice(&1i64.to_le_bytes());
        info.extend_from_slice(&5i64.to_le_bytes());
        info.extend_from_slice(&0i64.to_le_bytes());
        for unit in "C:\\notes.txt".encode_utf16() {
            info.extend_from_slice(&unit.to_le_bytes());
        }
        info.extend_from_slice(&0u16.to_le_bytes());
        write(&bin.join("$Inotes.txt"), &info);
        write(&bin.join("$Rnotes.txt"), b"notes");

        let mut result = scan_drive(&env, &drive, &AtomicBool::new(false), |_| {});
        let recycle = result
            .locations
            .iter_mut()
            .find(|location| location.label == "Recycle Bin")
            .unwrap();
        assert!(matches!(recycle.scope, DeleteScope::Contents(_)));
        for entry in &mut recycle.entries {
            entry.selected = true;
        }

        let report = clean(
            &result.drive,
            &result.locations,
            result.elapsed,
            &AtomicBool::new(false),
            |_| {},
        );
        assert!(!bin.join("$Inotes.txt").exists());
        assert!(!bin.join("$Rnotes.txt").exists());
        assert!(bin.join("desktop.ini").exists());
        assert!(drive.join("$Recycle.Bin").exists());
        assert!(report.files_deleted >= 2);
        assert!(report.categories.iter().any(|stat| stat.files_deleted >= 2));

        let _ = fs::remove_dir_all(&drive);
    }
}
