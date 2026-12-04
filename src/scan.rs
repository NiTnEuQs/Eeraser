use crate::catalog::{resolve_roots, ResolvedRoot, WalkKind};
use crate::fsutil::is_reparse;
use crate::model::{
    CleanEntry, DeleteScope, Environment, LocationHit, Safety, ScanProgress, ScanResult,
};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;
use walkdir::WalkDir;

pub fn scan_drive(
    env: &Environment,
    drive: &Path,
    cancel: &AtomicBool,
    mut progress: impl FnMut(ScanProgress),
) -> ScanResult {
    let started = Instant::now();
    let roots = resolve_roots(env, drive);
    let locations_total = roots.len();
    let mut locations = Vec::new();
    let mut files = 0u64;
    let mut bytes = 0u64;
    let mut canceled = false;

    for (index, root) in roots.into_iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            canceled = true;
            break;
        }
        progress(ScanProgress {
            locations_done: index,
            locations_total,
            current: root.label.clone(),
            files,
            bytes,
        });
        let location = scan_root(
            &root,
            cancel,
            index,
            locations_total,
            &mut files,
            &mut bytes,
            &mut progress,
        );
        if cancel.load(Ordering::Relaxed) {
            canceled = true;
        }
        if location.entries.is_empty() && location.warning.is_none() {
            if canceled {
                break;
            }
            continue;
        }
        locations.push(location);
        if canceled {
            break;
        }
    }

    locations.sort_by(|left, right| {
        left.category
            .index()
            .cmp(&right.category.index())
            .then_with(|| {
                left.label
                    .to_ascii_lowercase()
                    .cmp(&right.label.to_ascii_lowercase())
            })
    });

    progress(ScanProgress {
        locations_done: locations_total,
        locations_total,
        current: String::new(),
        files,
        bytes,
    });

    ScanResult {
        drive: drive.display().to_string(),
        locations,
        elapsed: started.elapsed(),
        canceled,
    }
}

fn scan_root(
    root: &ResolvedRoot,
    cancel: &AtomicBool,
    locations_done: usize,
    locations_total: usize,
    files: &mut u64,
    bytes: &mut u64,
    progress: &mut impl FnMut(ScanProgress),
) -> LocationHit {
    let mut warning = root.warning.clone();
    let entries = if warning.is_some() {
        Vec::new()
    } else {
        match root.walk {
            WalkKind::SingleFile => scan_single(root, files, bytes),
            WalkKind::TopFiles => scan_top(root, files, bytes, &mut warning),
            WalkKind::Recursive => {
                let mut tick = ScanTick {
                    cancel,
                    locations_done,
                    locations_total,
                    files,
                    bytes,
                    progress,
                };
                scan_recursive(root, &mut tick, &mut warning)
            }
            WalkKind::RecycleBin => scan_recycle(root, cancel, files, bytes, &mut warning),
        }
    };
    LocationHit {
        id: root.id.clone(),
        label: root.label.clone(),
        detail: root.detail.clone(),
        category: root.category,
        safety: root.safety,
        scope: root.scope.clone(),
        entries,
        warning,
    }
}

fn scan_single(root: &ResolvedRoot, files: &mut u64, bytes: &mut u64) -> Vec<CleanEntry> {
    let DeleteScope::File(path) = &root.scope else {
        return Vec::new();
    };
    match file_entry(path, path.parent(), root.safety) {
        Some(entry) => {
            *files += 1;
            *bytes += entry.bytes;
            vec![entry]
        }
        None => Vec::new(),
    }
}

fn scan_top(
    root: &ResolvedRoot,
    files: &mut u64,
    bytes: &mut u64,
    warning: &mut Option<String>,
) -> Vec<CleanEntry> {
    let directory = root.scope.path();
    let mut entries = Vec::new();
    let read = match fs::read_dir(directory) {
        Ok(read) => read,
        Err(err) => {
            *warning = Some(err.to_string());
            return entries;
        }
    };
    for item in read {
        let item = match item {
            Ok(item) => item,
            Err(err) => {
                warning.get_or_insert(err.to_string());
                continue;
            }
        };
        let path = item.path();
        if is_reparse(&path) || !root.filter.matches(&file_name(&path)) {
            continue;
        }
        if let Some(entry) = file_entry(&path, Some(directory), root.safety) {
            *files += 1;
            *bytes += entry.bytes;
            entries.push(entry);
        }
    }
    sort_entries(&mut entries);
    entries
}

struct ScanTick<'a> {
    cancel: &'a AtomicBool,
    locations_done: usize,
    locations_total: usize,
    files: &'a mut u64,
    bytes: &'a mut u64,
    progress: &'a mut dyn FnMut(ScanProgress),
}

fn scan_recursive(
    root: &ResolvedRoot,
    tick: &mut ScanTick<'_>,
    warning: &mut Option<String>,
) -> Vec<CleanEntry> {
    let directory = root.scope.path();
    let mut entries = Vec::new();
    let walker = WalkDir::new(directory)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| entry.depth() == 0 || !is_reparse(entry.path()));
    for item in walker {
        if tick.cancel.load(Ordering::Relaxed) {
            break;
        }
        let item = match item {
            Ok(item) => item,
            Err(err) => {
                warning.get_or_insert(err.to_string());
                continue;
            }
        };
        if item.depth() == 0 || !item.file_type().is_file() {
            continue;
        }
        let path = item.path();
        if is_reparse(path) || !root.filter.matches(&file_name(path)) {
            continue;
        }
        if let Some(entry) = file_entry(path, Some(directory), root.safety) {
            *tick.files += 1;
            *tick.bytes += entry.bytes;
            if tick.files.is_multiple_of(64) {
                let files = *tick.files;
                let bytes = *tick.bytes;
                (tick.progress)(ScanProgress {
                    locations_done: tick.locations_done,
                    locations_total: tick.locations_total,
                    current: root.label.clone(),
                    files,
                    bytes,
                });
            }
            entries.push(entry);
        }
    }
    sort_entries(&mut entries);
    entries
}

#[derive(Default)]
struct RecycleGroup {
    info: Option<PathBuf>,
    data: Option<PathBuf>,
}

fn scan_recycle(
    root: &ResolvedRoot,
    cancel: &AtomicBool,
    files: &mut u64,
    bytes: &mut u64,
    warning: &mut Option<String>,
) -> Vec<CleanEntry> {
    let directory = root.scope.path();
    let mut groups: BTreeMap<String, RecycleGroup> = BTreeMap::new();
    let walker = WalkDir::new(directory)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| entry.depth() == 0 || !is_reparse(entry.path()));
    for item in walker {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let item = match item {
            Ok(item) => item,
            Err(err) => {
                warning.get_or_insert(err.to_string());
                continue;
            }
        };
        if !item.file_type().is_file() {
            continue;
        }
        let name = item.file_name().to_string_lossy();
        if name.eq_ignore_ascii_case("desktop.ini") {
            continue;
        }
        let Some((key, role)) = recycle_role(&name) else {
            continue;
        };
        let group = groups.entry(key.to_owned()).or_default();
        match role {
            RecycleRole::Info => group.info = Some(item.path().to_path_buf()),
            RecycleRole::Data => group.data = Some(item.path().to_path_buf()),
        }
    }

    let mut entries = Vec::new();
    for (key, group) in groups {
        let info_bytes = group.info.as_ref().and_then(|path| fs::read(path).ok());
        let original = info_bytes.as_deref().and_then(recycle_original_path);
        let display_name = original
            .as_deref()
            .map(file_name_of_text)
            .unwrap_or_else(|| {
                group
                    .data
                    .as_deref()
                    .or(group.info.as_deref())
                    .map(file_name)
                    .unwrap_or(key)
            });
        let relative = original.unwrap_or_else(|| display_name.clone());
        let mut paths = Vec::new();
        if let Some(path) = group.info {
            paths.push(path);
        }
        let data_len = group.data.as_ref().and_then(|path| file_len(path));
        if let Some(path) = group.data {
            paths.push(path);
        }
        if paths.is_empty() {
            continue;
        }
        let size = data_len.unwrap_or_else(|| {
            info_bytes
                .as_deref()
                .and_then(recycle_file_size)
                .unwrap_or(0)
        });
        *files += 1;
        *bytes += size;
        entries.push(CleanEntry {
            display_name,
            relative,
            paths,
            bytes: size,
            selected: root.safety == Safety::Safe,
        });
    }
    sort_entries(&mut entries);
    entries
}

fn file_entry(path: &Path, root: Option<&Path>, safety: Safety) -> Option<CleanEntry> {
    if is_reparse(path) {
        return None;
    }
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let display_name = file_name(path);
    let relative = root
        .and_then(|root| path.strip_prefix(root).ok())
        .map(|path| path.display().to_string())
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| display_name.clone());
    Some(CleanEntry {
        display_name,
        relative,
        paths: vec![path.to_path_buf()],
        bytes: meta.len(),
        selected: safety == Safety::Safe,
    })
}

fn file_len(path: &Path) -> Option<u64> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.is_file() && !is_reparse(path) {
        Some(meta.len())
    } else {
        None
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn file_name_of_text(path: &str) -> String {
    path.rsplit(['\\', '/'])
        .find(|part| !part.is_empty())
        .unwrap_or(path)
        .to_owned()
}

fn sort_entries(entries: &mut [CleanEntry]) {
    entries.sort_by(|left, right| {
        left.relative
            .to_ascii_lowercase()
            .cmp(&right.relative.to_ascii_lowercase())
    });
}

#[derive(Clone, Copy)]
enum RecycleRole {
    Info,
    Data,
}

fn recycle_role(name: &str) -> Option<(&str, RecycleRole)> {
    let bytes = name.as_bytes();
    if bytes.len() < 3 || bytes[0] != b'$' {
        return None;
    }
    let role = match bytes[1].to_ascii_uppercase() {
        b'I' => RecycleRole::Info,
        b'R' => RecycleRole::Data,
        _ => return None,
    };
    Some((&name[2..], role))
}

/// `$I` records store the original path after a small header.
/// Version 1 starts the UTF-16 path at byte 24. Version 2 starts it at byte 28.
pub(crate) fn recycle_original_path(bytes: &[u8]) -> Option<String> {
    if bytes.len() < 24 {
        return None;
    }
    let version = i64::from_le_bytes(bytes[0..8].try_into().ok()?);
    let start = if version == 2 { 28 } else { 24 };
    if bytes.len() < start {
        return None;
    }
    let (chunks, _) = bytes[start..].as_chunks::<2>();
    let units: Vec<u16> = chunks
        .iter()
        .map(|chunk| u16::from_le_bytes(*chunk))
        .take_while(|unit| *unit != 0)
        .collect();
    let path = String::from_utf16_lossy(&units);
    let path = path.trim();
    if path.is_empty() {
        None
    } else {
        Some(path.to_owned())
    }
}

fn recycle_file_size(bytes: &[u8]) -> Option<u64> {
    if bytes.len() < 16 {
        return None;
    }
    let size = i64::from_le_bytes(bytes[8..16].try_into().ok()?);
    if size < 0 {
        None
    } else {
        Some(size as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::{recycle_original_path, scan_drive};
    use crate::model::{environment_at, Safety};
    use std::fs;
    use std::path::Path;
    use std::sync::atomic::AtomicBool;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn scratch() -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("eeraser-scan-{nanos}"));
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
    fn parses_recycle_versions() {
        let mut version_one = Vec::new();
        version_one.extend_from_slice(&1i64.to_le_bytes());
        version_one.extend_from_slice(&4i64.to_le_bytes());
        version_one.extend_from_slice(&0i64.to_le_bytes());
        for unit in "C:\\Users\\Ada\\notes.txt".encode_utf16() {
            version_one.extend_from_slice(&unit.to_le_bytes());
        }
        version_one.extend_from_slice(&0u16.to_le_bytes());
        assert_eq!(
            recycle_original_path(&version_one).as_deref(),
            Some("C:\\Users\\Ada\\notes.txt")
        );

        let mut version_two = Vec::new();
        version_two.extend_from_slice(&2i64.to_le_bytes());
        version_two.extend_from_slice(&4i64.to_le_bytes());
        version_two.extend_from_slice(&0i64.to_le_bytes());
        version_two.extend_from_slice(&12i32.to_le_bytes());
        for unit in "D:\\photo.png".encode_utf16() {
            version_two.extend_from_slice(&unit.to_le_bytes());
        }
        version_two.extend_from_slice(&0u16.to_le_bytes());
        assert_eq!(
            recycle_original_path(&version_two).as_deref(),
            Some("D:\\photo.png")
        );
    }

    #[test]
    fn scan_selects_safe_files_and_skips_links() {
        let drive = scratch();
        let env = environment_at(&drive);
        let temp = &env.profiles[0].temp;
        write(&temp.join("keep.tmp"), b"safe-temp");
        write(&temp.join("nested").join("more.tmp"), b"abcd");
        let outside = drive.join("outside");
        write(&outside.join("secret.txt"), b"secret-data");

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.join("secret.txt"), temp.join("escape")).unwrap();
            std::os::unix::fs::symlink(&outside, temp.join("escape-dir")).unwrap();
        }

        let explorer = env.profiles[0]
            .local_app_data
            .join("Microsoft")
            .join("Windows")
            .join("Explorer");
        write(&explorer.join("thumbcache_32.db"), b"thumb");
        write(&explorer.join("iconcache_16.db"), b"icon");
        write(&explorer.join("settings.dat"), b"nope");
        write(&explorer.join("nested").join("thumbcache_99.db"), b"nested");

        let cargo = env.profiles[0]
            .home
            .join(".cargo")
            .join("registry")
            .join("cache");
        write(&cargo.join("demo.crate"), b"crate!");

        let chrome = env.profiles[0]
            .local_app_data
            .join("Google")
            .join("Chrome")
            .join("User Data")
            .join("Default")
            .join("Cache");
        write(&chrome.join("data_0"), b"http");
        write(
            &env.profiles[0]
                .local_app_data
                .join("Google")
                .join("Chrome")
                .join("User Data")
                .join("Default")
                .join("Cookies"),
            b"cookie",
        );

        let bin = drive.join("$Recycle.Bin").join("S-1-5-21");
        write(&bin.join("desktop.ini"), b"ini");
        let mut info = Vec::new();
        info.extend_from_slice(&1i64.to_le_bytes());
        info.extend_from_slice(&5i64.to_le_bytes());
        info.extend_from_slice(&0i64.to_le_bytes());
        for unit in "C:\\Users\\Ada\\notes.txt".encode_utf16() {
            info.extend_from_slice(&unit.to_le_bytes());
        }
        info.extend_from_slice(&0u16.to_le_bytes());
        write(&bin.join("$Iabc.txt"), &info);
        write(&bin.join("$Rabc.txt"), b"notes");

        let old = drive.join("Windows.old").join("Users").join("old.txt");
        write(&old, b"old-windows");

        let result = scan_drive(&env, &drive, &AtomicBool::new(false), |_| {});

        let temp_hit = result
            .locations
            .iter()
            .find(|location| location.label == "User temporary files")
            .unwrap();
        let names: Vec<_> = temp_hit
            .entries
            .iter()
            .map(|entry| entry.relative.clone())
            .collect();
        assert!(names.iter().any(|name| name.ends_with("keep.tmp")));
        assert!(names.iter().any(|name| name.ends_with("more.tmp")));
        assert!(!names.iter().any(|name| name.contains("secret")));
        assert!(!names.iter().any(|name| name.contains("escape")));
        assert!(temp_hit.entries.iter().all(|entry| entry.selected));
        assert_eq!(temp_hit.safety, Safety::Safe);

        let thumbs = result
            .locations
            .iter()
            .find(|location| location.label == "Thumbnail and icon cache")
            .unwrap();
        assert_eq!(thumbs.entries.len(), 2);

        let chrome_hit = result
            .locations
            .iter()
            .find(|location| {
                location.label.contains("Google Chrome") && location.label.contains("Cache")
            })
            .unwrap();
        assert!(chrome_hit.entries.iter().all(|entry| entry.selected));
        assert!(!result.locations.iter().any(|location| {
            location
                .entries
                .iter()
                .any(|entry| entry.display_name == "Cookies")
        }));

        let cargo_hit = result
            .locations
            .iter()
            .find(|location| location.label == "Cargo registry cache")
            .unwrap();
        assert_eq!(cargo_hit.safety, Safety::Caution);
        assert!(cargo_hit.entries.iter().all(|entry| !entry.selected));

        let recycle = result
            .locations
            .iter()
            .find(|location| location.label == "Recycle Bin")
            .unwrap();
        assert_eq!(recycle.entries.len(), 1);
        assert_eq!(recycle.entries[0].display_name, "notes.txt");
        assert_eq!(recycle.entries[0].paths.len(), 2);
        assert!(!recycle.entries[0].selected);
        assert_eq!(recycle.entries[0].bytes, 5);

        let previous = result
            .locations
            .iter()
            .find(|location| location.label == "Previous Windows installation")
            .unwrap();
        assert_eq!(previous.safety, Safety::Caution);
        assert!(previous.entries.iter().all(|entry| !entry.selected));

        assert!(result.bytes_selected() < result.bytes_found());
        assert!(result.bytes_selected() >= "safe-temp".len() as u64 + 4);

        let _ = fs::remove_dir_all(&drive);
    }
}
