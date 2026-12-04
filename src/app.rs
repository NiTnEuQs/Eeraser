use eframe::egui;

use crate::format::{format_bytes, format_duration};
use crate::model::{
    Category, CleanProgress, CleanReport, DriveInfo, DriveKind, Environment, LocationHit, Safety,
    ScanProgress, ScanResult, SelectionState,
};
use crate::{clean, default_report_path, list_drives, render_report, scan_drive, write_report};
use std::collections::HashSet;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn run() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(format!("Eeraser {VERSION}"))
            .with_inner_size([980.0, 680.0])
            .with_min_inner_size([760.0, 520.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Eeraser",
        options,
        Box::new(|creation| {
            creation.egui_ctx.set_visuals(egui::Visuals::dark());
            Ok(Box::new(EeraserApp::new()))
        }),
    )
}

struct EeraserApp {
    environment: Environment,
    drives: Vec<DriveInfo>,
    drive_index: usize,
    phase: Phase,
    worker: Option<Worker>,
    expanded: HashSet<String>,
    report_note: String,
}

struct Worker {
    rx: Receiver<Message>,
    cancel: Arc<AtomicBool>,
}

enum Message {
    ScanProgress(ScanProgress),
    ScanDone(ScanResult),
    CleanProgress(CleanProgress),
    CleanDone(CleanReport),
    Failed(String),
}

enum Phase {
    Ready,
    Scanning(ScanProgress),
    Review(ScanResult),
    Cleaning(CleanProgress),
    Summary(CleanReport),
    Failed(String),
}

impl EeraserApp {
    fn new() -> Self {
        let environment = Environment::from_host();
        let drives = list_drives();
        Self {
            environment,
            drives,
            drive_index: 0,
            phase: Phase::Ready,
            worker: None,
            expanded: HashSet::new(),
            report_note: String::new(),
        }
    }

    fn busy(&self) -> bool {
        self.worker.is_some()
    }

    fn drive_label(drive: &DriveInfo) -> String {
        let kind = match drive.kind {
            DriveKind::Fixed => "Local disk",
            DriveKind::Removable => "Removable",
        };
        let name = if drive.volume_label.is_empty() {
            kind.to_owned()
        } else {
            drive.volume_label.clone()
        };
        format!(
            "{}  {name}  {} free",
            drive.root.display(),
            format_bytes(drive.free_bytes)
        )
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let messages: Vec<Message> = self
            .worker
            .as_ref()
            .map(|worker| {
                let mut messages = Vec::new();
                while let Ok(message) = worker.rx.try_recv() {
                    messages.push(message);
                }
                messages
            })
            .unwrap_or_default();
        if messages.is_empty() && self.worker.is_some() {
            ctx.request_repaint_after(Duration::from_millis(50));
            return;
        }

        let mut finished = false;
        for message in messages {
            match message {
                Message::ScanProgress(progress) => self.phase = Phase::Scanning(progress),
                Message::ScanDone(result) => {
                    self.expanded.clear();
                    self.phase = Phase::Review(result);
                    finished = true;
                }
                Message::CleanProgress(progress) => self.phase = Phase::Cleaning(progress),
                Message::CleanDone(report) => {
                    self.report_note = save_report(&self.environment, &report);
                    self.phase = Phase::Summary(report);
                    finished = true;
                }
                Message::Failed(message) => {
                    self.phase = Phase::Failed(message);
                    finished = true;
                }
            }
        }
        if finished {
            self.worker = None;
        } else if self.worker.is_some() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }

    fn start_scan(&mut self) {
        let Some(drive) = self.drives.get(self.drive_index) else {
            return;
        };
        let root = drive.root.clone();
        let environment = self.environment.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_worker = Arc::clone(&cancel);
        let (tx, rx) = mpsc::channel();
        let spawned = thread::Builder::new()
            .name("eeraser-scan".to_owned())
            .spawn(move || {
                let tx_done = tx.clone();
                let outcome = catch_unwind(AssertUnwindSafe(|| {
                    scan_drive(&environment, &root, &cancel_worker, |progress| {
                        let _ = tx.send(Message::ScanProgress(progress));
                    })
                }));
                let message = match outcome {
                    Ok(result) => Message::ScanDone(result),
                    Err(_) => Message::Failed("The scan stopped unexpectedly.".to_owned()),
                };
                let _ = tx_done.send(message);
            });
        match spawned {
            Ok(_) => {
                self.worker = Some(Worker { rx, cancel });
                self.phase = Phase::Scanning(ScanProgress {
                    locations_done: 0,
                    locations_total: 0,
                    current: "Starting".to_owned(),
                    files: 0,
                    bytes: 0,
                });
            }
            Err(error) => self.phase = Phase::Failed(format!("Could not start the scan: {error}")),
        }
    }

    fn start_clean(&mut self, result: ScanResult) {
        let files_total = result.selected_count();
        if files_total == 0 {
            return;
        }
        let drive = result.drive.clone();
        let elapsed = result.elapsed;
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_worker = Arc::clone(&cancel);
        let (tx, rx) = mpsc::channel();
        let spawned = thread::Builder::new()
            .name("eeraser-clean".to_owned())
            .spawn(move || {
                let tx_done = tx.clone();
                let outcome = catch_unwind(AssertUnwindSafe(|| {
                    clean(
                        &drive,
                        &result.locations,
                        elapsed,
                        &cancel_worker,
                        |progress| {
                            let _ = tx.send(Message::CleanProgress(progress));
                        },
                    )
                }));
                let message = match outcome {
                    Ok(report) => Message::CleanDone(report),
                    Err(_) => Message::Failed("The clean stopped unexpectedly.".to_owned()),
                };
                let _ = tx_done.send(message);
            });
        match spawned {
            Ok(_) => {
                self.worker = Some(Worker { rx, cancel });
                self.phase = Phase::Cleaning(CleanProgress {
                    files_done: 0,
                    files_total,
                    current: "Starting".to_owned(),
                    bytes_freed: 0,
                });
            }
            Err(error) => self.phase = Phase::Failed(format!("Could not start the clean: {error}")),
        }
    }

    fn cancel(&self) {
        if let Some(worker) = &self.worker {
            worker.cancel.store(true, Ordering::Relaxed);
        }
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.heading(format!("Eeraser {VERSION}"));
            ui.separator();
            if self.drives.is_empty() {
                ui.label("No fixed or removable drives were found.");
            } else {
                let selected = self
                    .drives
                    .get(self.drive_index)
                    .map(Self::drive_label)
                    .unwrap_or_else(|| "Drive".to_owned());
                let previous = self.drive_index;
                egui::ComboBox::from_id_salt("drive")
                    .selected_text(selected)
                    .show_ui(ui, |ui| {
                        for (index, drive) in self.drives.iter().enumerate() {
                            ui.selectable_value(
                                &mut self.drive_index,
                                index,
                                Self::drive_label(drive),
                            );
                        }
                    });
                if self.drive_index != previous && !self.busy() {
                    self.phase = Phase::Ready;
                    self.expanded.clear();
                }
            }
            let can_analyze = !self.drives.is_empty() && !self.busy();
            if ui
                .add_enabled(can_analyze, egui::Button::new("Analyze"))
                .clicked()
            {
                self.start_scan();
            }
            if self.busy() && ui.button("Cancel").clicked() {
                self.cancel();
            }
        });
    }

    fn show_ready(ui: &mut egui::Ui) {
        ui.add_space(8.0);
        ui.label("Analyze one drive at a time. Eeraser lists known cache folders on that drive and nothing else.");
        ui.label("Safe caches start checked. Caution items stay unchecked until you opt in. Nothing is deleted until you press Clean.");
        ui.add_space(8.0);
        ui.label("Links and junctions are skipped. Locked files are left in place. The cache folder itself is kept.");
    }

    fn show_scanning(ui: &mut egui::Ui, progress: &ScanProgress) {
        ui.add_space(12.0);
        let fraction = fraction(progress.locations_done, progress.locations_total);
        ui.add(egui::ProgressBar::new(fraction).show_percentage());
        ui.label(format!(
            "{} of {} locations",
            progress.locations_done, progress.locations_total
        ));
        if !progress.current.is_empty() {
            ui.label(format!("Reading {}", progress.current));
        }
        ui.label(format!(
            "{} files, {}",
            progress.files,
            format_bytes(progress.bytes)
        ));
    }

    fn show_cleaning(ui: &mut egui::Ui, progress: &CleanProgress) {
        ui.add_space(12.0);
        let fraction = fraction(progress.files_done as usize, progress.files_total as usize);
        ui.add(egui::ProgressBar::new(fraction).show_percentage());
        ui.label(format!(
            "{} of {} files",
            progress.files_done, progress.files_total
        ));
        ui.label(format!("Freed {}", format_bytes(progress.bytes_freed)));
        if !progress.current.is_empty() {
            ui.weak(&progress.current);
        }
    }

    fn show_review(&mut self, ui: &mut egui::Ui) {
        let mut expanded = std::mem::take(&mut self.expanded);
        if let Phase::Review(result) = &mut self.phase {
            if result.canceled {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    "Scan canceled. You can clean what was found, or analyze again.",
                );
            }
            ui.weak("Checked items are safe to remove and start selected. Caution items stay unchecked until you opt in.");

            let categories: Vec<Category> = Category::ALL
                .into_iter()
                .filter(|category| {
                    result
                        .locations
                        .iter()
                        .any(|location| location.category == *category)
                })
                .collect();
            if categories.is_empty() {
                ui.add_space(12.0);
                ui.label("No cache files were found on this drive.");
            } else {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for category in categories {
                        show_category(ui, result, category, &mut expanded);
                    }
                });
            }
        }
        self.expanded = expanded;
    }

    fn show_summary(ui: &mut egui::Ui, report: &CleanReport, report_note: &str) {
        ui.add_space(8.0);
        if report.canceled {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "Canceled. The totals below are only what finished before the stop.",
            );
        }
        egui::Grid::new("summary")
            .num_columns(2)
            .spacing([16.0, 6.0])
            .show(ui, |ui| {
                stat(ui, "Drive", &report.drive);
                stat(ui, "Scan time", &format_duration(report.scan_elapsed));
                stat(ui, "Clean time", &format_duration(report.clean_elapsed));
                stat(ui, "Found", &format_bytes(report.bytes_found));
                stat(
                    ui,
                    "Selected",
                    &format!(
                        "{} in {} files",
                        format_bytes(report.bytes_selected),
                        report.files_selected
                    ),
                );
                stat(ui, "Freed", &format_bytes(report.bytes_freed));
                stat(ui, "Files deleted", &report.files_deleted.to_string());
                stat(ui, "Files skipped", &report.files_skipped.to_string());
            });
        if !report_note.is_empty() {
            ui.add_space(6.0);
            ui.weak(report_note);
        }
        ui.add_space(8.0);
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.monospace(render_report(report));
        });
    }
}

impl eframe::App for EeraserApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll(ctx);
        let mut clean_requested = false;

        egui::TopBottomPanel::top("header").show(ctx, |ui| {
            ui.add_space(6.0);
            self.header(ui);
            ui.add_space(6.0);
        });

        egui::TopBottomPanel::bottom("footer").show(ctx, |ui| {
            ui.add_space(4.0);
            if matches!(self.phase, Phase::Review(_)) {
                let Phase::Review(result) = &mut self.phase else {
                    return;
                };
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!(
                        "Found {} in {} files",
                        format_bytes(result.bytes_found()),
                        result.file_count()
                    ));
                    ui.label(format!(
                        "Selected {} in {} files",
                        format_bytes(result.bytes_selected()),
                        result.selected_count()
                    ));
                    if ui.button("Select safe").clicked() {
                        result.select_safe_defaults();
                    }
                    if ui.button("Select none").clicked() {
                        result.set_all(false);
                    }
                    let can_clean = result.selected_count() > 0;
                    if ui
                        .add_enabled(
                            can_clean,
                            egui::Button::new(format!(
                                "Clean {}",
                                format_bytes(result.bytes_selected())
                            )),
                        )
                        .clicked()
                    {
                        clean_requested = true;
                    }
                });
            } else if matches!(self.phase, Phase::Summary(_))
                && ui.button("Analyze another drive").clicked()
            {
                self.phase = Phase::Ready;
            }
            ui.add_space(4.0);
        });

        let report_note = self.report_note.clone();
        egui::CentralPanel::default().show(ctx, |ui| {
            let review = matches!(self.phase, Phase::Review(_));
            if !review {
                match &self.phase {
                    Phase::Ready => Self::show_ready(ui),
                    Phase::Scanning(progress) => Self::show_scanning(ui, progress),
                    Phase::Cleaning(progress) => Self::show_cleaning(ui, progress),
                    Phase::Summary(report) => Self::show_summary(ui, report, &report_note),
                    Phase::Failed(message) => {
                        ui.add_space(12.0);
                        ui.colored_label(ui.visuals().error_fg_color, message.as_str());
                    }
                    Phase::Review(_) => {}
                }
            }
            if review {
                self.show_review(ui);
            }
        });

        if clean_requested {
            if let Phase::Review(result) = std::mem::replace(&mut self.phase, Phase::Ready) {
                self.start_clean(result);
            }
        }
    }
}

fn show_category(
    ui: &mut egui::Ui,
    result: &mut ScanResult,
    category: Category,
    expanded: &mut HashSet<String>,
) {
    let indexes: Vec<usize> = result
        .locations
        .iter()
        .enumerate()
        .filter(|(_, location)| location.category == category)
        .map(|(index, _)| index)
        .collect();
    let bytes: u64 = indexes
        .iter()
        .map(|index| result.locations[*index].bytes())
        .sum();
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        let state = result.category_selection(category);
        if let Some(checked) = tri_checkbox(ui, state) {
            result.set_category(category, checked);
        }
        ui.strong(category.label());
        ui.weak(format_bytes(bytes));
    });

    for index in indexes {
        show_location(ui, &mut result.locations[index], expanded);
    }
}

fn show_location(ui: &mut egui::Ui, location: &mut LocationHit, expanded: &mut HashSet<String>) {
    let id = location.id.clone();
    let is_open = expanded.contains(&id);
    ui.horizontal(|ui| {
        if location.entries.is_empty() {
            let mut unused = false;
            ui.add_enabled(false, egui::Checkbox::without_text(&mut unused));
        } else if let Some(checked) = tri_checkbox(ui, location.selection()) {
            for entry in &mut location.entries {
                entry.selected = checked;
            }
        }
        ui.label(&location.label);
        let safety_color = match location.safety {
            Safety::Safe => ui.visuals().text_color(),
            Safety::Caution => ui.visuals().warn_fg_color,
        };
        ui.colored_label(safety_color, location.safety.label());
        ui.weak(format!(
            "{}  {} files",
            format_bytes(location.bytes()),
            location.entries.len()
        ));
        if !location.entries.is_empty() {
            let title = if is_open { "Hide files" } else { "Files" };
            if ui.button(title).clicked() {
                if is_open {
                    expanded.remove(&id);
                } else {
                    expanded.insert(id.clone());
                }
            }
        }
    });
    ui.weak(&location.detail);
    if let Some(warning) = &location.warning {
        ui.colored_label(ui.visuals().warn_fg_color, warning);
    }
    if expanded.contains(&location.id) && !location.entries.is_empty() {
        let row_height = ui.spacing().interact_size.y;
        let height = (location.entries.len() as f32 * row_height).clamp(row_height, 240.0);
        let entry_count = location.entries.len();
        egui::ScrollArea::vertical()
            .id_salt(format!("files-{id}"))
            .max_height(height)
            .show_rows(ui, row_height, entry_count, |ui, range| {
                for row in range {
                    let entry = &mut location.entries[row];
                    let path = entry
                        .paths
                        .first()
                        .map(|path| path.display().to_string())
                        .unwrap_or_default();
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut entry.selected, "");
                        ui.label(&entry.display_name).on_hover_text(path);
                        ui.weak(&entry.relative);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.monospace(format_bytes(entry.bytes));
                        });
                    });
                }
            });
    }
}

fn tri_checkbox(ui: &mut egui::Ui, state: SelectionState) -> Option<bool> {
    let mut checked = state == SelectionState::All;
    let response = ui.add(
        egui::Checkbox::without_text(&mut checked).indeterminate(state == SelectionState::Partial),
    );
    response.changed().then_some(checked)
}

fn stat(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.label(label);
    ui.strong(value);
    ui.end_row();
}

fn fraction(done: usize, total: usize) -> f32 {
    if total == 0 {
        0.0
    } else {
        (done as f32 / total as f32).clamp(0.0, 1.0)
    }
}

fn save_report(environment: &Environment, report: &CleanReport) -> String {
    let Some(path) = default_report_path(environment) else {
        return "No profile folder was available for the report.".to_owned();
    };
    match write_report(&path, report) {
        Ok(()) => format!("Report saved to {}", path.display()),
        Err(error) => format!("Could not save the report: {error}"),
    }
}
