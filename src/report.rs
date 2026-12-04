use crate::format::{format_bytes, format_duration};
use crate::model::{CleanReport, Environment};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub fn default_report_path(env: &Environment) -> Option<PathBuf> {
    let profile = env.profiles.first()?;
    Some(
        profile
            .local_app_data
            .join("Eeraser")
            .join("last-report.txt"),
    )
}

pub fn write_report(path: &Path, report: &CleanReport) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, render_report(report))
}

pub fn render_report(report: &CleanReport) -> String {
    let mut lines = Vec::new();
    lines.push("Eeraser".to_owned());
    lines.push(format!("Drive: {}", report.drive));
    if report.canceled {
        lines.push("Status: canceled before every selected file was processed".to_owned());
    } else {
        lines.push("Status: finished".to_owned());
    }
    lines.push(format!(
        "Scan time: {}",
        format_duration(report.scan_elapsed)
    ));
    lines.push(format!(
        "Clean time: {}",
        format_duration(report.clean_elapsed)
    ));
    lines.push(format!("Found: {}", format_bytes(report.bytes_found)));
    lines.push(format!(
        "Selected: {} in {} files",
        format_bytes(report.bytes_selected),
        report.files_selected
    ));
    lines.push(format!("Freed: {}", format_bytes(report.bytes_freed)));
    lines.push(format!("Files deleted: {}", report.files_deleted));
    lines.push(format!("Files skipped: {}", report.files_skipped));
    if !report.categories.is_empty() {
        lines.push(String::new());
        lines.push("By category".to_owned());
        for stat in &report.categories {
            lines.push(format!(
                "- {}: {} deleted, {}",
                stat.category.label(),
                stat.files_deleted,
                format_bytes(stat.bytes_freed)
            ));
        }
    }
    if !report.skips.is_empty() {
        lines.push(String::new());
        lines.push("Skipped".to_owned());
        for skip in &report.skips {
            lines.push(format!("- {} ({})", skip.path, skip.reason));
        }
        if report.files_skipped > report.skips.len() as u64 {
            lines.push(format!(
                "- and {} more",
                report.files_skipped - report.skips.len() as u64
            ));
        }
    }
    lines.push(String::new());
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::{render_report, write_report};
    use crate::model::{Category, CategoryStat, CleanReport, SkippedFile};
    use std::time::Duration;

    #[test]
    fn report_lists_totals_and_categories() {
        let report = CleanReport {
            drive: "C:\\".to_owned(),
            canceled: false,
            scan_elapsed: Duration::from_secs(2),
            clean_elapsed: Duration::from_millis(400),
            bytes_found: 4096,
            bytes_selected: 2048,
            bytes_freed: 1024,
            files_selected: 3,
            files_deleted: 2,
            files_skipped: 1,
            skips: vec![SkippedFile {
                path: "C:\\Windows\\Temp\\locked.tmp".to_owned(),
                reason: "in use".to_owned(),
            }],
            categories: vec![CategoryStat {
                category: Category::TemporaryFiles,
                bytes_freed: 1024,
                files_deleted: 2,
            }],
        };
        let text = render_report(&report);
        assert!(text.contains("Freed: 1.0 KB"));
        assert!(text.contains("Files deleted: 2"));
        assert!(text.contains("Temporary files: 2 deleted"));
        assert!(text.contains("locked.tmp"));

        let path = std::env::temp_dir().join(format!("eeraser-report-{}", std::process::id()));
        write_report(&path, &report).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        let _ = std::fs::remove_file(&path);
    }
}
