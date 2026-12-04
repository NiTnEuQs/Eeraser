use crate::model::DriveInfo;

pub fn list_drives() -> Vec<DriveInfo> {
    #[cfg(windows)]
    {
        list_drives_windows()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

#[cfg(windows)]
fn list_drives_windows() -> Vec<DriveInfo> {
    use crate::model::DriveKind;
    use std::path::PathBuf;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
    };

    // Win32 drive-type values. Fixed is 3, removable is 2.
    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;

    let mask = unsafe { GetLogicalDrives() };
    if mask == 0 {
        return Vec::new();
    }

    let mut drives = Vec::new();
    for index in 0..26u32 {
        if mask & (1 << index) == 0 {
            continue;
        }
        let letter = (b'A' + index as u8) as char;
        let root = format!("{letter}:\\");
        let wide = wide_null(&root);
        let kind = unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) };
        let drive_kind = if kind == DRIVE_FIXED {
            DriveKind::Fixed
        } else if kind == DRIVE_REMOVABLE {
            DriveKind::Removable
        } else {
            continue;
        };

        let mut free_bytes = 0u64;
        let mut total_bytes = 0u64;
        let space = unsafe {
            GetDiskFreeSpaceExW(
                PCWSTR(wide.as_ptr()),
                None,
                Some(&mut total_bytes),
                Some(&mut free_bytes),
            )
        };
        if space.is_err() {
            free_bytes = 0;
            total_bytes = 0;
        }

        let mut name = vec![0u16; 128];
        let volume = unsafe {
            GetVolumeInformationW(
                PCWSTR(wide.as_ptr()),
                Some(name.as_mut_slice()),
                None,
                None,
                None,
                None,
            )
        };
        let volume_label = if volume.is_ok() {
            let end = name
                .iter()
                .position(|unit| *unit == 0)
                .unwrap_or(name.len());
            String::from_utf16_lossy(&name[..end]).trim().to_owned()
        } else {
            String::new()
        };

        drives.push(DriveInfo {
            root: PathBuf::from(root),
            volume_label,
            kind: drive_kind,
            total_bytes,
            free_bytes,
        });
    }
    drives.sort_by(|left, right| left.root.cmp(&right.root));
    drives
}

#[cfg(windows)]
fn wide_null(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::list_drives;

    #[test]
    fn list_drives_does_not_panic() {
        let _ = list_drives();
    }
}
