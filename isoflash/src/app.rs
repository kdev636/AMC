//! The four-step interface: pick an image, pick a drive, confirm, write.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Align2, Color32, CornerRadius, FontId, Layout, Pos2, Rect, RichText, Sense, Stroke, Vec2};

use crate::devices::{self, human_size, Drive};
use crate::theme::{self as t};
use crate::writer::{self, Event};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Image,
    Drive,
    Confirm,
    Writing,
    Done,
}

const STEP_LABELS: [&str; 4] = ["Image", "Drive", "Confirm", "Write"];

impl Step {
    /// Position on the stepper (0-3).
    fn stepper_index(self) -> usize {
        match self {
            Step::Image => 0,
            Step::Drive => 1,
            Step::Confirm => 2,
            Step::Writing | Step::Done => 3,
        }
    }
}

/// What the writer is doing right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Checking,
    Writing,
    Verifying,
}

/// A running write (or a fake one in demo mode).
struct Job {
    rx: Option<Receiver<Event>>,
    cancel: Arc<AtomicBool>,
    phase: Phase,
    done: u64,
    total: u64,
    started: Instant,
}

pub struct App {
    step: Step,
    demo: bool,
    is_root: bool,

    image_path: String,
    image_size: Option<u64>,
    image_error: Option<String>,
    compression: Option<writer::Compression>,
    expected_sha256: String,
    checksum_autofilled: bool,
    checksum_checked: bool,
    show_large: bool,

    drives: Vec<Drive>,
    drives_error: Option<String>,
    selected: Option<String>,

    confirm_text: String,
    confirm_error: Option<String>,

    job: Option<Job>,
    /// Set when the Done step is shown: `Ok` on success, otherwise the reason.
    result: Option<Result<(), String>>,
}

impl App {
    /// Builds the app. `demo` fills in sample data; `screen` and `progress` pick a state for screenshots.
    pub fn new(demo: bool, screen: Option<&str>, progress: Option<f32>) -> Self {
        let mut app = App {
            step: Step::Image,
            demo,
            is_root: read_is_root(),
            image_path: String::new(),
            image_size: None,
            image_error: None,
            compression: None,
            expected_sha256: String::new(),
            checksum_autofilled: false,
            checksum_checked: false,
            show_large: false,
            drives: Vec::new(),
            drives_error: None,
            selected: None,
            confirm_text: String::new(),
            confirm_error: None,
            job: None,
            result: None,
        };

        if demo {
            app.is_root = true;
            app.image_path = "/home/user/Downloads/ubuntu-24.04.2-desktop-amd64.iso".into();
            app.image_size = Some(6_100_000_000);
            app.drives = devices::demo_drives();
            app.selected = Some(app.drives[0].path.clone());
        } else {
            app.refresh_drives();
        }

        match screen {
            Some("drive") => app.step = Step::Drive,
            Some("confirm") => {
                app.step = Step::Confirm;
                app.confirm_text = app.drives.first().map(|d| d.name.clone()).unwrap_or_default();
            }
            Some("writing") => {
                app.step = Step::Writing;
                let total = app.image_size.unwrap_or(1);
                let fraction = progress.unwrap_or(0.0).clamp(0.0, 1.0);
                app.job = Some(Job {
                    rx: None,
                    cancel: Arc::new(AtomicBool::new(false)),
                    phase: Phase::Writing,
                    done: (total as f64 * fraction as f64) as u64,
                    total,
                    started: Instant::now() - Duration::from_secs(40),
                });
            }
            Some("done") => {
                app.step = Step::Done;
                app.result = Some(Ok(()));
            }
            Some("failed") => {
                app.step = Step::Done;
                app.result = Some(Err(
                    "Verification failed: the drive does not match the image. Try a different drive.".into(),
                ));
            }
            _ => {}
        }
        app
    }

    fn refresh_drives(&mut self) {
        match devices::list_candidates() {
            Ok(list) => {
                self.drives = list;
                self.drives_error = None;
                if let Some(sel) = &self.selected {
                    if !self.drives.iter().any(|d| &d.path == sel) {
                        self.selected = None;
                    }
                }
            }
            Err(e) => {
                self.drives.clear();
                self.drives_error = Some(e);
            }
        }
    }

    fn set_image(&mut self, path: PathBuf) {
        self.image_path = path.display().to_string();
        self.checksum_autofilled = false;
        match writer::inspect_image(&path) {
            Ok(info) => {
                self.image_size = Some(info.file_size);
                self.compression = Some(info.compression);
                self.image_error = None;
                if self.expected_sha256.trim().is_empty() {
                    if let Some(sum) = writer::find_sidecar_checksum(&path) {
                        self.expected_sha256 = sum;
                        self.checksum_autofilled = true;
                    }
                }
            }
            Err(e) => {
                self.image_size = None;
                self.compression = None;
                self.image_error = Some(e);
            }
        }
    }

    fn selected_drive(&self) -> Option<&Drive> {
        let sel = self.selected.as_ref()?;
        self.drives.iter().find(|d| &d.path == sel)
    }

    fn start_write(&mut self) {
        let Some(drive) = self.selected_drive().cloned() else {
            return;
        };
        let image_size = self.image_size.unwrap_or(0);
        if let Err(e) = devices::check_target(&drive, image_size) {
            self.confirm_error = Some(e);
            return;
        }
        self.confirm_error = None;

        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let image = PathBuf::from(&self.image_path);
        let device = PathBuf::from(&drive.path);
        let mountpoints = drive.mountpoints.clone();
        let cancel_for_thread = Arc::clone(&cancel);
        let expected = writer::normalize_sha256(&self.expected_sha256).ok().flatten();
        self.checksum_checked = expected.is_some();
        std::thread::spawn(move || {
            writer::run_job(&image, &device, &mountpoints, expected, &cancel_for_thread, tx);
        });

        self.job = Some(Job {
            rx: Some(rx),
            cancel,
            phase: Phase::Writing,
            done: 0,
            total: image_size,
            started: Instant::now(),
        });
        self.step = Step::Writing;
    }

    fn cancel_write(&mut self) {
        if let Some(job) = &self.job {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Drains messages from the writer thread.
    fn poll_job(&mut self) {
        let Some(job) = self.job.as_mut() else { return };
        let Some(rx) = job.rx.as_ref() else { return };

        let mut finished: Option<Result<(), String>> = None;
        loop {
            match rx.try_recv() {
                Ok(Event::Checking { done, total }) => {
                    job.phase = Phase::Checking;
                    job.done = done;
                    job.total = total;
                }
                Ok(Event::Writing { done, total }) => {
                    job.phase = Phase::Writing;
                    job.done = done;
                    job.total = total;
                }
                Ok(Event::Verifying { done, total }) => {
                    job.phase = Phase::Verifying;
                    job.done = done;
                    job.total = total;
                }
                Ok(Event::Finished) => {
                    finished = Some(Ok(()));
                    break;
                }
                Ok(Event::Cancelled) => {
                    finished = Some(Err(
                        "The write was cancelled. The drive is only partly written and should be written again before use.".into(),
                    ));
                    break;
                }
                Ok(Event::Failed(message)) => {
                    finished = Some(Err(message));
                    break;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    finished = Some(Err("The writer stopped unexpectedly.".into()));
                    break;
                }
            }
        }

        if let Some(result) = finished {
            self.job = None;
            self.result = Some(result);
            self.step = Step::Done;
        }
    }

    fn reset(&mut self) {
        self.step = Step::Image;
        self.image_path.clear();
        self.expected_sha256.clear();
        self.checksum_autofilled = false;
        self.checksum_checked = false;
        self.compression = None;
        self.image_size = None;
        self.image_error = None;
        self.selected = None;
        self.confirm_text.clear();
        self.confirm_error = None;
        self.result = None;
        if !self.demo {
            self.refresh_drives();
        }
    }

    fn stepper(&self, ui: &mut egui::Ui) {
        let current = self.step.stepper_index();
        let width = ui.available_width().min(560.0);
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 64.0), Sense::hover());
        let painter = ui.painter_at(rect);
        let spacing = rect.width() / STEP_LABELS.len() as f32;
        let y = rect.top() + 18.0;

        for (i, label) in STEP_LABELS.iter().enumerate() {
            let cx = rect.left() + spacing * (i as f32 + 0.5);
            let center = Pos2::new(cx, y);
            if i > 0 {
                let prev_x = rect.left() + spacing * (i as f32 - 0.5);
                let color = if i <= current { t::BLUE } else { t::OUTLINE };
                painter.line_segment(
                    [Pos2::new(prev_x + 18.0, y), Pos2::new(cx - 18.0, y)],
                    Stroke::new(3.0, color),
                );
            }
            let (fill, text_color, glyph) = if i < current {
                (t::GREEN, t::SURFACE, "✓".to_string())
            } else if i == current {
                (t::BLUE, t::SURFACE, (i + 1).to_string())
            } else {
                (t::SURFACE, t::TEXT_MUTED, (i + 1).to_string())
            };
            let stroke = if i > current { Stroke::new(1.5, t::OUTLINE) } else { Stroke::NONE };
            painter.circle(center, 16.0, fill, stroke);
            painter.text(
                center,
                Align2::CENTER_CENTER,
                glyph,
                FontId::proportional(15.0),
                text_color,
            );
            painter.text(
                Pos2::new(cx, y + 30.0),
                Align2::CENTER_CENTER,
                *label,
                FontId::proportional(13.0),
                if i <= current { t::TEXT } else { t::TEXT_MUTED },
            );
        }
    }

    fn header(&self, ui: &mut egui::Ui) {
        egui::Panel::top("header")
            .frame(
                egui::Frame::new()
                    .fill(t::SURFACE)
                    .inner_margin(egui::Margin::symmetric(24, 14))
                    .stroke(Stroke::new(1.0, t::OUTLINE)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    logo(ui);
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("isoflash")
                            .size(22.0)
                            .family(t::medium())
                            .color(t::TEXT),
                    );
                    ui.label(RichText::new("USB writer").size(15.0).color(t::TEXT_MUTED));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if !self.is_root {
                            ui.label(
                                RichText::new("Not running as administrator")
                                    .size(13.0)
                                    .color(t::YELLOW.gamma_multiply(0.9)),
                            );
                        }
                    });
                });
            });
    }

    fn image_screen(&mut self, ui: &mut egui::Ui) {
        ui.label(t::heading("Choose a disk image"));
        ui.label(t::body("Pick a .iso or .img, or a compressed .gz, .xz or .zst file. Nothing is changed yet."));
        ui.add_space(8.0);

        let checksum_ok = writer::normalize_sha256(&self.expected_sha256).is_ok();

        t::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Image file").size(13.0).color(t::TEXT_MUTED));
            ui.horizontal(|ui| {
                let field_width = (ui.available_width() - 150.0).max(120.0);
                ui.add(
                    egui::TextEdit::singleline(&mut self.image_path)
                        .hint_text("/path/to/image.iso")
                        .desired_width(field_width)
                        .margin(egui::Margin::symmetric(12, 10)),
                );
                if ui.add(t::outlined_button("Browse…")).clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("Disk images", &["iso", "img", "gz", "xz", "zst"])
                        .pick_file()
                    {
                        self.set_image(path);
                    }
                }
            });

            ui.add_space(8.0);
            if let Some(err) = self.image_error.clone() {
                banner_message(ui, t::RED_CONTAINER, t::RED, &err);
            } else if let Some(size) = self.image_size {
                let name = Path::new(&self.image_path)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let format = self.compression.map(|c| c.label()).unwrap_or("Disk image");
                egui::Frame::new()
                    .fill(t::BLUE_CONTAINER)
                    .corner_radius(12)
                    .inner_margin(egui::Margin::symmetric(16, 14))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            disc_icon(ui);
                            ui.vertical(|ui| {
                                ui.label(RichText::new(name).size(16.0).family(t::medium()).color(t::TEXT));
                                ui.label(t::caption(&format!("{} · {} · ready to write", human_size(size), format)));
                            });
                        });
                    });
            }

            ui.add_space(14.0);
            ui.label(RichText::new("Expected SHA-256 (optional)").size(13.0).color(t::TEXT_MUTED));
            ui.add(
                egui::TextEdit::singleline(&mut self.expected_sha256)
                    .hint_text("Paste the checksum from the download page")
                    .desired_width(f32::INFINITY)
                    .margin(egui::Margin::symmetric(12, 10)),
            );
            if self.checksum_autofilled {
                ui.label(t::caption("Filled in from the checksum file published next to this image."));
            } else if !checksum_ok {
                ui.label(RichText::new("A SHA-256 checksum is 64 letters and digits (0-9, a-f).").size(13.0).color(t::RED));
            } else if self.expected_sha256.trim().is_empty() {
                ui.label(t::caption("If you add one, the download is checked before anything is written."));
            } else {
                ui.label(t::caption("The download will be checked against this checksum before writing."));
            }
        });

        ui.add_space(12.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let can_next = self.image_size.is_some() && checksum_ok;
            if ui.add_enabled(can_next, t::primary_button("Next")).clicked() {
                self.step = Step::Drive;
                if !self.demo {
                    self.refresh_drives();
                }
            }
        });
    }

    fn drive_screen(&mut self, ui: &mut egui::Ui) {
        ui.label(t::heading("Choose a USB drive"));
        ui.label(t::body("Only removable drives are listed. The system disk is never shown."));
        ui.add_space(8.0);

        if let Some(err) = self.drives_error.clone() {
            banner_message(ui, t::RED_CONTAINER, t::RED, &err);
        } else if self.drives.is_empty() {
            t::card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    ui.add_space(16.0);
                    ui.label(RichText::new("No USB drives found").size(18.0).family(t::medium()));
                    ui.label(t::body("Plug in a drive of at least 4 GB, then press Refresh."));
                    ui.add_space(16.0);
                });
            });
        }

        let visible: Vec<Drive> = self
            .drives
            .iter()
            .filter(|d| self.show_large || d.size <= devices::LARGE_DRIVE_BYTES)
            .cloned()
            .collect();
        let hidden = self.drives.len() - visible.len();
        for drive in &visible {
            let selected = self.selected.as_deref() == Some(drive.path.as_str());
            let (stroke_color, fill) = if selected {
                (t::BLUE, t::BLUE_CONTAINER)
            } else {
                (t::OUTLINE, t::SURFACE)
            };
            let response = egui::Frame::new()
                .fill(fill)
                .stroke(Stroke::new(if selected { 2.0 } else { 1.0 }, stroke_color))
                .corner_radius(CornerRadius::same(t::CARD_RADIUS))
                .inner_margin(egui::Margin::symmetric(20, 16))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        usb_icon(ui, selected);
                        ui.add_space(8.0);
                        ui.vertical(|ui| {
                            ui.label(RichText::new(drive.display_name()).size(17.0).family(t::medium()).color(t::TEXT));
                            ui.label(t::caption(&format!(
                                "{} · {} · {}",
                                drive.path,
                                human_size(drive.size),
                                if drive.mountpoints.is_empty() { "not mounted".to_string() } else { "mounted (will be unmounted)".to_string() }
                            )));
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if selected {
                                ui.label(RichText::new("✓").size(20.0).family(t::medium()).color(t::BLUE));
                            }
                        });
                    });
                })
                .response
                .interact(Sense::click());
            if response.clicked() {
                self.selected = Some(drive.path.clone());
                self.confirm_error = None;
            }
            ui.add_space(4.0);
        }

        ui.add_space(8.0);
        ui.checkbox(
            &mut self.show_large,
            format!("Show drives over {} ({hidden} hidden)", human_size(devices::LARGE_DRIVE_BYTES)),
        );
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if ui.add(t::outlined_button("Back")).clicked() {
                self.step = Step::Image;
            }
            if ui.add(t::outlined_button("Refresh")).clicked() && !self.demo {
                self.refresh_drives();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let can_next = self.selected.is_some();
                if ui.add_enabled(can_next, t::primary_button("Next")).clicked() {
                    self.step = Step::Confirm;
                    self.confirm_text.clear();
                    self.confirm_error = None;
                }
            });
        });
    }

    fn confirm_screen(&mut self, ui: &mut egui::Ui) {
        let Some(drive) = self.selected_drive().cloned() else {
            self.step = Step::Drive;
            return;
        };
        let image_name = Path::new(&self.image_path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();

        ui.label(t::heading("Ready to erase and write"));
        ui.label(t::body("Everything on the drive will be permanently deleted."));
        ui.add_space(8.0);

        banner_message(
            ui,
            t::YELLOW_CONTAINER,
            t::YELLOW,
            &format!("All data on {} ({}) will be lost.", drive.path, drive.display_name()),
        );
        ui.add_space(8.0);

        t::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            summary_row(ui, "Image", &image_name);
            summary_row(ui, "Image size", &human_size(self.image_size.unwrap_or(0)));
            summary_row(ui, "Drive", &format!("{} · {}", drive.path, human_size(drive.size)));
            summary_row(ui, "Verification", "On: the drive is read back and compared");
        });

        ui.add_space(8.0);
        t::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(format!("Type “{}” to confirm", drive.name)).size(15.0).family(t::medium()));
            ui.add_space(4.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.confirm_text)
                    .hint_text(drive.name.clone())
                    .desired_width(260.0)
                    .margin(egui::Margin::symmetric(12, 10)),
            );
        });

        if !self.is_root {
            ui.add_space(8.0);
            banner_message(
                ui,
                t::BLUE_CONTAINER,
                t::BLUE,
                "Writing to a drive needs administrator rights. Close this window and start isoflash with sudo.",
            );
        }
        if let Some(err) = self.confirm_error.clone() {
            ui.add_space(8.0);
            banner_message(ui, t::RED_CONTAINER, t::RED, &err);
        }

        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if ui.add(t::outlined_button("Back")).clicked() {
                self.step = Step::Drive;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let typed_ok = self.confirm_text.trim() == drive.name;
                let can_write = typed_ok && self.is_root;
                if ui.add_enabled(can_write, t::danger_button("Erase and write")).clicked() {
                    if self.demo {
                        self.job = Some(Job {
                            rx: None,
                            cancel: Arc::new(AtomicBool::new(false)),
                            phase: Phase::Writing,
                            done: 0,
                            total: self.image_size.unwrap_or(1),
                            started: Instant::now(),
                        });
                        self.step = Step::Writing;
                    } else {
                        self.start_write();
                    }
                }
            });
        });
    }

    fn writing_screen(&mut self, ui: &mut egui::Ui) {
        let Some(job) = self.job.as_ref() else { return };
        let fraction = if job.total == 0 { 0.0 } else { (job.done as f32 / job.total as f32).clamp(0.0, 1.0) };
        let elapsed = job.started.elapsed().as_secs_f64().max(0.001);
        let speed = job.done as f64 / elapsed;
        let remaining = job.total.saturating_sub(job.done);
        let eta = if speed > 0.0 { Some(remaining as f64 / speed) } else { None };
        let phase = job.phase;
        let done = job.done;
        let total = job.total;

        let (title, subtitle) = match phase {
            Phase::Checking => (
                "Checking the download",
                "Making sure the file matches the checksum before anything is written.",
            ),
            Phase::Writing => ("Writing image", "Keep the drive plugged in until the process finishes."),
            Phase::Verifying => ("Verifying the drive", "Reading the drive back to make sure it matches the image."),
        };
        ui.label(t::heading(title));
        ui.label(t::body(subtitle));
        ui.add_space(8.0);

        t::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.add_space(8.0);
                ui.label(
                    RichText::new(format!("{:.0}%", fraction * 100.0))
                        .size(48.0)
                        .family(t::medium())
                        .color(t::BLUE),
                );
                ui.add_space(4.0);
            });
            ui.add(
                egui::ProgressBar::new(fraction)
                    .desired_height(14.0)
                    .corner_radius(7)
                    .fill(t::BLUE),
            );
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.label(t::caption(&format!("{} of {}", human_size(done), human_size(total))));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let eta_text = match eta {
                        Some(secs) if speed > 0.0 && fraction < 1.0 => format!(
                            "{}/s · about {} left",
                            human_size(speed as u64),
                            format_duration(secs)
                        ),
                        _ => String::new(),
                    };
                    ui.label(t::caption(&eta_text));
                });
            });
        });

        ui.add_space(12.0);
        ui.horizontal(|ui| {
            let cancel_enabled = phase != Phase::Verifying;
            if ui.add_enabled(cancel_enabled, t::outlined_button("Cancel")).clicked() {
                self.cancel_write();
            }
        });
    }

    fn done_screen(&mut self, ui: &mut egui::Ui) {
        let outcome = self.result.clone().unwrap_or(Ok(()));
        match outcome {
            Ok(()) => {
                ui.add_space(12.0);
                ui.vertical_centered(|ui| {
                    check_icon(ui);
                    ui.add_space(12.0);
                    ui.label(t::heading("Your drive is ready"));
                    ui.label(t::body(if self.checksum_checked {
                "The download's checksum matched, the image was written, and the drive was read back and verified."
            } else {
                "The image was written and verified. You can unplug the drive now."
            }));
                });
            }
            Err(message) => {
                ui.add_space(12.0);
                ui.vertical_centered(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(72.0), Sense::hover());
                    let painter = ui.painter_at(rect);
                    painter.circle_filled(rect.center(), 36.0, t::RED_CONTAINER);
                    painter.circle_filled(rect.center(), 24.0, t::RED);
                    painter.text(rect.center(), Align2::CENTER_CENTER, "!", FontId::proportional(26.0), t::SURFACE);
                    ui.label(t::heading("The drive was not written"));
                });
                ui.add_space(8.0);
                banner_message(ui, t::RED_CONTAINER, t::RED, &message);
            }
        }
        ui.add_space(16.0);
        ui.vertical_centered(|ui| {
            let label = if matches!(self.result, Some(Err(_))) { "Try again" } else { "Write another" };
            if ui.add(t::primary_button(label)).clicked() {
                self.reset();
            }
        });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if self.step == Step::Writing {
            self.poll_job();
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }

        self.header(ui);

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(t::BACKGROUND).inner_margin(egui::Margin::symmetric(32, 24)))
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.set_max_width(640.0);
                    self.stepper(ui);
                    ui.add_space(16.0);
                });
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let column = 640.0_f32.min(ui.available_width());
                    let pad = ((ui.available_width() - column) / 2.0).max(0.0);
                    ui.horizontal_top(|ui| {
                        ui.add_space(pad);
                        ui.vertical(|ui| {
                            ui.set_width(column);
                            ui.add_space(4.0);
                            match self.step {
                                Step::Image => self.image_screen(ui),
                                Step::Drive => self.drive_screen(ui),
                                Step::Confirm => self.confirm_screen(ui),
                                Step::Writing => self.writing_screen(ui),
                                Step::Done => self.done_screen(ui),
                            }
                        });
                    });
                });
            });
    }
}

fn read_is_root() -> bool {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("Uid:"))
                .and_then(|l| l.split_whitespace().nth(1).map(|uid| uid == "0"))
        })
        .unwrap_or(false)
}

fn format_duration(seconds: f64) -> String {
    let total = seconds.round() as u64;
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h} h {m} min")
    } else if m > 0 {
        format!("{m} min {s} s")
    } else {
        format!("{s} s")
    }
}

fn banner_message(ui: &mut egui::Ui, fill: Color32, accent: Color32, message: &str) {
    t::banner(fill, accent).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(message).size(14.0).color(t::TEXT));
    });
}

fn summary_row(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(14.0).color(t::TEXT_MUTED));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(value).size(14.0).family(t::medium()).color(t::TEXT));
        });
    });
    ui.add_space(4.0);
}

/// Four-colour mark: a 2×2 grid of rounded squares.
fn logo(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
    let painter = ui.painter_at(rect);
    let half = rect.width() / 2.0 - 2.0;
    let colors = [t::BLUE, t::RED, t::YELLOW, t::GREEN];
    for (i, color) in colors.iter().enumerate() {
        let col = (i % 2) as f32;
        let row = (i / 2) as f32;
        let min = rect.min + Vec2::new(col * (half + 4.0), row * (half + 4.0));
        painter.rect_filled(Rect::from_min_size(min, Vec2::splat(half)), CornerRadius::same(6), *color);
    }
}

fn usb_icon(ui: &mut egui::Ui, selected: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
    let painter = ui.painter_at(rect);
    let bg = if selected { t::SURFACE } else { t::BLUE_CONTAINER };
    painter.rect_filled(rect, CornerRadius::same(12), bg);
    let body = Rect::from_center_size(rect.center() + Vec2::new(0.0, -2.0), Vec2::new(18.0, 24.0));
    painter.rect_filled(body, CornerRadius::same(4), t::BLUE);
    let cap = Rect::from_center_size(rect.center() + Vec2::new(0.0, 12.0), Vec2::new(10.0, 6.0));
    painter.rect_filled(cap, CornerRadius::same(2), t::TEXT_MUTED);
}

fn disc_icon(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.circle_filled(rect.center(), 20.0, t::SURFACE);
    painter.circle_filled(rect.center(), 8.0, t::BLUE);
    painter.circle_filled(rect.center(), 3.0, t::SURFACE);
}

fn check_icon(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(72.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.circle_filled(rect.center(), 36.0, t::GREEN_CONTAINER);
    painter.circle_filled(rect.center(), 24.0, t::GREEN);
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        "✓",
        FontId::proportional(26.0),
        t::SURFACE,
    );
}
