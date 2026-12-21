//! The four-step interface: pick an image, pick a drive, confirm, write.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, Context, CornerRadius, FontId, Key, Layout, Pos2, Rect, RichText, Sense, Stroke, Vec2,
};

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
/// How often the drive list is re-read while the drive step is open.
const DRIVE_SCAN_EVERY: Duration = Duration::from_secs(2);
/// Number of throughput samples kept for the sparkline.
const SPEED_SAMPLES: usize = 90;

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
    /// Recent throughput in MB/s, oldest first.
    speeds: Vec<f32>,
    last_sample_at: Instant,
    last_sample_done: u64,
}

impl Job {
    fn new(rx: Option<Receiver<Event>>, cancel: Arc<AtomicBool>, total: u64, started: Instant) -> Self {
        Job {
            rx,
            cancel,
            phase: Phase::Writing,
            done: 0,
            total,
            started,
            speeds: Vec::new(),
            last_sample_at: started,
            last_sample_done: 0,
        }
    }

    /// Records a throughput sample at most every quarter second.
    fn sample_speed(&mut self) {
        let dt = self.last_sample_at.elapsed().as_secs_f32();
        if dt < 0.25 {
            return;
        }
        let bytes = self.done.saturating_sub(self.last_sample_done) as f32;
        self.speeds.push(bytes / dt / 1_000_000.0);
        if self.speeds.len() > SPEED_SAMPLES {
            self.speeds.remove(0);
        }
        self.last_sample_at = Instant::now();
        self.last_sample_done = self.done;
    }
}

pub struct App {
    step: Step,
    step_started: Instant,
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
    last_scan: Instant,

    confirm_text: String,
    confirm_error: Option<String>,

    job: Option<Job>,
    /// Set when the Done step is shown: `Ok` on success, otherwise the reason.
    result: Option<Result<(), String>>,
    finished_in: Option<Duration>,
    copied_error: bool,
}

impl App {
    /// Builds the app. `demo` fills in sample data; `screen` and `progress` pick a state for screenshots.
    pub fn new(demo: bool, screen: Option<&str>, progress: Option<f32>) -> Self {
        let mut app = App {
            step: Step::Image,
            step_started: Instant::now(),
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
            last_scan: Instant::now(),
            confirm_text: String::new(),
            confirm_error: None,
            job: None,
            result: None,
            finished_in: None,
            copied_error: false,
        };

        if demo {
            app.is_root = true;
            app.image_path = "/home/user/Downloads/ubuntu-24.04.2-desktop-amd64.iso".into();
            app.image_size = Some(6_100_000_000);
            app.compression = Some(writer::Compression::None);
            app.drives = devices::demo_drives();
            app.selected = app
                .drives
                .iter()
                .find(|d| d.size <= devices::LARGE_DRIVE_BYTES)
                .map(|d| d.path.clone());
        } else {
            app.refresh_drives();
        }

        match screen {
            Some("drive") => app.step = Step::Drive,
            Some("confirm") => {
                app.step = Step::Confirm;
                app.confirm_text = app.selected_drive().map(|d| d.name.clone()).unwrap_or_default();
            }
            Some("writing") => {
                app.step = Step::Writing;
                let total = app.image_size.unwrap_or(1);
                let fraction = progress.unwrap_or(0.0).clamp(0.0, 1.0);
                let mut job = Job::new(None, Arc::new(AtomicBool::new(false)), total, Instant::now() - Duration::from_secs(40));
                job.done = (total as f64 * fraction as f64) as u64;
                job.speeds = (0..SPEED_SAMPLES)
                    .map(|i| 92.0 + 14.0 * (i as f32 * 0.21).sin() + 6.0 * (i as f32 * 0.7).cos())
                    .collect();
                app.job = Some(job);
            }
            Some("done") => {
                app.step = Step::Done;
                app.result = Some(Ok(()));
                app.finished_in = Some(Duration::from_secs(74));
                app.checksum_checked = true;
            }
            Some("failed") => {
                app.step = Step::Done;
                app.result = Some(Err(
                    "Verification failed: the drive does not match the image. Try a different drive.".into(),
                ));
                app.finished_in = Some(Duration::from_secs(41));
            }
            _ => {}
        }
        app
    }

    fn go_to(&mut self, step: Step) {
        self.step = step;
        self.step_started = Instant::now();
    }

    fn refresh_drives(&mut self) {
        self.last_scan = Instant::now();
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

    fn image_ready(&self) -> bool {
        self.image_size.is_some() && writer::normalize_sha256(&self.expected_sha256).is_ok()
    }

    /// The typed drive name matches and the process can write to a block device.
    fn can_write(&self) -> bool {
        let typed_ok = self
            .selected_drive()
            .map(|d| self.confirm_text.trim() == d.name)
            .unwrap_or(false);
        typed_ok && self.is_root
    }

    fn can_advance(&self) -> bool {
        match self.step {
            Step::Image => self.image_ready(),
            Step::Drive => self.selected.is_some(),
            _ => false,
        }
    }

    fn advance(&mut self) {
        match self.step {
            Step::Image if self.image_ready() => {
                self.go_to(Step::Drive);
                if !self.demo {
                    self.refresh_drives();
                }
            }
            Step::Drive if self.selected.is_some() => {
                self.confirm_text.clear();
                self.confirm_error = None;
                self.go_to(Step::Confirm);
            }
            _ => {}
        }
    }

    fn back(&mut self) {
        match self.step {
            Step::Drive => self.go_to(Step::Image),
            Step::Confirm => self.go_to(Step::Drive),
            _ => {}
        }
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

        if self.demo {
            self.checksum_checked = writer::normalize_sha256(&self.expected_sha256).ok().flatten().is_some();
            self.job = Some(Job::new(None, Arc::new(AtomicBool::new(false)), image_size, Instant::now()));
            self.go_to(Step::Writing);
            return;
        }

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

        self.job = Some(Job::new(Some(rx), cancel, image_size, Instant::now()));
        self.go_to(Step::Writing);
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
        job.sample_speed();

        if let Some(result) = finished {
            self.finished_in = self.job.as_ref().map(|j| j.started.elapsed());
            self.job = None;
            self.result = Some(result);
            self.copied_error = false;
            self.go_to(Step::Done);
        }
    }

    fn reset(&mut self) {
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
        self.finished_in = None;
        self.go_to(Step::Image);
        if !self.demo {
            self.refresh_drives();
        }
    }

    /// Keyboard shortcuts: Enter continues, Esc goes back, Ctrl+O browses for an image.
    /// Enter never starts a write; erasing a drive always needs the typed name and a click.
    fn handle_keys(&mut self, ctx: &Context) {
        let (enter, escape, browse) = ctx.input(|i| {
            (
                i.key_pressed(Key::Enter),
                i.key_pressed(Key::Escape),
                i.modifiers.command && i.key_pressed(Key::O),
            )
        });
        if escape && !matches!(self.step, Step::Writing | Step::Done) {
            self.back();
        }
        if enter && self.can_advance() {
            self.advance();
        }
        if browse && self.step == Step::Image {
            self.browse();
        }
    }

    fn browse(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Disk images", &["iso", "img", "gz", "xz", "zst"])
            .pick_file()
        {
            self.set_image(path);
        }
    }

    /// Accepts a file dropped onto the window, from any step before writing starts.
    fn handle_drop(&mut self, ctx: &Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if let Some(path) = dropped.into_iter().next() {
            if !matches!(self.step, Step::Writing) {
                self.set_image(path);
                self.go_to(Step::Image);
            }
        }
    }

    /// Returns true when the theme toggle was pressed.
    fn header(&self, ui: &mut egui::Ui) -> bool {
        let mut toggle = false;
        egui::Panel::top("header")
            .frame(
                egui::Frame::new()
                    .fill(t::surface())
                    .inner_margin(egui::Margin::symmetric(24, 12))
                    .stroke(Stroke::new(1.0, t::outline())),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    logo(ui);
                    ui.add_space(4.0);
                    ui.label(RichText::new("isoflash").size(22.0).family(t::medium()).color(t::text()));
                    ui.label(RichText::new("USB writer").size(15.0).color(t::text_muted()));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let label = if t::is_dark() { "Light mode" } else { "Dark mode" };
                        let button = egui::Button::new(RichText::new(label).size(14.0).family(t::medium()).color(t::blue()))
                            .fill(t::surface())
                            .stroke(Stroke::new(1.0, t::outline()))
                            .corner_radius(t::PILL_RADIUS)
                            .min_size(Vec2::new(0.0, 34.0));
                        if ui.add(button).on_hover_text("Switch between light and dark colours").clicked() {
                            toggle = true;
                        }
                        ui.add_space(8.0);
                        if self.is_root {
                            chip(ui, "Administrator", t::green_container(), t::green());
                        } else {
                            chip(ui, "Needs sudo to write", t::yellow_container(), t::yellow());
                        }
                    });
                });
            });
        toggle
    }

    /// Draws the four-step tracker. Completed steps can be clicked to go back to them.
    fn stepper(&self, ui: &mut egui::Ui) -> Option<Step> {
        let current = self.step.stepper_index();
        let can_go_back = matches!(self.step, Step::Drive | Step::Confirm);
        let width = ui.available_width().min(560.0);
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 64.0), Sense::hover());
        let painter = ui.painter_at(rect);
        let spacing = rect.width() / STEP_LABELS.len() as f32;
        let y = rect.top() + 18.0;
        let mut target = None;

        for (i, label) in STEP_LABELS.iter().enumerate() {
            let cx = rect.left() + spacing * (i as f32 + 0.5);
            let center = Pos2::new(cx, y);
            if i > 0 {
                let prev_x = rect.left() + spacing * (i as f32 - 0.5);
                let color = if i <= current { t::blue() } else { t::outline() };
                painter.line_segment(
                    [Pos2::new(prev_x + 18.0, y), Pos2::new(cx - 18.0, y)],
                    Stroke::new(3.0, color),
                );
            }
            let (fill, text_color, glyph) = if i < current {
                (t::green(), t::on_accent(), "✓".to_string())
            } else if i == current {
                (t::blue(), t::on_accent(), (i + 1).to_string())
            } else {
                (t::surface(), t::text_muted(), (i + 1).to_string())
            };
            let stroke = if i > current { Stroke::new(1.5, t::outline()) } else { Stroke::NONE };
            painter.circle(center, 16.0, fill, stroke);
            painter.text(center, Align2::CENTER_CENTER, glyph, FontId::proportional(15.0), text_color);
            painter.text(
                Pos2::new(cx, y + 30.0),
                Align2::CENTER_CENTER,
                *label,
                FontId::proportional(13.0),
                if i <= current { t::text() } else { t::text_muted() },
            );

            // Clickable hit area for earlier steps.
            if i < current && can_go_back {
                let hit = Rect::from_center_size(center + Vec2::new(0.0, 14.0), Vec2::new(spacing - 8.0, 60.0));
                let response = ui.interact(hit, ui.make_persistent_id(("step", i)), Sense::click());
                response.clone().on_hover_cursor(egui::CursorIcon::PointingHand);
                if response.clicked() {
                    target = Some(match i {
                        0 => Step::Image,
                        1 => Step::Drive,
                        _ => Step::Confirm,
                    });
                }
            }
        }
        target
    }

    fn image_screen(&mut self, ui: &mut egui::Ui) {
        ui.label(t::heading("Choose a disk image"));
        ui.label(t::body("Pick a .iso or .img, or a compressed .gz, .xz or .zst file. Nothing is changed yet."));
        ui.add_space(8.0);

        let checksum_ok = writer::normalize_sha256(&self.expected_sha256).is_ok();
        let hovering_file = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());

        let frame = if hovering_file {
            t::card().stroke(Stroke::new(2.0, t::blue())).fill(t::blue_container())
        } else {
            t::card()
        };
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Image file").size(13.0).color(t::text_muted()));
            ui.horizontal(|ui| {
                let field_width = (ui.available_width() - 150.0).max(120.0);
                ui.add(
                    egui::TextEdit::singleline(&mut self.image_path)
                        .hint_text("/path/to/image.iso")
                        .desired_width(field_width)
                        .margin(egui::Margin::symmetric(12, 10)),
                );
                if ui
                    .add(t::outlined_button("Browse…"))
                    .on_hover_text("Ctrl+O")
                    .clicked()
                {
                    self.browse();
                }
            });

            ui.add_space(8.0);
            if hovering_file {
                ui.label(RichText::new("Drop the image to choose it").size(15.0).family(t::medium()).color(t::blue()));
            } else if let Some(err) = self.image_error.clone() {
                banner_message(ui, t::red_container(), t::red(), &err);
            } else if let Some(size) = self.image_size {
                let name = Path::new(&self.image_path)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let format = self.compression.map(|c| c.label()).unwrap_or("Disk image");
                egui::Frame::new()
                    .fill(t::blue_container())
                    .corner_radius(12)
                    .inner_margin(egui::Margin::symmetric(16, 14))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            disc_icon(ui);
                            ui.vertical(|ui| {
                                ui.label(RichText::new(name).size(16.0).family(t::medium()).color(t::text()));
                                ui.label(t::caption(&format!("{} · {} · ready to write", human_size(size), format)));
                            });
                        });
                    });
            } else {
                ui.label(t::caption("Or drag an image file onto this window."));
            }

            ui.add_space(14.0);
            ui.label(RichText::new("Expected SHA-256 (optional)").size(13.0).color(t::text_muted()));
            ui.add(
                egui::TextEdit::singleline(&mut self.expected_sha256)
                    .hint_text("Paste the checksum from the download page")
                    .desired_width(f32::INFINITY)
                    .margin(egui::Margin::symmetric(12, 10)),
            );
            if self.checksum_autofilled {
                ui.label(t::caption("Filled in from the checksum file published next to this image."));
            } else if !checksum_ok {
                ui.label(RichText::new("A SHA-256 checksum is 64 letters and digits (0-9, a-f).").size(13.0).color(t::red()));
            } else if self.expected_sha256.trim().is_empty() {
                ui.label(t::caption("If you add one, the download is checked before anything is written."));
            } else {
                ui.label(t::caption("The download will be checked against this checksum before writing."));
            }
        });

        ui.add_space(12.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let can_next = self.image_ready();
            if ui
                .add_enabled(can_next, t::primary_button("Next"))
                .on_hover_text("Enter")
                .clicked()
            {
                self.advance();
            }
        });
    }

    fn drive_screen(&mut self, ui: &mut egui::Ui) {
        ui.label(t::heading("Choose a USB drive"));
        ui.label(t::body("Only removable drives are listed. The system disk is never shown."));
        ui.add_space(8.0);

        if !self.demo {
            ui.horizontal(|ui| {
                live_dot(ui);
                ui.label(t::caption("Watching for USB drives. Plug one in and it appears here."));
            });
            ui.add_space(4.0);
        }

        if let Some(err) = self.drives_error.clone() {
            banner_message(ui, t::red_container(), t::red(), &err);
        } else if self.drives.is_empty() {
            t::card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    ui.add_space(16.0);
                    ui.label(RichText::new("No USB drives found").size(18.0).family(t::medium()));
                    ui.label(t::body("Plug in a drive of at least 4 GB."));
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
                (t::blue(), t::blue_container())
            } else {
                (t::outline(), t::surface())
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
                            ui.label(RichText::new(drive.display_name()).size(17.0).family(t::medium()).color(t::text()));
                            ui.label(t::caption(&format!(
                                "{} · {} · {}",
                                drive.path,
                                human_size(drive.size),
                                if drive.mountpoints.is_empty() {
                                    "not mounted".to_string()
                                } else {
                                    "mounted (will be unmounted)".to_string()
                                }
                            )));
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if selected {
                                ui.label(RichText::new("✓").size(20.0).family(t::medium()).color(t::blue()));
                            }
                        });
                    });
                })
                .response
                .interact(Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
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
            if ui.add(t::outlined_button("Back")).on_hover_text("Esc").clicked() {
                self.back();
            }
            if ui.add(t::outlined_button("Refresh")).clicked() && !self.demo {
                self.refresh_drives();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let can_next = self.selected.is_some();
                if ui.add_enabled(can_next, t::primary_button("Next")).on_hover_text("Enter").clicked() {
                    self.advance();
                }
            });
        });
    }

    fn confirm_screen(&mut self, ui: &mut egui::Ui) {
        let Some(drive) = self.selected_drive().cloned() else {
            self.go_to(Step::Drive);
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
            t::yellow_container(),
            t::yellow(),
            &format!("All data on {} ({}) will be lost.", drive.path, drive.display_name()),
        );
        ui.add_space(8.0);

        t::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            summary_row(ui, "Image", &format!("{image_name} · {}", human_size(self.image_size.unwrap_or(0))));
            summary_row(ui, "Drive", &format!("{} · {}", drive.path, human_size(drive.size)));
            summary_row(
                ui,
                "Checksum",
                if self.checksum_autofilled || self.expected_sha256.trim().len() == 64 {
                    "Checked before writing"
                } else {
                    "Not provided"
                },
            );
            summary_row(ui, "Verification", "On: the drive is read back and compared");
        });

        ui.add_space(8.0);
        t::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(format!("Type “{}” to confirm", drive.name)).size(15.0).family(t::medium()));
            ui.add_space(4.0);
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.confirm_text)
                    .hint_text(drive.name.clone())
                    .desired_width(260.0)
                    .margin(egui::Margin::symmetric(12, 10)),
            );
            if self.confirm_text.trim() == drive.name {
                response.request_focus();
                ui.label(t::caption("Name matches. Press “Erase and write” to start."));
            }
        });

        if !self.is_root {
            ui.add_space(8.0);
            banner_message(
                ui,
                t::blue_container(),
                t::blue(),
                "Writing to a drive needs administrator rights. Close this window and start isoflash with sudo.",
            );
        }
        if let Some(err) = self.confirm_error.clone() {
            ui.add_space(8.0);
            banner_message(ui, t::red_container(), t::red(), &err);
        }

        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if ui.add(t::outlined_button("Back")).on_hover_text("Esc").clicked() {
                self.back();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let can_write = self.can_write();
                if ui.add_enabled(can_write, t::danger_button("Erase and write")).clicked() {
                    self.start_write();
                }
            });
        });
    }

    fn writing_screen(&mut self, ui: &mut egui::Ui) {
        let Some(job) = self.job.as_ref() else { return };
        let fraction = if job.total == 0 { 0.0 } else { (job.done as f32 / job.total as f32).clamp(0.0, 1.0) };
        let elapsed = job.started.elapsed().as_secs_f64().max(0.001);
        let average = job.done as f64 / elapsed;
        let current_speed = job.speeds.last().copied().map(|mb| mb as f64 * 1_000_000.0).unwrap_or(average);
        let remaining = job.total.saturating_sub(job.done);
        let eta = if current_speed > 0.0 { Some(remaining as f64 / current_speed) } else { None };
        let phase = job.phase;
        let done = job.done;
        let total = job.total;
        let speeds = job.speeds.clone();
        let checked = self.checksum_checked;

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
        ui.add_space(12.0);

        stage_tracker(ui, phase, checked);
        ui.add_space(12.0);

        t::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                progress_ring(ui, fraction, phase);
                ui.add_space(12.0);
                ui.vertical(|ui| {
                    stat(ui, "Written", &format!("{} of {}", human_size(done), human_size(total)));
                    stat(
                        ui,
                        "Speed",
                        &if phase == Phase::Verifying {
                            "reading back".to_string()
                        } else {
                            format!("{}/s", human_size(current_speed as u64))
                        },
                    );
                    stat(
                        ui,
                        "Time left",
                        &match eta {
                            Some(secs) if fraction < 1.0 => format!("about {}", format_duration(secs)),
                            _ => "almost done".to_string(),
                        },
                    );
                });
            });
        });

        ui.add_space(12.0);
        t::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Throughput").size(14.0).family(t::medium()).color(t::text()));
            ui.add_space(6.0);
            sparkline(ui, &speeds);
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
        let took = self.finished_in.map(|d| format_duration(d.as_secs_f64())).unwrap_or_else(|| "—".into());
        let image_name = Path::new(&self.image_path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let drive_name = self
            .selected_drive()
            .map(|d| format!("{} · {}", d.display_name(), d.path))
            .unwrap_or_else(|| "—".into());

        match outcome.clone() {
            Ok(()) => {
                ui.add_space(8.0);
                ui.vertical_centered(|ui| {
                    check_icon(ui);
                    ui.add_space(8.0);
                    ui.label(t::heading("Your drive is ready"));
                    ui.label(t::body("The image was written and verified. You can unplug the drive now."));
                });
                ui.add_space(16.0);
                t::card().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    summary_row(ui, "Image", &image_name);
                    summary_row(ui, "Drive", &drive_name);
                    summary_row(ui, "Time taken", &took);
                    summary_row(
                        ui,
                        "Checksum",
                        if self.checksum_checked { "Matched the published SHA-256" } else { "Not provided" },
                    );
                    summary_row(ui, "Read-back check", "Passed");
                });
            }
            Err(message) => {
                ui.add_space(8.0);
                ui.vertical_centered(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(72.0), Sense::hover());
                    let painter = ui.painter_at(rect);
                    painter.circle_filled(rect.center(), 36.0, t::red_container());
                    painter.circle_filled(rect.center(), 24.0, t::red());
                    painter.text(rect.center(), Align2::CENTER_CENTER, "!", FontId::proportional(26.0), t::on_accent());
                    ui.label(t::heading("The drive was not written"));
                });
                ui.add_space(12.0);
                banner_message(ui, t::red_container(), t::red(), &message);
                ui.add_space(8.0);
                ui.vertical_centered(|ui| {
                    if ui.add(t::outlined_button(if self.copied_error { "Copied" } else { "Copy error" })).clicked() {
                        ui.ctx().copy_text(message.clone());
                        self.copied_error = true;
                    }
                });
            }
        }

        ui.add_space(20.0);
        ui.vertical_centered(|ui| {
            let label = if outcome.is_err() { "Try again" } else { "Write another" };
            if ui.add(t::primary_button(label)).clicked() {
                self.reset();
            }
        });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_keys(&ctx);
        self.handle_drop(&ctx);

        if self.step == Step::Writing {
            self.poll_job();
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if self.step == Step::Drive && !self.demo {
            if self.last_scan.elapsed() >= DRIVE_SCAN_EVERY {
                self.refresh_drives();
            }
            ctx.request_repaint_after(DRIVE_SCAN_EVERY);
        }

        if self.header(ui) {
            t::set_dark(!t::is_dark());
            t::apply(&ctx);
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(t::background()).inner_margin(egui::Margin::symmetric(32, 24)))
            .show(ui, |ui| {
                let mut jump = None;
                ui.vertical_centered(|ui| {
                    ui.set_max_width(640.0);
                    jump = self.stepper(ui);
                    ui.add_space(16.0);
                });
                if let Some(step) = jump {
                    self.go_to(step);
                }

                egui::ScrollArea::vertical().show(ui, |ui| {
                    let column = 640.0_f32.min(ui.available_width());
                    let pad = ((ui.available_width() - column) / 2.0).max(0.0);
                    ui.horizontal_top(|ui| {
                        ui.add_space(pad);
                        ui.vertical(|ui| {
                            ui.set_width(column);
                            ui.add_space(4.0);

                            // Gentle fade-in when the step changes.
                            let fade = (self.step_started.elapsed().as_secs_f32() / 0.2).min(1.0);
                            if fade < 1.0 {
                                ctx.request_repaint();
                            }
                            ui.multiply_opacity(fade);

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

/// Three-stage tracker: checksum (if one was given), write, verify.
fn stage_tracker(ui: &mut egui::Ui, phase: Phase, checked: bool) {
    let mut stages: Vec<(&str, u8)> = Vec::new();
    if checked {
        stages.push(("Checksum", 0));
    }
    stages.push(("Write", 1));
    stages.push(("Verify", 2));
    let active = match phase {
        Phase::Checking => 0,
        Phase::Writing => 1,
        Phase::Verifying => 2,
    };
    ui.horizontal(|ui| {
        for (name, order) in stages {
            let state = if order < active {
                2 // done
            } else if order == active {
                1 // active
            } else {
                0 // pending
            };
            let (fill, fg, glyph) = match state {
                2 => (t::green_container(), t::green(), "✓"),
                1 => (t::blue_container(), t::blue(), "●"),
                _ => (t::surface(), t::text_muted(), "○"),
            };
            egui::Frame::new()
                .fill(fill)
                .stroke(Stroke::new(1.0, if state == 0 { t::outline() } else { fg.gamma_multiply(0.5) }))
                .corner_radius(CornerRadius::same(t::PILL_RADIUS))
                .inner_margin(egui::Margin::symmetric(14, 6))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(format!("{glyph}  {name}"))
                            .size(14.0)
                            .family(t::medium())
                            .color(fg),
                    );
                });
        }
    });
}

/// Circular progress indicator with the percentage in the middle.
fn progress_ring(ui: &mut egui::Ui, fraction: f32, phase: Phase) {
    let size = 132.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let painter = ui.painter_at(rect);
    let center = rect.center();
    let radius = size / 2.0 - 8.0;
    painter.circle_stroke(center, radius, Stroke::new(10.0, t::outline()));

    let color = if phase == Phase::Verifying { t::green() } else { t::blue() };
    let segments = ((fraction * 120.0).ceil() as usize).max(1);
    if fraction > 0.0 {
        let points: Vec<Pos2> = (0..=segments)
            .map(|i| {
                let angle = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * fraction * (i as f32 / segments as f32);
                center + Vec2::angled(angle) * radius
            })
            .collect();
        painter.line(points, Stroke::new(10.0, color));
    }
    painter.text(
        center,
        Align2::CENTER_CENTER,
        format!("{:.0}%", fraction * 100.0),
        FontId::proportional(28.0),
        color,
    );
}

fn stat(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.add_sized([96.0, 22.0], egui::Label::new(RichText::new(label).size(13.0).color(t::text_muted())));
        ui.label(RichText::new(value).size(15.0).family(t::medium()).color(t::text()));
    });
    ui.add_space(4.0);
}

/// Line chart of recent write speeds.
fn sparkline(ui: &mut egui::Ui, samples: &[f32]) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 88.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.line_segment(
        [rect.left_bottom(), rect.right_bottom()],
        Stroke::new(1.0, t::outline()),
    );
    if samples.len() < 2 {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "Measuring…",
            FontId::proportional(13.0),
            t::text_muted(),
        );
        return;
    }
    let max = samples.iter().copied().fold(1.0_f32, f32::max);
    let step = rect.width() / (samples.len() - 1) as f32;
    let points: Vec<Pos2> = samples
        .iter()
        .enumerate()
        .map(|(i, v)| Pos2::new(rect.left() + step * i as f32, rect.bottom() - (v / max) * (rect.height() - 6.0)))
        .collect();
    painter.line(points, Stroke::new(2.5, t::blue()));
}

/// Small pulsing dot that shows the drive list is being watched live.
fn live_dot(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
    let pulse = ((ui.input(|i| i.time) * 2.5).sin() as f32 + 1.0) / 2.0;
    let painter = ui.painter_at(rect);
    painter.circle_filled(rect.center(), 6.0, t::green().gamma_multiply(0.35 + 0.65 * pulse));
    ui.ctx().request_repaint_after(Duration::from_millis(120));
}

fn chip(ui: &mut egui::Ui, label: &str, fill: Color32, fg: Color32) {
    egui::Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius::same(t::PILL_RADIUS))
        .inner_margin(egui::Margin::symmetric(12, 6))
        .show(ui, |ui| {
            ui.label(RichText::new(label).size(13.0).family(t::medium()).color(fg));
        });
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
        ui.label(RichText::new(message).size(14.0).color(t::text()));
    });
}

fn summary_row(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(14.0).color(t::text_muted()));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(value).size(14.0).family(t::medium()).color(t::text()));
        });
    });
    ui.add_space(4.0);
}

/// Four-colour mark: a 2×2 grid of rounded squares.
fn logo(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
    let painter = ui.painter_at(rect);
    let half = rect.width() / 2.0 - 2.0;
    let colors = [t::blue(), t::red(), t::yellow(), t::green()];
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
    let bg = if selected { t::surface() } else { t::blue_container() };
    painter.rect_filled(rect, CornerRadius::same(12), bg);
    let body = Rect::from_center_size(rect.center() + Vec2::new(0.0, -2.0), Vec2::new(18.0, 24.0));
    painter.rect_filled(body, CornerRadius::same(4), t::blue());
    let cap = Rect::from_center_size(rect.center() + Vec2::new(0.0, 12.0), Vec2::new(10.0, 6.0));
    painter.rect_filled(cap, CornerRadius::same(2), t::text_muted());
}

fn disc_icon(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.circle_filled(rect.center(), 20.0, t::surface());
    painter.circle_filled(rect.center(), 8.0, t::blue());
    painter.circle_filled(rect.center(), 3.0, t::surface());
}

fn check_icon(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(72.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.circle_filled(rect.center(), 36.0, t::green_container());
    painter.circle_filled(rect.center(), 24.0, t::green());
    painter.text(rect.center(), Align2::CENTER_CENTER, "✓", FontId::proportional(26.0), t::on_accent());
}
