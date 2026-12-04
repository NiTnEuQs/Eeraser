#[cfg(windows)]
use crate::fsutil::is_reparse;
#[cfg(windows)]
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Safety {
    Safe,
    Caution,
}

impl Safety {
    pub fn label(self) -> &'static str {
        match self {
            Safety::Safe => "Safe",
            Safety::Caution => "Caution",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Category {
    TemporaryFiles,
    ThumbnailsAndIcons,
    ShaderCache,
    FontCache,
    DeliveryAndReporting,
    CrashDumps,
    BrowserCache,
    ApplicationCache,
    DeveloperCache,
    RecycleBin,
    WindowsUpdate,
    PreviousWindows,
}

impl Category {
    pub const ALL: [Category; 12] = [
        Category::TemporaryFiles,
        Category::ThumbnailsAndIcons,
        Category::ShaderCache,
        Category::FontCache,
        Category::DeliveryAndReporting,
        Category::CrashDumps,
        Category::BrowserCache,
        Category::ApplicationCache,
        Category::DeveloperCache,
        Category::RecycleBin,
        Category::WindowsUpdate,
        Category::PreviousWindows,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Category::TemporaryFiles => "Temporary files",
            Category::ThumbnailsAndIcons => "Thumbnails and icons",
            Category::ShaderCache => "Shader cache",
            Category::FontCache => "Font cache",
            Category::DeliveryAndReporting => "Delivery and error reports",
            Category::CrashDumps => "Crash dumps",
            Category::BrowserCache => "Browser cache",
            Category::ApplicationCache => "Application cache",
            Category::DeveloperCache => "Developer cache",
            Category::RecycleBin => "Recycle Bin",
            Category::WindowsUpdate => "Windows Update",
            Category::PreviousWindows => "Previous Windows installation",
        }
    }

    pub fn index(self) -> u8 {
        match self {
            Category::TemporaryFiles => 0,
            Category::ThumbnailsAndIcons => 1,
            Category::ShaderCache => 2,
            Category::FontCache => 3,
            Category::DeliveryAndReporting => 4,
            Category::CrashDumps => 5,
            Category::BrowserCache => 6,
            Category::ApplicationCache => 7,
            Category::DeveloperCache => 8,
            Category::RecycleBin => 9,
            Category::WindowsUpdate => 10,
            Category::PreviousWindows => 11,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriveKind {
    Fixed,
    Removable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriveInfo {
    pub root: PathBuf,
    pub volume_label: String,
    pub kind: DriveKind,
    pub total_bytes: u64,
    pub free_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserProfile {
    pub name: String,
    pub home: PathBuf,
    pub local_app_data: PathBuf,
    pub roaming_app_data: PathBuf,
    pub temp: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Environment {
    pub profiles: Vec<UserProfile>,
    pub windows_dir: PathBuf,
    pub program_data: PathBuf,
    pub system_drive: PathBuf,
}

/// Standard Windows layout rooted at `drive`, used by tests and by profile discovery.
pub fn environment_at(drive: &Path) -> Environment {
    let profile = drive.join("Users").join("User");
    let local = profile.join("AppData").join("Local");
    let roaming = profile.join("AppData").join("Roaming");
    Environment {
        profiles: vec![UserProfile {
            name: "User".to_owned(),
            home: profile,
            local_app_data: local.clone(),
            roaming_app_data: roaming,
            temp: local.join("Temp"),
        }],
        windows_dir: drive.join("Windows"),
        program_data: drive.join("ProgramData"),
        system_drive: drive.to_path_buf(),
    }
}

impl Environment {
    pub fn from_host() -> Self {
        #[cfg(windows)]
        {
            from_host_windows()
        }
        #[cfg(not(windows))]
        {
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."));
            environment_at(&home)
        }
    }
}

#[cfg(windows)]
fn from_host_windows() -> Environment {
    let system_drive = std::env::var_os("SystemDrive")
        .map(PathBuf::from)
        .map(|drive| {
            let text = drive.to_string_lossy();
            if text.ends_with('\\') || text.ends_with('/') {
                drive
            } else {
                PathBuf::from(format!("{text}\\"))
            }
        })
        .unwrap_or_else(|| PathBuf::from("C:\\"));
    let windows_dir = std::env::var_os("SystemRoot")
        .or_else(|| std::env::var_os("WINDIR"))
        .map(PathBuf::from)
        .unwrap_or_else(|| system_drive.join("Windows"));
    let program_data = std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .unwrap_or_else(|| system_drive.join("ProgramData"));
    let home = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| system_drive.join("Users").join("User"));
    let name = home
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "User".to_owned());
    let local = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join("AppData").join("Local"));
    let roaming = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join("AppData").join("Roaming"));
    let temp = std::env::var_os("TEMP")
        .or_else(|| std::env::var_os("TMP"))
        .map(PathBuf::from)
        .unwrap_or_else(|| local.join("Temp"));

    let mut profiles = vec![UserProfile {
        name: name.clone(),
        home: home.clone(),
        local_app_data: local,
        roaming_app_data: roaming,
        temp,
    }];

    if let Ok(users) = fs::read_dir(system_drive.join("Users")) {
        for entry in users.flatten() {
            let path = entry.path();
            if !path.is_dir() || is_reparse(&path) {
                continue;
            }
            let other = entry.file_name().to_string_lossy().into_owned();
            if other.eq_ignore_ascii_case(&name) || skipped_profile(&other) {
                continue;
            }
            let local = path.join("AppData").join("Local");
            profiles.push(UserProfile {
                name: other,
                home: path.clone(),
                local_app_data: local.clone(),
                roaming_app_data: path.join("AppData").join("Roaming"),
                temp: local.join("Temp"),
            });
        }
    }

    Environment {
        profiles,
        windows_dir,
        program_data,
        system_drive,
    }
}

#[cfg(windows)]
fn skipped_profile(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "public" | "default" | "default user" | "all users" | "defaultaccount"
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeleteScope {
    /// Delete files inside this directory. The directory itself stays.
    Contents(PathBuf),
    /// Delete this one file and nothing beside it.
    File(PathBuf),
}

impl DeleteScope {
    pub fn path(&self) -> &Path {
        match self {
            DeleteScope::Contents(path) | DeleteScope::File(path) => path,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CleanEntry {
    pub display_name: String,
    pub relative: String,
    pub paths: Vec<PathBuf>,
    pub bytes: u64,
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocationHit {
    pub id: String,
    pub label: String,
    pub detail: String,
    pub category: Category,
    pub safety: Safety,
    pub scope: DeleteScope,
    pub entries: Vec<CleanEntry>,
    pub warning: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionState {
    None,
    Partial,
    All,
}

impl LocationHit {
    pub fn selection(&self) -> SelectionState {
        selection_of(self.entries.iter().map(|entry| entry.selected))
    }

    pub fn bytes(&self) -> u64 {
        self.entries.iter().map(|entry| entry.bytes).sum()
    }
}

pub fn selection_of(flags: impl IntoIterator<Item = bool>) -> SelectionState {
    let mut seen = false;
    let mut all = true;
    let mut any = false;
    for selected in flags {
        seen = true;
        all &= selected;
        any |= selected;
    }
    if !seen || !any {
        SelectionState::None
    } else if all {
        SelectionState::All
    } else {
        SelectionState::Partial
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanProgress {
    pub locations_done: usize,
    pub locations_total: usize,
    pub current: String,
    pub files: u64,
    pub bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanResult {
    pub drive: String,
    pub locations: Vec<LocationHit>,
    pub elapsed: Duration,
    pub canceled: bool,
}

impl ScanResult {
    pub fn bytes_found(&self) -> u64 {
        self.locations.iter().map(LocationHit::bytes).sum()
    }

    pub fn bytes_selected(&self) -> u64 {
        self.locations
            .iter()
            .flat_map(|location| &location.entries)
            .filter(|entry| entry.selected)
            .map(|entry| entry.bytes)
            .sum()
    }

    pub fn file_count(&self) -> u64 {
        self.locations
            .iter()
            .map(|location| location.entries.len() as u64)
            .sum()
    }

    pub fn selected_count(&self) -> u64 {
        self.locations
            .iter()
            .flat_map(|location| &location.entries)
            .filter(|entry| entry.selected)
            .count() as u64
    }

    pub fn set_all(&mut self, selected: bool) {
        for location in &mut self.locations {
            for entry in &mut location.entries {
                entry.selected = selected;
            }
        }
    }

    pub fn select_safe_defaults(&mut self) {
        for location in &mut self.locations {
            let selected = location.safety == Safety::Safe;
            for entry in &mut location.entries {
                entry.selected = selected;
            }
        }
    }

    pub fn set_location(&mut self, id: &str, selected: bool) {
        if let Some(location) = self.locations.iter_mut().find(|location| location.id == id) {
            for entry in &mut location.entries {
                entry.selected = selected;
            }
        }
    }

    pub fn set_category(&mut self, category: Category, selected: bool) {
        for location in &mut self.locations {
            if location.category == category {
                for entry in &mut location.entries {
                    entry.selected = selected;
                }
            }
        }
    }

    pub fn category_selection(&self, category: Category) -> SelectionState {
        selection_of(
            self.locations
                .iter()
                .filter(|location| location.category == category)
                .flat_map(|location| &location.entries)
                .map(|entry| entry.selected),
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CleanProgress {
    pub files_done: u64,
    pub files_total: u64,
    pub current: String,
    pub bytes_freed: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkippedFile {
    pub path: String,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CategoryStat {
    pub category: Category,
    pub bytes_freed: u64,
    pub files_deleted: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CleanReport {
    pub drive: String,
    pub canceled: bool,
    pub scan_elapsed: Duration,
    pub clean_elapsed: Duration,
    pub bytes_found: u64,
    pub bytes_selected: u64,
    pub bytes_freed: u64,
    pub files_selected: u64,
    pub files_deleted: u64,
    pub files_skipped: u64,
    pub skips: Vec<SkippedFile>,
    pub categories: Vec<CategoryStat>,
}
