//! Find known Windows caches on one drive and delete only the files that stay selected.

pub mod app;
mod catalog;
mod clean;
mod drives;
mod format;
mod fsutil;
mod model;
mod report;
mod scan;

pub use catalog::resolve_roots;
pub use clean::clean;
pub use drives::list_drives;
pub use format::{format_bytes, format_duration};
pub use model::{
    environment_at, Category, CategoryStat, CleanEntry, CleanProgress, CleanReport, DeleteScope,
    DriveInfo, DriveKind, Environment, LocationHit, Safety, ScanProgress, ScanResult,
    SelectionState, SkippedFile, UserProfile,
};
pub use report::{default_report_path, render_report, write_report};
pub use scan::scan_drive;
