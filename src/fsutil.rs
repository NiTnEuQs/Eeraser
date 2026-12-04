use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

/// Junctions and symlinks are never walked and never deleted.
pub fn is_reparse(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

pub fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

pub fn compare_path(path: &Path) -> PathBuf {
    let text = lexical_normalize(path).to_string_lossy().into_owned();
    if cfg!(windows) {
        PathBuf::from(text.to_ascii_lowercase())
    } else {
        PathBuf::from(text)
    }
}

pub fn path_on_drive(path: &Path, drive: &Path) -> bool {
    let path = compare_path(path);
    let drive = compare_path(drive);
    path == drive || path.starts_with(&drive)
}

pub fn dedup_key(path: &Path) -> PathBuf {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| lexical_normalize(path));
    compare_path(&canonical)
}

/// `candidate` is a real file strictly inside `root`, after `..` is resolved.
/// A reparse point anywhere on the way makes the path ineligible.
pub fn is_strictly_inside(root: &Path, candidate: &Path) -> bool {
    if is_reparse(root) || is_reparse(candidate) {
        return false;
    }
    let root_lex = lexical_normalize(root);
    let cand_lex = lexical_normalize(candidate);
    if cand_lex == root_lex || !cand_lex.starts_with(&root_lex) {
        return false;
    }
    if ancestor_is_reparse(&root_lex, &cand_lex) {
        return false;
    }
    match (fs::canonicalize(root), fs::canonicalize(candidate)) {
        (Ok(root_c), Ok(cand_c)) => cand_c != root_c && cand_c.starts_with(&root_c),
        (Ok(_), Err(err)) if err.kind() == ErrorKind::NotFound => true,
        _ => false,
    }
}

fn ancestor_is_reparse(root: &Path, candidate: &Path) -> bool {
    let Ok(relative) = candidate.strip_prefix(root) else {
        return true;
    };
    let mut cursor = root.to_path_buf();
    let components: Vec<_> = relative.components().collect();
    if components.is_empty() {
        return true;
    }
    for component in &components[..components.len() - 1] {
        cursor.push(component);
        if is_reparse(&cursor) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::{is_strictly_inside, path_on_drive};
    use std::fs;
    use std::path::Path;

    fn touch(path: &Path, bytes: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn drive_prefix_does_not_match_a_longer_name() {
        let drive = Path::new("/volumes/disk");
        assert!(path_on_drive(Path::new("/volumes/disk/Temp/a"), drive));
        assert!(!path_on_drive(Path::new("/volumes/disk2/Temp/a"), drive));
        assert!(path_on_drive(drive, drive));
    }

    #[test]
    fn inside_check_rejects_siblings_parents_and_dotdot() {
        let root_dir = std::env::temp_dir().join(format!("eeraser-inside-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root_dir);
        let root = root_dir.join("Temp");
        fs::create_dir_all(&root).unwrap();
        let child = root.join("nested").join("a.txt");
        touch(&child, b"yes");
        let sneak = root_dir.join("Tempest").join("file.txt");
        touch(&sneak, b"no");

        assert!(is_strictly_inside(&root, &child));
        assert!(!is_strictly_inside(&root, &root));
        assert!(!is_strictly_inside(&root, &sneak));
        let escaped = root
            .join("nested")
            .join("..")
            .join("..")
            .join("Tempest")
            .join("file.txt");
        assert!(!is_strictly_inside(&root, &escaped));

        let _ = fs::remove_dir_all(&root_dir);
    }

    #[cfg(unix)]
    #[test]
    fn inside_check_rejects_symlinks() {
        use std::os::unix::fs::symlink;

        let root_dir = std::env::temp_dir().join(format!("eeraser-link-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root_dir);
        let root = root_dir.join("Temp");
        let outside = root_dir.join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let secret = outside.join("secret.txt");
        touch(&secret, b"secret");
        symlink(&secret, root.join("file-link")).unwrap();
        symlink(&outside, root.join("dir-link")).unwrap();

        assert!(!is_strictly_inside(&root, &root.join("file-link")));
        assert!(!is_strictly_inside(
            &root,
            &root.join("dir-link").join("secret.txt")
        ));
        assert_eq!(fs::read(&secret).unwrap(), b"secret");

        let _ = fs::remove_dir_all(&root_dir);
    }
}
