use crate::fsutil::{dedup_key, path_on_drive};
use crate::model::{Category, DeleteScope, Environment, Safety, UserProfile};
use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WalkKind {
    Recursive,
    TopFiles,
    SingleFile,
    RecycleBin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameFilter {
    Any,
    ExplorerCache,
}

impl NameFilter {
    pub fn matches(self, name: &str) -> bool {
        match self {
            NameFilter::Any => true,
            NameFilter::ExplorerCache => {
                let lower = name.to_ascii_lowercase();
                (lower.starts_with("thumbcache_") && lower.ends_with(".db"))
                    || (lower.starts_with("iconcache_") && lower.ends_with(".db"))
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedRoot {
    pub id: String,
    pub label: String,
    pub detail: String,
    pub category: Category,
    pub safety: Safety,
    pub scope: DeleteScope,
    pub walk: WalkKind,
    pub filter: NameFilter,
    pub warning: Option<String>,
}

#[derive(Clone, Copy)]
struct Spec {
    id: &'static str,
    category: Category,
    safety: Safety,
    label: &'static str,
    detail: &'static str,
    anchor: Anchor,
    walk: WalkKind,
    filter: NameFilter,
}

#[derive(Clone, Copy)]
enum Anchor {
    Temp,
    Local(&'static [&'static str]),
    Roaming(&'static [&'static str]),
    Home(&'static [&'static str]),
    Windows(&'static [&'static str]),
    ProgramData(&'static [&'static str]),
    Chromium {
        browser: &'static str,
        relative: &'static [&'static str],
    },
    Firefox {
        roaming: bool,
    },
    Drive(&'static str),
    RecycleBin,
}

const CHROMIUM_CACHES: &[&str] = &[
    "Cache",
    "Code Cache",
    "GPUCache",
    "ShaderCache",
    "GrShaderCache",
];

const FIREFOX_CACHES: &[&str] = &["cache2", "startupCache", "shader-cache"];

pub fn resolve_roots(env: &Environment, drive: &Path) -> Vec<ResolvedRoot> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for spec in specs() {
        match spec.anchor {
            Anchor::Temp => {
                for profile in &env.profiles {
                    consider(
                        &mut out,
                        &mut seen,
                        drive,
                        spec,
                        profile_id(spec.id, profile),
                        spec.label.to_owned(),
                        profile.temp.clone(),
                    );
                }
            }
            Anchor::Local(parts) => {
                for profile in &env.profiles {
                    consider(
                        &mut out,
                        &mut seen,
                        drive,
                        spec,
                        profile_id(spec.id, profile),
                        spec.label.to_owned(),
                        join_parts(&profile.local_app_data, parts),
                    );
                }
            }
            Anchor::Roaming(parts) => {
                for profile in &env.profiles {
                    consider(
                        &mut out,
                        &mut seen,
                        drive,
                        spec,
                        profile_id(spec.id, profile),
                        spec.label.to_owned(),
                        join_parts(&profile.roaming_app_data, parts),
                    );
                }
            }
            Anchor::Home(parts) => {
                for profile in &env.profiles {
                    consider(
                        &mut out,
                        &mut seen,
                        drive,
                        spec,
                        profile_id(spec.id, profile),
                        spec.label.to_owned(),
                        join_parts(&profile.home, parts),
                    );
                }
            }
            Anchor::Windows(parts) => consider(
                &mut out,
                &mut seen,
                drive,
                spec,
                spec.id.to_owned(),
                spec.label.to_owned(),
                join_parts(&env.windows_dir, parts),
            ),
            Anchor::ProgramData(parts) => consider(
                &mut out,
                &mut seen,
                drive,
                spec,
                spec.id.to_owned(),
                spec.label.to_owned(),
                join_parts(&env.program_data, parts),
            ),
            Anchor::Chromium { browser, relative } => {
                for profile in &env.profiles {
                    let user_data = join_parts(&profile.local_app_data, relative);
                    push_chromium(
                        &mut out, &mut seen, drive, spec, profile, browser, &user_data,
                    );
                }
            }
            Anchor::Firefox { roaming } => {
                for profile in &env.profiles {
                    let base = if roaming {
                        &profile.roaming_app_data
                    } else {
                        &profile.local_app_data
                    };
                    let profiles = base.join("Mozilla").join("Firefox").join("Profiles");
                    push_firefox(&mut out, &mut seen, drive, spec, profile, &profiles);
                }
            }
            Anchor::Drive(name) => consider(
                &mut out,
                &mut seen,
                drive,
                spec,
                spec.id.to_owned(),
                spec.label.to_owned(),
                drive.join(name),
            ),
            Anchor::RecycleBin => consider(
                &mut out,
                &mut seen,
                drive,
                spec,
                spec.id.to_owned(),
                spec.label.to_owned(),
                drive.join("$Recycle.Bin"),
            ),
        }
    }
    out
}

fn push_chromium(
    out: &mut Vec<ResolvedRoot>,
    seen: &mut HashSet<PathBuf>,
    drive: &Path,
    spec: &Spec,
    profile: &UserProfile,
    browser: &str,
    user_data: &Path,
) {
    let mut parents = vec![user_data.to_path_buf()];
    if let Ok(children) = fs::read_dir(user_data) {
        for child in children.flatten() {
            if child.path().is_dir() {
                parents.push(child.path());
            }
        }
    }
    for parent in parents {
        for cache_name in CHROMIUM_CACHES {
            let path = parent.join(cache_name);
            let profile_name = parent
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "profile".to_owned());
            let label = if parent == user_data {
                format!("{browser} {cache_name}")
            } else {
                format!("{browser} {profile_name} {cache_name}")
            };
            consider(
                out,
                seen,
                drive,
                spec,
                format!(
                    "{}[{}][{profile_name}][{cache_name}]",
                    spec.id, profile.name
                ),
                label,
                path,
            );
        }
    }
}

fn push_firefox(
    out: &mut Vec<ResolvedRoot>,
    seen: &mut HashSet<PathBuf>,
    drive: &Path,
    spec: &Spec,
    profile: &UserProfile,
    profiles_dir: &Path,
) {
    let Ok(children) = fs::read_dir(profiles_dir) else {
        return;
    };
    for child in children.flatten() {
        if !child.path().is_dir() {
            continue;
        }
        let profile_name = child.file_name().to_string_lossy().into_owned();
        for cache_name in FIREFOX_CACHES {
            consider(
                out,
                seen,
                drive,
                spec,
                format!(
                    "{}[{}][{profile_name}][{cache_name}]",
                    spec.id, profile.name
                ),
                format!("Firefox {profile_name} {cache_name}"),
                child.path().join(cache_name),
            );
        }
    }
}

fn consider(
    out: &mut Vec<ResolvedRoot>,
    seen: &mut HashSet<PathBuf>,
    drive: &Path,
    spec: &Spec,
    id: String,
    label: String,
    path: PathBuf,
) {
    if !path_on_drive(&path, drive) {
        return;
    }
    let warning = match presence(&path, spec.walk == WalkKind::SingleFile) {
        Presence::Absent | Presence::Link => return,
        Presence::Ready => None,
        Presence::Denied(message) => Some(message),
    };
    if !seen.insert(dedup_key(&path)) {
        return;
    }
    let scope = match spec.walk {
        WalkKind::SingleFile => DeleteScope::File(path),
        WalkKind::Recursive | WalkKind::TopFiles | WalkKind::RecycleBin => {
            DeleteScope::Contents(path)
        }
    };
    out.push(ResolvedRoot {
        id,
        label,
        detail: spec.detail.to_owned(),
        category: spec.category,
        safety: spec.safety,
        scope,
        walk: spec.walk,
        filter: spec.filter,
        warning,
    });
}

enum Presence {
    Ready,
    Link,
    Denied(String),
    Absent,
}

fn presence(path: &Path, expect_file: bool) -> Presence {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Presence::Link,
        #[cfg(windows)]
        Ok(meta) if is_windows_reparse(&meta) => Presence::Link,
        Ok(meta) if expect_file && meta.is_file() => Presence::Ready,
        Ok(meta) if !expect_file && meta.is_dir() => Presence::Ready,
        Ok(_) => Presence::Absent,
        Err(err) if err.kind() == ErrorKind::NotFound => Presence::Absent,
        Err(err) => Presence::Denied(err.to_string()),
    }
}

#[cfg(windows)]
fn is_windows_reparse(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

fn profile_id(spec_id: &str, profile: &UserProfile) -> String {
    format!("{spec_id}[{}]", profile.name)
}

fn join_parts(base: &Path, parts: &[&str]) -> PathBuf {
    let mut path = base.to_path_buf();
    for part in parts {
        path.push(part);
    }
    path
}

fn specs() -> &'static [Spec] {
    use Anchor::{
        Chromium, Drive, Firefox, Home, Local, ProgramData, RecycleBin, Roaming, Temp, Windows,
    };
    use Category::{
        ApplicationCache, BrowserCache, CrashDumps, DeliveryAndReporting, DeveloperCache,
        FontCache, PreviousWindows, RecycleBin as RecycleCategory, ShaderCache, TemporaryFiles,
        ThumbnailsAndIcons, WindowsUpdate,
    };
    use NameFilter::{Any, ExplorerCache};
    use Safety::{Caution, Safe};
    use WalkKind::{Recursive, RecycleBin as RecycleWalk, SingleFile, TopFiles};

    const SPECS: &[Spec] = &[
        Spec {
            id: "user-temp",
            category: TemporaryFiles,
            safety: Safe,
            label: "User temporary files",
            detail: "Contents of the user TEMP folder. Files still open by an application are left in place.",
            anchor: Temp,
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "local-temp",
            category: TemporaryFiles,
            safety: Safe,
            label: "Local temporary files",
            detail: "Contents of AppData\\Local\\Temp when that folder is separate from TEMP.",
            anchor: Local(&["Temp"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "windows-temp",
            category: TemporaryFiles,
            safety: Safe,
            label: "Windows temporary files",
            detail: "Contents of Windows\\Temp.",
            anchor: Windows(&["Temp"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "explorer-cache",
            category: ThumbnailsAndIcons,
            safety: Safe,
            label: "Thumbnail and icon cache",
            detail: "Explorer rebuilds thumbcache and iconcache databases.",
            anchor: Local(&["Microsoft", "Windows", "Explorer"]),
            walk: TopFiles,
            filter: ExplorerCache,
        },
        Spec {
            id: "iconcache-db",
            category: ThumbnailsAndIcons,
            safety: Safe,
            label: "Icon cache database",
            detail: "The per-user IconCache.db file.",
            anchor: Local(&["IconCache.db"]),
            walk: SingleFile,
            filter: Any,
        },
        Spec {
            id: "inet-cache",
            category: ThumbnailsAndIcons,
            safety: Safe,
            label: "Internet file cache",
            detail: "WinINet temporary files. Cookies are stored elsewhere and are not included.",
            anchor: Local(&["Microsoft", "Windows", "INetCache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "legacy-inet",
            category: ThumbnailsAndIcons,
            safety: Safe,
            label: "Legacy internet cache",
            detail: "Older Temporary Internet Files folder, when it is still present.",
            anchor: Local(&["Microsoft", "Windows", "Temporary Internet Files"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "d3d-cache",
            category: ShaderCache,
            safety: Safe,
            label: "DirectX shader cache",
            detail: "DirectX rebuilds D3DSCache the next time an application needs it.",
            anchor: Local(&["D3DSCache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "nvidia-dx",
            category: ShaderCache,
            safety: Safe,
            label: "NVIDIA DirectX cache",
            detail: "NVIDIA DXCache shaders.",
            anchor: Local(&["NVIDIA", "DXCache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "nvidia-gl",
            category: ShaderCache,
            safety: Safe,
            label: "NVIDIA OpenGL cache",
            detail: "NVIDIA GLCache shaders.",
            anchor: Local(&["NVIDIA", "GLCache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "nvidia-nv",
            category: ShaderCache,
            safety: Safe,
            label: "NVIDIA driver cache",
            detail: "NV_Cache files owned by the NVIDIA driver.",
            anchor: Local(&["NVIDIA Corporation", "NV_Cache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "amd-dx",
            category: ShaderCache,
            safety: Safe,
            label: "AMD DirectX cache",
            detail: "AMD DxCache shaders.",
            anchor: Local(&["AMD", "DxCache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "amd-gl",
            category: ShaderCache,
            safety: Safe,
            label: "AMD OpenGL cache",
            detail: "AMD GLCache shaders.",
            anchor: Local(&["AMD", "GLCache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "amd-vk",
            category: ShaderCache,
            safety: Safe,
            label: "AMD Vulkan cache",
            detail: "AMD VkCache shaders.",
            anchor: Local(&["AMD", "VkCache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "font-cache-file",
            category: FontCache,
            safety: Safe,
            label: "Windows font cache file",
            detail: "FNTCACHE.DAT. Windows recreates it. The file is often locked and is then skipped.",
            anchor: Windows(&["System32", "FNTCACHE.DAT"]),
            walk: SingleFile,
            filter: Any,
        },
        Spec {
            id: "font-cache-dir",
            category: FontCache,
            safety: Safe,
            label: "Windows font cache",
            detail: "Service font cache files.",
            anchor: Windows(&["ServiceProfiles", "LocalService", "AppData", "Local", "FontCache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "user-font-cache",
            category: FontCache,
            safety: Safe,
            label: "User font cache",
            detail: "Per-user font cache files.",
            anchor: Local(&["Microsoft", "FontCache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "delivery-optimization",
            category: DeliveryAndReporting,
            safety: Safe,
            label: "Delivery Optimization cache",
            detail: "Downloaded update fragments Windows can fetch again.",
            anchor: ProgramData(&["Microsoft", "Windows", "DeliveryOptimization", "Cache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "delivery-optimization-service",
            category: DeliveryAndReporting,
            safety: Safe,
            label: "Delivery Optimization service cache",
            detail: "NetworkService copy of the Delivery Optimization cache.",
            anchor: Windows(&[
                "ServiceProfiles",
                "NetworkService",
                "AppData",
                "Local",
                "Microsoft",
                "Windows",
                "DeliveryOptimization",
                "Cache",
            ]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "wer-queue",
            category: DeliveryAndReporting,
            safety: Safe,
            label: "Windows Error Reporting queue",
            detail: "Queued error reports.",
            anchor: ProgramData(&["Microsoft", "Windows", "WER", "ReportQueue"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "wer-archive",
            category: DeliveryAndReporting,
            safety: Safe,
            label: "Windows Error Reporting archive",
            detail: "Archived error reports.",
            anchor: ProgramData(&["Microsoft", "Windows", "WER", "ReportArchive"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "wer-user",
            category: DeliveryAndReporting,
            safety: Safe,
            label: "User error reports",
            detail: "Per-user Windows Error Reporting files.",
            anchor: Local(&["Microsoft", "Windows", "WER"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "user-crashdumps",
            category: CrashDumps,
            safety: Safe,
            label: "User crash dumps",
            detail: "Crash dumps under AppData\\Local\\CrashDumps.",
            anchor: Local(&["CrashDumps"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "minidump",
            category: CrashDumps,
            safety: Safe,
            label: "Minidumps",
            detail: "Small memory dumps in Windows\\Minidump.",
            anchor: Windows(&["Minidump"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "memory-dmp",
            category: CrashDumps,
            safety: Safe,
            label: "Memory dump",
            detail: "Windows\\MEMORY.DMP from the last system crash.",
            anchor: Windows(&["MEMORY.DMP"]),
            walk: SingleFile,
            filter: Any,
        },
        Spec {
            id: "live-kernel",
            category: CrashDumps,
            safety: Safe,
            label: "Live kernel reports",
            detail: "Live kernel dump files. Windows writes new ones if the problem happens again.",
            anchor: Windows(&["LiveKernelReports"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "edge",
            category: BrowserCache,
            safety: Safe,
            label: "Microsoft Edge cache",
            detail: "Edge HTTP, code, and GPU caches. Cookies, history, and passwords are not included.",
            anchor: Chromium {
                browser: "Microsoft Edge",
                relative: &["Microsoft", "Edge", "User Data"],
            },
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "chrome",
            category: BrowserCache,
            safety: Safe,
            label: "Google Chrome cache",
            detail: "Chrome HTTP, code, and GPU caches. Cookies, history, and passwords are not included.",
            anchor: Chromium {
                browser: "Google Chrome",
                relative: &["Google", "Chrome", "User Data"],
            },
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "brave",
            category: BrowserCache,
            safety: Safe,
            label: "Brave cache",
            detail: "Brave HTTP, code, and GPU caches. Cookies, history, and passwords are not included.",
            anchor: Chromium {
                browser: "Brave",
                relative: &["BraveSoftware", "Brave-Browser", "User Data"],
            },
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "opera",
            category: BrowserCache,
            safety: Safe,
            label: "Opera cache",
            detail: "Opera HTTP, code, and GPU caches. Cookies, history, and passwords are not included.",
            anchor: Chromium {
                browser: "Opera",
                relative: &["Opera Software", "Opera Stable"],
            },
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "opera-gx",
            category: BrowserCache,
            safety: Safe,
            label: "Opera GX cache",
            detail: "Opera GX HTTP, code, and GPU caches. Cookies, history, and passwords are not included.",
            anchor: Chromium {
                browser: "Opera GX",
                relative: &["Opera Software", "Opera GX Stable"],
            },
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "vivaldi",
            category: BrowserCache,
            safety: Safe,
            label: "Vivaldi cache",
            detail: "Vivaldi HTTP, code, and GPU caches. Cookies, history, and passwords are not included.",
            anchor: Chromium {
                browser: "Vivaldi",
                relative: &["Vivaldi", "User Data"],
            },
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "firefox-roaming",
            category: BrowserCache,
            safety: Safe,
            label: "Firefox cache",
            detail: "Firefox cache2 and startup cache. Cookies, history, and passwords are not included.",
            anchor: Firefox { roaming: true },
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "firefox-local",
            category: BrowserCache,
            safety: Safe,
            label: "Firefox local cache",
            detail: "Firefox cache stored under LocalAppData, when a profile keeps it there.",
            anchor: Firefox { roaming: false },
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "discord",
            category: ApplicationCache,
            safety: Safe,
            label: "Discord cache",
            detail: "Discord cache files. Messages and logins are not in these folders.",
            anchor: Roaming(&["discord", "Cache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "discord-code",
            category: ApplicationCache,
            safety: Safe,
            label: "Discord code cache",
            detail: "Discord compiled script cache.",
            anchor: Roaming(&["discord", "Code Cache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "discord-gpu",
            category: ApplicationCache,
            safety: Safe,
            label: "Discord GPU cache",
            detail: "Discord GPU cache.",
            anchor: Roaming(&["discord", "GPUCache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "teams",
            category: ApplicationCache,
            safety: Safe,
            label: "Teams cache",
            detail: "Classic Teams cache files.",
            anchor: Roaming(&["Microsoft", "Teams", "Cache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "teams-code",
            category: ApplicationCache,
            safety: Safe,
            label: "Teams code cache",
            detail: "Classic Teams compiled script cache.",
            anchor: Roaming(&["Microsoft", "Teams", "Code Cache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "teams-gpu",
            category: ApplicationCache,
            safety: Safe,
            label: "Teams GPU cache",
            detail: "Classic Teams GPU cache.",
            anchor: Roaming(&["Microsoft", "Teams", "GPUCache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "slack",
            category: ApplicationCache,
            safety: Safe,
            label: "Slack cache",
            detail: "Slack cache files.",
            anchor: Roaming(&["Slack", "Cache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "slack-code",
            category: ApplicationCache,
            safety: Safe,
            label: "Slack code cache",
            detail: "Slack compiled script cache.",
            anchor: Roaming(&["Slack", "Code Cache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "slack-gpu",
            category: ApplicationCache,
            safety: Safe,
            label: "Slack GPU cache",
            detail: "Slack GPU cache.",
            anchor: Roaming(&["Slack", "GPUCache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "spotify",
            category: ApplicationCache,
            safety: Safe,
            label: "Spotify browser cache",
            detail: "Spotify's browser cache. Downloaded music is not in this folder.",
            anchor: Local(&["Spotify", "Browser", "Cache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "spotify-code",
            category: ApplicationCache,
            safety: Safe,
            label: "Spotify code cache",
            detail: "Spotify compiled script cache.",
            anchor: Local(&["Spotify", "Browser", "Code Cache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "spotify-gpu",
            category: ApplicationCache,
            safety: Safe,
            label: "Spotify GPU cache",
            detail: "Spotify GPU cache.",
            anchor: Local(&["Spotify", "Browser", "GPUCache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "steam",
            category: ApplicationCache,
            safety: Safe,
            label: "Steam HTML cache",
            detail: "Steam overlay and store page cache. Installed games are not included.",
            anchor: Local(&["Steam", "htmlcache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "vscode-cache",
            category: ApplicationCache,
            safety: Safe,
            label: "VS Code cache",
            detail: "VS Code cache. Settings, extensions, and workspace storage are not included.",
            anchor: Roaming(&["Code", "Cache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "vscode-cached-data",
            category: ApplicationCache,
            safety: Safe,
            label: "VS Code cached data",
            detail: "VS Code CachedData. User settings stay in the User folder.",
            anchor: Roaming(&["Code", "CachedData"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "vscode-gpu",
            category: ApplicationCache,
            safety: Safe,
            label: "VS Code GPU cache",
            detail: "VS Code GPU cache.",
            anchor: Roaming(&["Code", "GPUCache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "vscode-code",
            category: ApplicationCache,
            safety: Safe,
            label: "VS Code code cache",
            detail: "VS Code compiled script cache.",
            anchor: Roaming(&["Code", "Code Cache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "npm",
            category: DeveloperCache,
            safety: Safe,
            label: "npm cache",
            detail: "npm download cache. Installed node_modules folders are not included.",
            anchor: Home(&[".npm", "_cacache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "npm-local",
            category: DeveloperCache,
            safety: Safe,
            label: "npm local cache",
            detail: "npm cache under LocalAppData.",
            anchor: Local(&["npm-cache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "pip",
            category: DeveloperCache,
            safety: Safe,
            label: "pip cache",
            detail: "pip download cache.",
            anchor: Local(&["pip", "Cache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "pip-home",
            category: DeveloperCache,
            safety: Safe,
            label: "pip home cache",
            detail: "pip cache under the user profile.",
            anchor: Home(&[".cache", "pip"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "nuget-v3",
            category: DeveloperCache,
            safety: Safe,
            label: "NuGet HTTP cache",
            detail: "NuGet v3 HTTP cache. The global packages folder is not included.",
            anchor: Local(&["NuGet", "v3-cache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "nuget-http",
            category: DeveloperCache,
            safety: Safe,
            label: "NuGet request cache",
            detail: "NuGet http-cache. Installed packages are not included.",
            anchor: Local(&["NuGet", "http-cache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "yarn",
            category: DeveloperCache,
            safety: Safe,
            label: "Yarn cache",
            detail: "Yarn download cache.",
            anchor: Local(&["Yarn", "Cache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "yarn-home",
            category: DeveloperCache,
            safety: Safe,
            label: "Yarn home cache",
            detail: "Yarn cache under the user profile.",
            anchor: Home(&[".cache", "yarn"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "gradle",
            category: DeveloperCache,
            safety: Safe,
            label: "Gradle cache",
            detail: "Gradle dependency cache. Project directories are not included.",
            anchor: Home(&[".gradle", "caches"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "prefetch",
            category: WindowsUpdate,
            safety: Caution,
            label: "Prefetch",
            detail: "Windows rebuilds Prefetch. Removing it can make the next launches slower.",
            anchor: Windows(&["Prefetch"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "windows-update",
            category: WindowsUpdate,
            safety: Caution,
            label: "Windows Update downloads",
            detail: "SoftwareDistribution\\Download. Pending updates may need to download again. Files in use are skipped.",
            anchor: Windows(&["SoftwareDistribution", "Download"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "cargo-registry",
            category: DeveloperCache,
            safety: Caution,
            label: "Cargo registry cache",
            detail: "Cached crate downloads. The next build of a project may download them again.",
            anchor: Home(&[".cargo", "registry", "cache"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "pnpm-store",
            category: DeveloperCache,
            safety: Caution,
            label: "pnpm store",
            detail: "pnpm content store. Projects that link into the store can break until packages are fetched again.",
            anchor: Local(&["pnpm", "store"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "pnpm-home",
            category: DeveloperCache,
            safety: Caution,
            label: "pnpm home store",
            detail: "pnpm store under the user profile, when it lives there.",
            anchor: Home(&[".local", "share", "pnpm", "store"]),
            walk: Recursive,
            filter: Any,
        },
        Spec {
            id: "recycle-bin",
            category: RecycleCategory,
            safety: Caution,
            label: "Recycle Bin",
            detail: "Files already deleted on this drive. Choosing them removes the Recycle Bin copies.",
            anchor: RecycleBin,
            walk: RecycleWalk,
            filter: Any,
        },
        Spec {
            id: "windows-old",
            category: PreviousWindows,
            safety: Caution,
            label: "Previous Windows installation",
            detail: "Windows.old from an upgrade. Removing it drops the previous installation files.",
            anchor: Drive("Windows.old"),
            walk: Recursive,
            filter: Any,
        },
    ];
    SPECS
}

#[cfg(test)]
mod tests {
    use super::{resolve_roots, NameFilter};
    use crate::model::{environment_at, Safety};
    use std::fs;
    use std::path::Path;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn scratch() -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("eeraser-cat-{nanos}"));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn touch(path: &Path) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, b"x").unwrap();
    }

    #[test]
    fn explorer_filter_matches_cache_databases_only() {
        assert!(NameFilter::ExplorerCache.matches("thumbcache_32.db"));
        assert!(NameFilter::ExplorerCache.matches("iconcache_256.db"));
        assert!(!NameFilter::ExplorerCache.matches("settings.dat"));
        assert!(!NameFilter::ExplorerCache.matches("thumbcache_32.txt"));
    }

    #[test]
    fn same_temp_folder_is_listed_once_and_only_on_its_drive() {
        let drive = scratch();
        let other = scratch();
        let env = environment_at(&drive);
        touch(&env.profiles[0].temp.join("a.tmp"));
        touch(&env.windows_dir.join("Temp").join("w.tmp"));
        touch(
            &env.profiles[0]
                .home
                .join(".cargo")
                .join("registry")
                .join("cache")
                .join("demo.crate"),
        );

        let found = resolve_roots(&env, &drive);
        let temp_hits = found
            .iter()
            .filter(|root| root.scope.path() == env.profiles[0].temp)
            .count();
        assert_eq!(temp_hits, 1);
        assert!(found
            .iter()
            .any(|root| root.label == "Windows temporary files"));
        assert!(found.iter().any(|root| {
            root.label == "Cargo registry cache" && root.safety == Safety::Caution
        }));
        assert!(found
            .iter()
            .any(|root| root.safety == Safety::Safe && root.label == "User temporary files"));

        let on_other = resolve_roots(&env, &other);
        assert!(on_other
            .iter()
            .all(|root| root.scope.path().starts_with(&other)));
        assert!(!on_other.iter().any(|root| root.label.contains("temporary")));

        let _ = fs::remove_dir_all(&drive);
        let _ = fs::remove_dir_all(&other);
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_cache_root_is_not_a_target() {
        use std::os::unix::fs::symlink;

        let drive = scratch();
        let env = environment_at(&drive);
        let outside = drive.join("outside-real");
        fs::create_dir_all(&outside).unwrap();
        touch(&outside.join("secret.txt"));
        if let Some(parent) = env.profiles[0].temp.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        symlink(&outside, &env.profiles[0].temp).unwrap();

        let found = resolve_roots(&env, &drive);
        assert!(!found
            .iter()
            .any(|root| root.scope.path() == env.profiles[0].temp));
        assert!(!found.iter().any(|root| root.scope.path() == outside));

        let _ = fs::remove_dir_all(&drive);
    }
}
