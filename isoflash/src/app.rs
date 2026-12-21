#![allow(deprecated)]
//! The interface: a Windows 11-style window with three linked steps (image, drive, flash).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, Context, CornerRadius, FontId, Id, Key, LayerId, Layout, Order, Pos2, Rect, RichText,
    Sense, Shape, Stroke, StrokeKind, Vec2, ViewportCommand,
};

use crate::devices::{self, human_size, Drive};
use crate::recent;
use crate::settings::{self, Settings};
use crate::theme::{self as t, Kind};
use crate::writer::{self, Event};

const TITLE_HEIGHT: f32 = 40.0;
const DRIVE_SCAN_EVERY: Duration = Duration::from_secs(2);
const SPEED_SAMPLES: usize = 90;
const TOAST_LIFE: f32 = 4.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Checking,
    Writing,
    Verifying,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobKind {
    Write,
    Verify,
}

/// A running write or verify (or a fake one in demo mode).
struct Job {
    kind: JobKind,
    rx: Option<Receiver<Event>>,
    cancel: Arc<AtomicBool>,
    phase: Phase,
    done: u64,
    total: u64,
    started: Instant,
    speeds: Vec<f32>,
    last_sample_at: Instant,
    last_sample_done: u64,
    checksum: bool,
}

impl Job {
    fn new(kind: JobKind, rx: Option<Receiver<Event>>, total: u64, started: Instant, checksum: bool) -> Self {
        Job {
            kind,
            rx,
            cancel: Arc::new(AtomicBool::new(false)),
            phase: if kind == JobKind::Verify { Phase::Verifying } else { Phase::Writing },
            done: 0,
            total,
            started,
            speeds: Vec::new(),
            last_sample_at: started,
            last_sample_done: 0,
            checksum,
        }
    }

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

/// The outcome of the last job, shown in the third card.
struct Finished {
    kind: JobKind,
    outcome: Result<(), String>,
    took: Duration,
    checksum: bool,
    at: Instant,
}

enum Mode {
    Idle,
    Confirm,
    Working(Job),
    Done(Finished),
}

struct Toast {
    text: String,
    success: bool,
    at: Instant,
}

pub struct App {
    mode: Mode,
    demo: bool,
    is_root: bool,
    recent_file: Option<PathBuf>,
    recent: Vec<PathBuf>,
    toasts: Vec<Toast>,

    image_path: String,
    image_size: Option<u64>,
    image_error: Option<String>,
    compression: Option<writer::Compression>,
    expected_sha256: String,
    checksum_autofilled: bool,
    show_large: bool,
    show_targets: bool,
    show_settings: bool,
    settings: Settings,
    settings_file: Option<PathBuf>,
    show_help: bool,

    drives: Vec<Drive>,
    drives_error: Option<String>,
    selected: Option<String>,
    last_scan: Instant,

    confirm_text: String,
    confirm_error: Option<String>,
    copied_error: bool,
}

impl App {
    pub fn new(
        demo: bool,
        screen: Option<&str>,
        progress: Option<f32>,
        settings: Settings,
        settings_file: Option<PathBuf>,
    ) -> Self {
        let recent_file = recent::default_path();
        let recent = if demo {
            Vec::new()
        } else {
            recent_file.as_deref().map(recent::load).unwrap_or_default()
        };
        let mut app = App {
            mode: Mode::Idle,
            demo,
            is_root: read_is_root(),
            recent_file,
            recent,
            toasts: Vec::new(),
            image_path: String::new(),
            image_size: None,
            image_error: None,
            compression: None,
            expected_sha256: String::new(),
            checksum_autofilled: false,
            show_large: settings.show_large_drives,
            show_targets: false,
            show_settings: false,
            settings,
            settings_file,
            show_help: false,
            drives: Vec::new(),
            drives_error: None,
            selected: None,
            last_scan: Instant::now(),
            confirm_text: String::new(),
            confirm_error: None,
            copied_error: false,
        };

        if demo {
            app.is_root = true;
            app.recent = vec![
                PathBuf::from("/home/user/Downloads/fedora-workstation-43.iso"),
                PathBuf::from("/home/user/Downloads/debian-13.2.0-amd64-netinst.iso"),
            ];
            app.drives = devices::demo_drives();
        } else {
            app.refresh_drives();
        }

        if matches!(screen, Some("ready" | "targets" | "settings" | "help" | "confirm" | "writing" | "verify" | "done" | "failed")) {
            app.set_demo_image();
            app.selected = app
                .drives
                .iter()
                .find(|d| d.size <= devices::LARGE_DRIVE_BYTES)
                .map(|d| d.path.clone());
        }
        match screen {
            Some("targets") => app.show_targets = true,
            Some("settings") => app.show_settings = true,
            Some("help") => app.show_help = true,
            Some("confirm") => {
                app.mode = Mode::Confirm;
                app.confirm_text = app.selected_drive().map(|d| d.name.clone()).unwrap_or_default();
            }
            Some("writing") => {
                let total = app.image_size.unwrap_or(1);
                let fraction = progress.unwrap_or(0.0).clamp(0.0, 1.0);
                let mut job = Job::new(JobKind::Write, None, total, Instant::now() - Duration::from_secs(40), true);
                job.done = (total as f64 * fraction as f64) as u64;
                job.speeds = (0..SPEED_SAMPLES)
                    .map(|i| 92.0 + 14.0 * (i as f32 * 0.21).sin() + 6.0 * (i as f32 * 0.7).cos())
                    .collect();
                app.mode = Mode::Working(job);
            }
            Some("verify") => {
                let total = app.image_size.unwrap_or(1);
                let mut job = Job::new(JobKind::Verify, None, total, Instant::now() - Duration::from_secs(20), false);
                job.done = total / 2;
                job.speeds = (0..SPEED_SAMPLES).map(|i| 180.0 + 20.0 * (i as f32 * 0.3).sin()).collect();
                app.mode = Mode::Working(job);
            }
            Some("done") => {
                app.mode = Mode::Done(Finished {
                    kind: JobKind::Write,
                    outcome: Ok(()),
                    took: Duration::from_secs(74),
                    checksum: true,
                    at: Instant::now() - Duration::from_secs(5),
                });
            }
            Some("failed") => {
                app.mode = Mode::Done(Finished {
                    kind: JobKind::Write,
                    outcome: Err("Verification failed: the drive does not match the image. Try a different drive.".into()),
                    took: Duration::from_secs(41),
                    checksum: false,
                    at: Instant::now() - Duration::from_secs(5),
                });
            }
            _ => {}
        }
        app
    }

    fn set_demo_image(&mut self) {
        self.image_path = "/home/user/Downloads/fedora-workstation-43.iso".into();
        self.image_size = Some(2_150_000_000);
        self.compression = Some(writer::Compression::None);
        self.expected_sha256 = "b83c6a1d0f4e2a7c9d5b8e13f6a0c24d7e9b1a3f5c8d2e6b0a4f7c1d9e3b5a28".into();
        self.checksum_autofilled = true;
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

    fn toast(&mut self, text: impl Into<String>, success: bool) {
        self.toasts.push(Toast {
            text: text.into(),
            success,
            at: Instant::now(),
        });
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
                if !self.demo {
                    if let Some(file) = self.recent_file.clone() {
                        if let Ok(list) = recent::remember(&file, &path) {
                            self.recent = list;
                        }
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

    fn clear_image(&mut self) {
        self.image_path.clear();
        self.image_size = None;
        self.image_error = None;
        self.compression = None;
        self.expected_sha256.clear();
        self.checksum_autofilled = false;
    }

    fn selected_drive(&self) -> Option<&Drive> {
        let sel = self.selected.as_ref()?;
        self.drives.iter().find(|d| &d.path == sel)
    }

    fn image_checksum(&self) -> Option<String> {
        writer::normalize_sha256(&self.expected_sha256).ok().flatten()
    }

    fn checksum_valid(&self) -> bool {
        writer::normalize_sha256(&self.expected_sha256).is_ok()
    }

    fn ready(&self) -> bool {
        self.image_size.is_some() && self.checksum_valid() && self.selected_drive().is_some()
    }

    fn drive_fits(&self) -> bool {
        match (self.selected_drive(), self.image_size) {
            (Some(d), Some(size)) => d.size >= size,
            _ => false,
        }
    }

    fn can_write(&self) -> bool {
        let typed_ok = self
            .selected_drive()
            .map(|d| self.confirm_text.trim() == d.name)
            .unwrap_or(false);
        typed_ok && self.is_root && self.drive_fits()
    }

    fn open_confirm(&mut self) {
        if !self.ready() || !self.drive_fits() {
            return;
        }
        self.confirm_text.clear();
        self.confirm_error = None;
        self.mode = Mode::Confirm;
    }

    fn start_write(&mut self) {
        let Some(drive) = self.selected_drive().cloned() else { return };
        let image_size = self.image_size.unwrap_or(0);
        if let Err(e) = devices::check_target(&drive, image_size) {
            self.confirm_error = Some(e);
            return;
        }
        let checksum = self.image_checksum();
        let has_checksum = checksum.is_some();

        if self.demo {
            self.mode = Mode::Working(Job::new(JobKind::Write, None, image_size, Instant::now(), has_checksum));
            return;
        }

        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let image = PathBuf::from(&self.image_path);
        let device = PathBuf::from(&drive.path);
        let mountpoints = drive.mountpoints.clone();
        let cancel_for_thread = Arc::clone(&cancel);
        std::thread::spawn(move || {
            writer::run_job(&image, &device, &mountpoints, checksum, &cancel_for_thread, tx);
        });
        let mut job = Job::new(JobKind::Write, Some(rx), image_size, Instant::now(), has_checksum);
        job.cancel = cancel;
        self.mode = Mode::Working(job);
    }

    fn start_verify(&mut self) {
        let Some(drive) = self.selected_drive().cloned() else { return };
        let Some(size) = self.image_size else { return };
        if self.demo {
            self.mode = Mode::Working(Job::new(JobKind::Verify, None, size, Instant::now(), false));
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let image = PathBuf::from(&self.image_path);
        let device = PathBuf::from(&drive.path);
        let cancel_for_thread = Arc::clone(&cancel);
        std::thread::spawn(move || {
            let event = match writer::verify_image(&image, &device, &cancel_for_thread, &tx) {
                Ok(writer::WriteOutcome::Written) => Event::Finished,
                Ok(writer::WriteOutcome::Cancelled) => Event::Cancelled,
                Err(message) => Event::Failed(message),
            };
            let _ = tx.send(event);
        });
        let mut job = Job::new(JobKind::Verify, Some(rx), size, Instant::now(), false);
        job.cancel = cancel;
        self.mode = Mode::Working(job);
    }

    fn cancel_job(&mut self) {
        if let Mode::Working(job) = &self.mode {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }

    fn poll_job(&mut self) {
        let finished = {
            let Mode::Working(job) = &mut self.mode else { return };
            let Some(rx) = job.rx.as_ref() else {
                return;
            };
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
                            "Cancelled. The drive is only partly written and should be written again before use.".into(),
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
            finished.map(|outcome| (outcome, job.kind, job.started.elapsed(), job.checksum))
        };

        if let Some((outcome, kind, took, checksum)) = finished {
            let message = match (&outcome, kind) {
                (Ok(()), JobKind::Write) => "Your drive is ready".to_string(),
                (Ok(()), JobKind::Verify) => "The drive matches the image".to_string(),
                (Err(_), _) => "The drive could not be written".to_string(),
            };
            self.toast(message, outcome.is_ok());
            self.mode = Mode::Done(Finished {
                kind,
                outcome,
                took,
                checksum,
                at: Instant::now(),
            });
            self.copied_error = false;
        }
    }

    fn reset(&mut self) {
        self.clear_image();
        self.selected = None;
        self.confirm_text.clear();
        self.confirm_error = None;
        self.mode = Mode::Idle;
        if !self.demo {
            self.refresh_drives();
        }
    }

    fn handle_keys(&mut self, ctx: &Context) {
        let (enter, escape, browse) = ctx.input(|i| {
            (
                i.key_pressed(Key::Enter),
                i.key_pressed(Key::Escape),
                i.modifiers.command && i.key_pressed(Key::O),
            )
        });
        if escape && matches!(self.mode, Mode::Confirm) {
            self.mode = Mode::Idle;
        }
        if enter && matches!(self.mode, Mode::Idle) && self.ready() {
            self.open_confirm();
        }
        if browse && matches!(self.mode, Mode::Idle) {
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

    fn handle_drop(&mut self, ctx: &Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if let Some(path) = dropped.into_iter().next() {
            if matches!(self.mode, Mode::Done(_)) {
                self.mode = Mode::Idle;
            }
            if matches!(self.mode, Mode::Idle) {
                self.set_image(path);
            }
        }
    }

    /// Custom Windows 11-style title bar: drag to move, double-click to maximise, caption buttons.
    /// Returns true when the theme button was pressed.
    fn titlebar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let bar = ui.max_rect();
        let drag = ui.interact(bar, ui.make_persistent_id("titlebar-drag"), Sense::click_and_drag());
        if drag.drag_started() {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        if drag.double_clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
        }

        // Centred wordmark, like the Etcher logo.
        let painter = ui.painter_at(bar);
        let galley = painter.layout_no_wrap("isoflash".to_owned(), FontId::new(16.0, t::medium()), t::text());
        let mark_w = 18.0;
        let x0 = bar.center().x - (mark_w + 8.0 + galley.size().x) / 2.0;
        let colors = [
            t::accent(),
            Color32::from_rgb(0xE5, 0x4B, 0x4B),
            Color32::from_rgb(0xF2, 0xB8, 0x1C),
            Color32::from_rgb(0x34, 0xA8, 0x53),
        ];
        for (i, color) in colors.iter().enumerate() {
            let at = Pos2::new(x0 + (i % 2) as f32 * 9.0, bar.center().y - 9.0 + (i / 2) as f32 * 9.0);
            painter.rect_filled(Rect::from_min_size(at, Vec2::splat(8.0)), CornerRadius::same(2), *color);
        }
        let text_y = bar.center().y - galley.size().y / 2.0;
        painter.galley(Pos2::new(x0 + mark_w + 8.0, text_y), galley, t::text());

        ui.horizontal_centered(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(8.0);
                if caption_button(ui, CaptionKind::Close).clicked() {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                let max_kind = if maximized { CaptionKind::Restore } else { CaptionKind::Maximize };
                if caption_button(ui, max_kind).clicked() {
                    ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
                }
                if caption_button(ui, CaptionKind::Minimize).clicked() {
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                }
                ui.add_space(14.0);
                if icon_button(ui, icon_gear, "Settings").clicked() {
                    self.show_settings = true;
                }
                if icon_button(ui, icon_help, "Keyboard shortcuts").clicked() {
                    self.show_help = true;
                }
            });
        });
    }

    fn footer(&self, ui: &mut egui::Ui) {
        ui.horizontal_centered(|ui| {
            ui.add_space(14.0);
            let (color, text) = if self.is_root {
                (t::success(), "Administrator: writing enabled")
            } else {
                (t::warning(), "Run with sudo to write to a drive")
            };
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
            ui.painter_at(rect).circle_filled(rect.center(), 4.0, color);
            ui.label(t::caption(text));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(14.0);
                ui.label(t::caption(concat!("v", env!("CARGO_PKG_VERSION"))));
            });
        });
    }

    fn settings_window(&mut self, ctx: &Context) {
        if !self.show_settings {
            return;
        }
        let mut open = true;
        let before = self.settings.clone();
        let is_root = self.is_root;
        let recent_count = self.recent.len();
        let mut clear_recent = false;
        egui::Window::new("Settings")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .fixed_size([580.0, 560.0])
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    settings_section(ui, "Appearance", |ui| {
                        setting_row(ui, "Theme", "Dark is the default. Light suits bright rooms.", |ui| {
                            if pill(ui, "Light", !self.settings.dark, true, 96.0).clicked() {
                                self.settings.dark = false;
                            }
                            if pill(ui, "Dark", self.settings.dark, true, 96.0).clicked() {
                                self.settings.dark = true;
                            }
                        });
                    });

                    settings_section(ui, "Drives", |ui| {
                        setting_row(
                            ui,
                            "Show drives over 128 GB",
                            "Hidden by default, so a large disk is not erased by mistake.",
                            |ui| {
                                switch(ui, &mut self.settings.show_large_drives);
                            },
                        );
                    });

                    settings_section(ui, "Recent images", |ui| {
                        setting_row(
                            ui,
                            "Recent images",
                            &format!("{recent_count} remembered. Up to five are kept."),
                            |ui| {
                                if pill(ui, "Clear", false, recent_count > 0, 96.0).clicked() {
                                    clear_recent = true;
                                }
                            },
                        );
                    });

                    settings_section(ui, "Privileges", |ui| {
                        setting_row(
                            ui,
                            "Administrator",
                            if is_root {
                                "isoflash can write to drives."
                            } else {
                                "Writing needs administrator rights."
                            },
                            |ui| {
                                if is_root {
                                    t::chip(ui, "Enabled", t::success_soft(), t::success());
                                } else {
                                    t::chip(ui, "Needs sudo", t::warning_soft(), t::warning());
                                }
                            },
                        );
                        if !is_root {
                            ui.add_space(8.0);
                            egui::Frame::new()
                                .fill(t::stage())
                                .corner_radius(CornerRadius::same(6))
                                .inner_margin(egui::Margin::symmetric(10, 8))
                                .show(ui, |ui| {
                                    ui.label(egui::RichText::new("sudo isoflash").monospace());
                                });
                        }
                    });

                    settings_section(ui, "About", |ui| {
                        ui.label(t::label_strong("isoflash"));
                        ui.label(t::caption(concat!("Version ", env!("CARGO_PKG_VERSION"), " · USB writer for Linux")));
                        ui.add_space(4.0);
                        ui.label(t::caption(
                            "Built with Rust and egui. Images are checked before they are written and read back afterwards.",
                        ));
                    });
                });
            });

        if clear_recent {
            if let Some(file) = &self.recent_file {
                let _ = std::fs::write(file, "");
            }
            self.recent.clear();
        }
        if self.settings.dark != before.dark {
            t::set_dark(self.settings.dark);
            t::apply(ctx);
        }
        if self.settings.show_large_drives != before.show_large_drives {
            self.show_large = self.settings.show_large_drives;
        }
        if self.settings != before {
            if let Some(file) = &self.settings_file {
                let _ = settings::save(file, &self.settings);
            }
        }
        if !open {
            self.show_settings = false;
        }
    }

    fn help_window(&mut self, ctx: &Context) {
        if !self.show_help {
            return;
        }
        let mut open = true;
        egui::Window::new("Keyboard shortcuts")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .fixed_size([380.0, 200.0])
            .show(ctx, |ui| {
                egui::Grid::new("shortcuts").num_columns(2).spacing([28.0, 14.0]).show(ui, |ui| {
                    for (key, action) in [
                        ("Enter", "Continue to the next step. Never starts a write."),
                        ("Esc", "Cancel the confirmation, or go back one step."),
                        ("Ctrl+O", "Browse for an image."),
                    ] {
                        ui.label(t::label_strong(key));
                        ui.label(action);
                        ui.end_row();
                    }
                });
            });
        if !open {
            self.show_help = false;
        }
    }

    fn body(&mut self, ui: &mut egui::Ui) {
        let width = ui.available_width();
        let height = ui.available_height().max(420.0);
        let (outer, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
        let col_w = width / 3.0;
        let icon_cy = outer.top() + ICON_HALF + 36.0;
        let center = |i: usize| Pos2::new(outer.left() + col_w * (i as f32 + 0.5), icon_cy);
        let column = |i: usize| {
            Rect::from_min_max(
                Pos2::new(outer.left() + col_w * i as f32 + 14.0, icon_cy + ICON_HALF + 28.0),
                Pos2::new(outer.left() + col_w * (i as f32 + 1.0) - 14.0, outer.bottom()),
            )
        };

        let image_ready = self.image_size.is_some();
        let drive_ready = self.selected_drive().is_some();
        let ready = self.ready();

        let painter = ui.painter_at(outer);
        let connect = |from: usize, on: bool| {
            let (a, b) = (center(from), center(from + 1));
            let color = if on { t::text() } else { t::stroke() };
            painter.line_segment(
                [Pos2::new(a.x + ICON_HALF + 16.0, a.y), Pos2::new(b.x - ICON_HALF - 16.0, b.y)],
                Stroke::new(2.0, color),
            );
        };
        connect(0, image_ready);
        connect(1, image_ready && drive_ready);
        icon_hex_plus(&painter, center(0), if image_ready { t::text() } else { t::text3() });
        icon_drive(&painter, center(1), if drive_ready { t::text() } else { t::text3() });
        icon_bolt(&painter, center(2), if ready { t::accent() } else { t::text3() });

        ui.scope_builder(egui::UiBuilder::new().max_rect(column(0)), |ui| {
            ui.vertical_centered(|ui| self.image_column(ui));
        });
        ui.scope_builder(egui::UiBuilder::new().max_rect(column(1)), |ui| {
            ui.vertical_centered(|ui| self.drive_column(ui));
        });
        ui.scope_builder(egui::UiBuilder::new().max_rect(column(2)), |ui| {
            ui.vertical_centered(|ui| self.action_card(ui));
        });
    }

    fn image_column(&mut self, ui: &mut egui::Ui) {
        if self.image_size.is_some() {
            let name = Path::new(&self.image_path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            ui.add(egui::Label::new(t::label_strong(&name)).truncate());
            let format = self.compression.map(|c| c.label()).unwrap_or("Disk image");
            ui.label(t::caption(&format!("{} · {}", human_size(self.image_size.unwrap_or(0)), format)));
            ui.add_space(4.0);
            if ui.link(rich_size("Remove", t::accent(), 14.0)).clicked() {
                self.clear_image();
            }
        } else {
            let hovering_file = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
            self.drop_zone(ui, hovering_file);
        }

        ui.add_space(12.0);
        ui.label(t::caption("Expected SHA-256 (optional)"));
        let field = egui::TextEdit::singleline(&mut self.expected_sha256)
            .hint_text("Paste from the download page")
            .desired_width(f32::INFINITY)
            .margin(egui::Margin::symmetric(10, 7));
        ui.add(field);
        let (note, color) = if self.checksum_autofilled {
            ("Filled in from the checksum file next to the image.", t::success())
        } else if !self.checksum_valid() {
            ("Must be 64 letters and digits (0-9, a-f).", t::danger())
        } else {
            ("Checked before anything is written.", t::text3())
        };
        ui.label(rich_size(note, color, 12.0));
    }

    fn drive_column(&mut self, ui: &mut egui::Ui) {
        match self.selected_drive().cloned() {
            Some(drive) => {
                ui.add(egui::Label::new(t::label_strong(&drive.display_name())).truncate());
                ui.label(t::caption(&format!("{} · {}", human_size(drive.size), drive.path)));
                if !self.drive_fits() {
                    ui.label(rich_size("Too small for this image", t::danger(), 12.5));
                }
            }
            None => {
                ui.label(t::label_strong("No drive selected"));
                ui.label(t::caption("Plug in a USB drive, then choose it."));
            }
        }
        ui.add_space(14.0);
        let label = if self.selected_drive().is_some() { "Change target" } else { "Select target" };
        if pill(ui, label, true, true, 230.0).clicked() {
            self.show_targets = true;
        }
    }

    fn target_window(&mut self, ctx: &Context) {
        let mut open = true;
        egui::Window::new("Select target")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .fixed_size([460.0, 440.0])
            .show(ctx, |ui| {
                ui.label(t::caption("Choose the USB drive to erase. The system disk is never listed."));
                ui.add_space(8.0);
                egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| self.drive_list(ui));
                ui.add_space(8.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if pill(ui, "Done", true, true, 120.0).clicked() {
                        self.show_targets = false;
                    }
                });
            });
        if !open {
            self.show_targets = false;
        }
    }

    fn drop_zone(&mut self, ui: &mut egui::Ui, hovering_file: bool) {
        let width = ui.available_width();
        let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 124.0), Sense::click());
        let hover = ui.ctx().animate_bool_with_time(response.id.with("zone"), response.hovered() || hovering_file, 0.15);
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, CornerRadius::same(t::CARD_RADIUS), t::lerp_color(t::card_hover(), t::accent_soft(), hover));
        dashed_rect(&painter, rect.shrink(1.0), t::lerp_color(t::text3(), t::accent(), hover));
        let center = rect.center();
        painter.text(
            center + Vec2::new(0.0, -14.0),
            Align2::CENTER_CENTER,
            if hovering_file { "Drop to choose this image" } else { "Drop an image here" },
            FontId::new(15.0, t::medium()),
            if hovering_file { t::accent() } else { t::text() },
        );
        painter.text(
            center + Vec2::new(0.0, 8.0),
            Align2::CENTER_CENTER,
            "Click to browse · .iso .img .gz .xz .zst",
            FontId::proportional(12.5),
            t::text2(),
        );
        if response.clicked() {
            self.browse();
        }
        if let Some(err) = self.image_error.clone() {
            ui.add_space(6.0);
            ui.label(rich_size(&err, t::danger(), 12.0));
        }

        if !self.recent.is_empty() && !hovering_file {
            ui.add_space(12.0);
            ui.label(t::caption("Recent"));
            let recent = self.recent.clone();
            for path in recent.iter().take(3) {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let row = ui.add(egui::Label::new(rich_size(&name, t::accent(), 13.5)).sense(Sense::click()));
                if row.clicked() {
                    if self.demo {
                        self.image_path = path.display().to_string();
                        self.image_size = Some(2_150_000_000);
                    } else {
                        self.set_image(path.clone());
                    }
                }
                row.on_hover_cursor(egui::CursorIcon::PointingHand);
            }
        }
    }

    fn drive_list(&mut self, ui: &mut egui::Ui) {

        if let Some(err) = self.drives_error.clone() {
            ui.label(rich_size(&err, t::danger(), 12.5));
        } else if self.drives.is_empty() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                if !self.demo {
                    live_dot(ui);
                }
                ui.label(t::label_strong("No USB drive found"));
                ui.label(t::caption("Plug one in. It appears here automatically."));
            });
            ui.add_space(20.0);
        }

        let visible: Vec<Drive> = self
            .drives
            .iter()
            .filter(|d| self.show_large || d.size <= devices::LARGE_DRIVE_BYTES)
            .cloned()
            .collect();
        let hidden = self.drives.len() - visible.len();
        let image_size = self.image_size.unwrap_or(0);
        for drive in &visible {
            let selected = self.selected.as_deref() == Some(drive.path.as_str());
            let fits = image_size == 0 || drive.size >= image_size;
            if drive_row(ui, drive, selected, fits).clicked() && fits {
                self.selected = Some(drive.path.clone());
                self.confirm_error = None;
                self.show_targets = false;
            }
            ui.add_space(6.0);
        }

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.show_large, "Show large drives");
            if hidden > 0 && !self.show_large {
                ui.label(t::caption(&format!("({hidden} hidden)")));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if t::button(ui, "Refresh", Kind::Subtle, !self.demo, Vec2::new(0.0, 26.0)).clicked() {
                    self.refresh_drives();
                }
            });
        });
    }

    fn action_card(&mut self, ui: &mut egui::Ui) {
        match &self.mode {
            Mode::Working(_) => self.progress_panel(ui),
            Mode::Done(_) => self.result_panel(ui),
            _ => self.flash_column(ui),
        }
    }

    fn flash_column(&mut self, ui: &mut egui::Ui) {
        let enabled = self.ready();
        let hint = if enabled {
            "You confirm before anything is erased."
        } else if self.image_size.is_none() {
            "Start by choosing an image."
        } else if self.selected_drive().is_none() {
            "Now choose a USB drive."
        } else {
            "Fix the checksum field to continue."
        };
        ui.label(t::label_strong(if enabled { "Ready to flash" } else { "Not ready yet" }));
        ui.label(t::caption(hint));
        ui.add_space(14.0);
        if pill(ui, "Flash!", true, enabled, 230.0).clicked() {
            self.open_confirm();
        }
        ui.add_space(10.0);
        let verify_enabled = self.image_size.is_some() && self.selected_drive().is_some();
        if pill(ui, "Verify drive only", false, verify_enabled, 230.0).clicked() {
            self.start_verify();
        }
    }

    fn progress_panel(&mut self, ui: &mut egui::Ui) {
        let (kind, fraction, phase, done, speed, eta, checksum) = match &self.mode {
            Mode::Working(job) => {
                let fraction = if job.total == 0 { 0.0 } else { (job.done as f32 / job.total as f32).clamp(0.0, 1.0) };
                let elapsed = job.started.elapsed().as_secs_f64().max(0.001);
                let average = job.done as f64 / elapsed;
                let speed = job.speeds.last().copied().map(|mb| mb as f64 * 1_000_000.0).unwrap_or(average);
                let remaining = job.total.saturating_sub(job.done);
                let eta = if speed > 0.0 { Some(remaining as f64 / speed) } else { None };
                (job.kind, fraction, job.phase, job.done, speed, eta, job.checksum)
            }
            _ => return,
        };

        let label = match (kind, phase) {
            (JobKind::Verify, _) => "Verifying",
            (_, Phase::Checking) => "Checking",
            (_, Phase::Writing) => "Flashing",
            (_, Phase::Verifying) => "Verifying",
        };
        let shown = ui.ctx().animate_value_with_time(Id::new("progress-fraction"), fraction, 0.25);
        let width = ui.available_width().min(260.0);
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 44.0), Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, CornerRadius::same(22), t::card_hover());
        if shown > 0.0 {
            let fill = Rect::from_min_size(rect.min, Vec2::new(rect.width() * shown, rect.height()));
            painter.rect_filled(fill, CornerRadius::same(22), FLASH_ORANGE);
        }
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            format!("{}% {label}", (shown * 100.0).round() as u32),
            FontId::new(15.0, t::medium()),
            Color32::WHITE,
        );

        ui.add_space(8.0);
        let eta_text = match eta {
            Some(secs) if fraction < 1.0 && kind == JobKind::Write => format!("ETA {}", format_duration(secs)),
            _ if kind == JobKind::Verify => "Reading back".to_string(),
            _ => "Almost done".to_string(),
        };
        let speed_text = if kind == JobKind::Write && speed > 0.0 {
            format!("{:.1} MB/s", speed / 1_000_000.0)
        } else {
            human_size(done)
        };
        ui.horizontal(|ui| {
            ui.set_width(width);
            ui.label(t::caption(&speed_text));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(t::caption(&eta_text));
            });
        });
        ui.add_space(4.0);
        ui.label(t::caption("Keep the drive plugged in"));
        ui.add_space(12.0);

        let stages = stage_labels(kind, checksum);
        let active = match phase {
            Phase::Checking => 0,
            Phase::Writing => usize::from(checksum),
            Phase::Verifying => stages.len() - 1,
        };
        ui.horizontal_wrapped(|ui| {
            for (i, s) in stages.iter().enumerate() {
                let (fill, fg) = if i < active {
                    (t::success_soft(), t::success())
                } else if i == active {
                    (t::accent_soft(), t::accent())
                } else {
                    (t::card_hover(), t::text3())
                };
                t::chip(ui, s, fill, fg);
            }
        });
        ui.add_space(12.0);
        let cancel_enabled = kind == JobKind::Write && phase != Phase::Verifying;
        if pill(ui, "Cancel", false, cancel_enabled, width).clicked() {
            self.cancel_job();
        }
    }

    fn result_panel(&mut self, ui: &mut egui::Ui) {
        let Mode::Done(finished) = &self.mode else { return };
        let ok = finished.outcome.is_ok();
        let took = format_duration(finished.took.as_secs_f64());
        let age = finished.at.elapsed().as_secs_f32();
        let kind = finished.kind;
        let checksum = finished.checksum;
        let error_text = finished.outcome.clone().err();
        let title = match (ok, kind) {
            (true, JobKind::Verify) => "Verified",
            (true, JobKind::Write) => "Done",
            (false, _) => "Not written",
        };
        let subtitle = if ok { "The drive is ready" } else { "Something went wrong" };
        step_header(ui, "3", title, subtitle);
        ui.add_space(10.0);

        ui.vertical_centered(|ui| {
            result_badge(ui, ok, age);
        });
        ui.add_space(10.0);
        if ok {
            summary_line(ui, "Time taken", &took, true);
            summary_line(ui, "Checksum", if checksum { "Matched" } else { "Not provided" }, checksum);
            summary_line(ui, "Read-back", "Passed", true);
        } else if let Some(message) = &error_text {
            ui.label(rich_size(message, t::danger(), 13.0));
        }
        ui.add_space(12.0);
        if let Some(message) = error_text {
            let label = if self.copied_error { "Copied" } else { "Copy error" };
            if t::button(ui, label, Kind::Secondary, true, Vec2::new(ui.available_width(), 36.0)).clicked() {
                ui.ctx().copy_text(message);
                self.copied_error = true;
            }
            ui.add_space(6.0);
        }
        let label = if ok { "Write another" } else { "Try again" };
        if t::button(ui, label, Kind::Primary, true, Vec2::new(ui.available_width(), 42.0)).clicked() {
            self.reset();
        }
    }

    fn confirm_dialog(&mut self, ctx: &Context) {
        let screen = ctx.content_rect();
        ctx.layer_painter(LayerId::new(Order::Middle, Id::new("dim-layer")))
            .rect_filled(screen, 0.0, Color32::from_black_alpha(if t::is_dark() { 140 } else { 90 }));

        let Some(drive) = self.selected_drive().cloned() else {
            self.mode = Mode::Idle;
            return;
        };
        let image_name = Path::new(&self.image_path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let image_size = self.image_size.unwrap_or(0);
        let has_checksum = self.image_checksum().is_some();
        let mut confirmed = false;
        let mut cancelled = false;

        egui::Window::new("Erase and write")
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .fixed_size(Vec2::new(480.0, 0.0))
            .order(Order::Tooltip)
            .frame(
                egui::Frame::new()
                    .fill(t::card())
                    .stroke(Stroke::new(1.0, t::stroke()))
                    .corner_radius(CornerRadius::same(t::CARD_RADIUS))
                    .inner_margin(egui::Margin::same(24)),
            )
            .show(ctx, |ui| {
                ui.label(rich_medium(&format!("Erase {} and write?", drive.display_name()), 20.0));
                ui.add_space(6.0);
                ui.label(t::body(&format!(
                    "Everything on {} ({}) will be permanently deleted. This cannot be undone.",
                    drive.path,
                    human_size(drive.size)
                )));
                ui.add_space(12.0);
                egui::Frame::new()
                    .fill(t::card_hover())
                    .corner_radius(CornerRadius::same(t::CONTROL_RADIUS))
                    .inner_margin(egui::Margin::symmetric(14, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        summary_line(ui, "Image", &format!("{image_name} · {}", human_size(image_size)), true);
                        summary_line(
                            ui,
                            "Checksum",
                            if has_checksum { "Checked before writing" } else { "Not provided" },
                            true,
                        );
                    });
                ui.add_space(12.0);
                ui.label(t::label_strong(&format!("Type “{}” to confirm", drive.name)));
                ui.add_space(4.0);
                let field = ui.add(
                    egui::TextEdit::singleline(&mut self.confirm_text)
                        .hint_text(drive.name.clone())
                        .desired_width(f32::INFINITY)
                        .margin(egui::Margin::symmetric(10, 7)),
                );
                if self.confirm_text.is_empty() {
                    field.request_focus();
                }
                if !self.is_root {
                    ui.add_space(8.0);
                    ui.label(rich_size("Writing needs administrator rights. Start isoflash with sudo.", t::warning(), 12.5));
                }
                if let Some(err) = self.confirm_error.clone() {
                    ui.add_space(8.0);
                    ui.label(rich_size(&err, t::danger(), 12.5));
                }
                ui.add_space(16.0);
                ui.horizontal(|ui| {
                    if t::button(ui, "Cancel", Kind::Secondary, true, Vec2::new(110.0, 36.0)).clicked() {
                        cancelled = true;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let can = self.can_write();
                        if t::button(ui, "Erase and write", Kind::Danger, can, Vec2::new(170.0, 36.0)).clicked() {
                            confirmed = true;
                        }
                    });
                });
            });

        if cancelled {
            self.mode = Mode::Idle;
        }
        if confirmed {
            self.start_write();
        }
    }

    fn toasts(&mut self, ctx: &Context) {
        self.toasts.retain(|t| t.at.elapsed().as_secs_f32() < TOAST_LIFE);
        if self.toasts.is_empty() {
            return;
        }
        let screen = ctx.content_rect();
        let mut y = screen.bottom() - 24.0;
        for (index, toast) in self.toasts.iter().enumerate().rev() {
            let age = toast.at.elapsed().as_secs_f32();
            let enter = ease_out((age / 0.3).min(1.0));
            let fade = ((TOAST_LIFE - age) / 0.6).clamp(0.0, 1.0);
            let slide = (1.0 - enter) * 60.0;
            let width = 340.0;
            let height = 56.0;
            let rect = Rect::from_min_size(Pos2::new(screen.right() - width - 24.0 + slide, y - height), Vec2::new(width, height));
            let painter = ctx.layer_painter(LayerId::new(Order::Foreground, Id::new(("toast", index))));
            painter.rect_filled(rect, CornerRadius::same(t::CARD_RADIUS), t::card().gamma_multiply(enter * fade));
            painter.rect_stroke(
                rect,
                CornerRadius::same(t::CARD_RADIUS),
                Stroke::new(1.0, t::stroke().gamma_multiply(fade)),
                StrokeKind::Inside,
            );
            let accent = if toast.success { t::success() } else { t::danger() };
            painter.rect_filled(
                Rect::from_min_size(rect.min + Vec2::new(0.0, 12.0), Vec2::new(4.0, height - 24.0)),
                CornerRadius::same(2),
                accent.gamma_multiply(fade),
            );
            painter.text(
                rect.left_center() + Vec2::new(18.0, 0.0),
                Align2::LEFT_CENTER,
                &toast.text,
                FontId::new(14.0, t::medium()),
                t::text().gamma_multiply(enter * fade),
            );
            y -= height + 10.0;
        }
        ctx.request_repaint();
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if matches!(self.mode, Mode::Idle | Mode::Confirm) {
            self.handle_keys(&ctx);
            self.handle_drop(&ctx);
        }
        if matches!(self.mode, Mode::Working(_)) {
            self.poll_job();
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if matches!(self.mode, Mode::Idle) && !self.demo {
            if self.last_scan.elapsed() >= DRIVE_SCAN_EVERY {
                self.refresh_drives();
            }
            ctx.request_repaint_after(DRIVE_SCAN_EVERY);
        }

        egui::Panel::top("titlebar")
            .exact_size(TITLE_HEIGHT)
            .frame(egui::Frame::new().fill(t::stage()))
            .show(ui, |ui| self.titlebar(ui));

        egui::Panel::bottom("footer")
            .exact_size(30.0)
            .frame(egui::Frame::new().fill(t::stage()))
            .show(ui, |ui| self.footer(ui));

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(t::stage()).inner_margin(egui::Margin::symmetric(28, 12)))
            .show(ui, |ui| {
                self.body(ui);
            });

        if matches!(self.mode, Mode::Idle) && self.show_targets {
            self.target_window(&ctx);
        }
        if matches!(self.mode, Mode::Confirm) {
            self.confirm_dialog(&ctx);
        }
        self.settings_window(&ctx);
        self.help_window(&ctx);
        self.toasts(&ctx);
    }
}

const ICON_HALF: f32 = 32.0;
/// Orange used for the writing progress pill, as in the balenaEtcher flashing screen.
const FLASH_ORANGE: Color32 = Color32::from_rgb(0xF2, 0x8C, 0x1E);

/// A titled group of setting rows on a card, with a small caps heading above it.
fn settings_section(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    ui.label(t::caption(&title.to_uppercase()));
    ui.add_space(4.0);
    egui::Frame::new()
        .fill(t::card())
        .corner_radius(CornerRadius::same(8))
        .stroke(Stroke::new(1.0, t::stroke()))
        .inner_margin(egui::Margin::symmetric(16, 12))
        .show(ui, body);
    ui.add_space(12.0);
}

/// One setting: title and explanation on the left, its control on the right.
fn setting_row(ui: &mut egui::Ui, title: &str, detail: &str, control: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(t::label_strong(title));
            ui.label(t::caption(detail));
        });
        ui.with_layout(Layout::right_to_left(Align::Center), control);
    });
}

/// On/off switch with an animated knob.
fn switch(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(44.0, 22.0), Sense::click());
    if response.clicked() {
        *on = !*on;
    }
    let mix = ui.ctx().animate_bool_with_time(response.id.with("switch"), *on, 0.15);
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same(11), t::lerp_color(t::stroke(), t::accent(), mix));
    let x = rect.left() + 11.0 + (rect.width() - 22.0) * mix;
    painter.circle_filled(Pos2::new(x, rect.center().y), 8.0, Color32::WHITE);
    response
}

/// Round header icon button with a hover highlight.
fn icon_button(ui: &mut egui::Ui, draw: fn(&egui::Painter, Pos2, Color32), tip: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::click());
    let hover = ui.ctx().animate_bool_with_time(response.id.with("icon"), response.hovered(), 0.12);
    let painter = ui.painter_at(rect);
    if hover > 0.0 {
        painter.circle_filled(rect.center(), 15.0, t::lerp_color(t::stage(), t::card_hover(), hover));
    }
    draw(&painter, rect.center(), t::text2());
    response.on_hover_text(tip)
}

fn icon_gear(painter: &egui::Painter, c: Pos2, color: Color32) {
    let r = 7.5;
    for k in 0..8 {
        let a = std::f32::consts::TAU / 8.0 * k as f32;
        let dir = Vec2::new(a.cos(), a.sin());
        let perp = Vec2::new(-dir.y, dir.x);
        let tooth = vec![
            c + dir * (r - 1.0) + perp * 2.6,
            c + dir * (r + 3.0) + perp * 2.0,
            c + dir * (r + 3.0) - perp * 2.0,
            c + dir * (r - 1.0) - perp * 2.6,
        ];
        painter.add(Shape::convex_polygon(tooth, color, Stroke::NONE));
    }
    painter.circle_filled(c, r, color);
    painter.circle_filled(c, 3.0, t::stage());
}

fn icon_help(painter: &egui::Painter, c: Pos2, color: Color32) {
    painter.circle_filled(c, 9.5, color);
    painter.text(c, Align2::CENTER_CENTER, "?", FontId::new(14.0, t::medium()), t::stage());
}

/// Rounded pill button in the Etcher style: accent when primary, flat when secondary, grey when disabled.
fn pill(ui: &mut egui::Ui, label: &str, primary: bool, enabled: bool, width: f32) -> egui::Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 44.0), sense);
    let hover = ui.ctx().animate_bool_with_time(response.id.with("pill"), response.hovered() && enabled, 0.12);
    let fill = if !enabled {
        t::card_hover()
    } else if primary {
        t::lerp_color(t::accent(), t::accent_hover(), hover)
    } else {
        t::lerp_color(t::card(), t::card_hover(), hover)
    };
    let fg = if !enabled {
        t::text3()
    } else if primary {
        t::on_accent()
    } else {
        t::text()
    };
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same(22), fill);
    if !primary {
        painter.rect_stroke(rect, CornerRadius::same(22), Stroke::new(1.0, t::stroke()), StrokeKind::Inside);
    }
    painter.text(rect.center(), Align2::CENTER_CENTER, label, FontId::new(15.0, t::medium()), fg);
    response
}

/// Hexagon with a plus sign, for the image step.
fn icon_hex_plus(painter: &egui::Painter, c: Pos2, color: Color32) {
    let points: Vec<Pos2> = (0..6)
        .map(|k| {
            let a = std::f32::consts::FRAC_PI_6 + std::f32::consts::FRAC_PI_3 * k as f32;
            c + Vec2::new(a.cos(), a.sin()) * ICON_HALF
        })
        .collect();
    painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
    let cut = t::stage();
    let arm = ICON_HALF * 0.5;
    painter.rect_filled(Rect::from_center_size(c, Vec2::new(arm * 2.0, 7.0)), CornerRadius::same(2), cut);
    painter.rect_filled(Rect::from_center_size(c, Vec2::new(7.0, arm * 2.0)), CornerRadius::same(2), cut);
}

/// Flat drive with an activity slot, for the target step.
fn icon_drive(painter: &egui::Painter, c: Pos2, color: Color32) {
    let body = Rect::from_center_size(c, Vec2::new(60.0, 40.0));
    painter.rect_filled(body, CornerRadius::same(7), color);
    let slot = Rect::from_center_size(Pos2::new(c.x, c.y + 6.0), Vec2::new(36.0, 6.0));
    painter.rect_filled(slot, CornerRadius::same(3), t::stage());
    painter.circle_filled(Pos2::new(body.left() + 10.0, body.top() + 12.0), 3.0, t::stage());
}

/// Lightning bolt drawn as two triangles, for the flash step.
fn icon_bolt(painter: &egui::Painter, c: Pos2, color: Color32) {
    let at = |x: f32, y: f32| c + Vec2::new(x, y) * ICON_HALF;
    painter.add(Shape::convex_polygon(
        vec![at(0.45, -1.0), at(-0.45, 0.12), at(0.05, 0.12)],
        color,
        Stroke::NONE,
    ));
    painter.add(Shape::convex_polygon(
        vec![at(-0.05, -0.12), at(0.45, -0.12), at(-0.4, 1.0)],
        color,
        Stroke::NONE,
    ));
}

fn step_header(ui: &mut egui::Ui, number: &str, title: &str, subtitle: &str) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
        let painter = ui.painter_at(rect);
        painter.circle_filled(rect.center(), 12.0, t::accent());
        painter.text(rect.center(), Align2::CENTER_CENTER, number, FontId::new(13.0, t::medium()), t::on_accent());
        ui.add_space(4.0);
        ui.label(rich_medium(title, 17.0));
    });
    ui.label(t::caption(subtitle));
}

fn summary_line(ui: &mut egui::Ui, label: &str, value: &str, ok: bool) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
        ui.painter_at(rect)
            .circle_filled(rect.center(), 4.0, if ok { t::success() } else { t::text3() });
        ui.label(t::caption(label));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add(egui::Label::new(rich_size(value, t::text(), 13.5)).truncate());
        });
    });
    ui.add_space(3.0);
}

/// A row in the drive list with hover highlight, accent bar when selected, and a size warning.
fn drive_row(ui: &mut egui::Ui, drive: &Drive, selected: bool, fits: bool) -> egui::Response {
    let width = ui.available_width();
    let sense = if fits { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 58.0), sense);
    let hover = ui.ctx().animate_bool_with_time(response.id.with("row"), response.hovered() && fits, 0.12);
    let painter = ui.painter_at(rect);
    let fill = if selected {
        t::accent_soft()
    } else {
        t::lerp_color(t::card_hover(), t::card(), 1.0 - hover)
    };
    painter.rect_filled(rect, CornerRadius::same(t::CONTROL_RADIUS), fill);
    if selected {
        painter.rect_filled(
            Rect::from_min_size(rect.min + Vec2::new(0.0, 12.0), Vec2::new(3.0, rect.height() - 24.0)),
            CornerRadius::same(2),
            t::accent(),
        );
    }
    let alpha = if fits { 1.0 } else { 0.45 };
    usb_glyph(&painter, Rect::from_min_size(rect.min + Vec2::new(14.0, 12.0), Vec2::new(30.0, 34.0)), alpha);
    painter.text(
        rect.min + Vec2::new(58.0, 13.0),
        Align2::LEFT_TOP,
        drive.display_name(),
        FontId::new(14.5, t::medium()),
        t::text().gamma_multiply(alpha),
    );
    painter.text(
        rect.min + Vec2::new(58.0, 32.0),
        Align2::LEFT_TOP,
        format!("{} · {}", drive.path, human_size(drive.size)),
        FontId::proportional(12.5),
        t::text2().gamma_multiply(alpha),
    );
    if !fits {
        painter.text(
            rect.right_center() + Vec2::new(-14.0, 0.0),
            Align2::RIGHT_CENTER,
            "Too small",
            FontId::new(12.5, t::medium()),
            t::danger(),
        );
    } else if selected {
        painter.text(
            rect.right_center() + Vec2::new(-14.0, 0.0),
            Align2::RIGHT_CENTER,
            "✓",
            FontId::new(17.0, t::medium()),
            t::accent(),
        );
    }
    if fits {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}

/// Circular progress ring with a glow and the percentage in the middle.
/// Thin progress bar with a moving shine, so the bar feels alive between updates.
/// Result badge that pops in with a springy ease, then shows a tick or a cross.
fn result_badge(ui: &mut egui::Ui, ok: bool, age: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(84.0), Sense::hover());
    let painter = ui.painter_at(rect);
    let pop = back_out((age / 0.45).min(1.0)).max(0.0);
    let color = if ok { t::success() } else { t::danger() };
    let soft = if ok { t::success_soft() } else { t::danger_soft() };
    painter.circle_filled(rect.center(), 40.0 * pop, soft);
    painter.circle_filled(rect.center(), 28.0 * pop, color);
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        if ok { "✓" } else { "!" },
        FontId::new((28.0 * pop).max(1.0), t::medium()),
        t::on_accent(),
    );
    if age < 0.5 {
        ui.ctx().request_repaint();
    }
}

#[derive(Clone, Copy)]
enum CaptionKind {
    Minimize,
    Maximize,
    Restore,
    Close,
}

/// Window control in the Windows 11 style: flat glyph, close turns red on hover.
fn caption_button(ui: &mut egui::Ui, kind: CaptionKind) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(46.0, TITLE_HEIGHT), Sense::click());
    let hover = ui.ctx().animate_bool_with_time(response.id.with("cap"), response.hovered(), 0.1);
    let is_close = matches!(kind, CaptionKind::Close);
    let painter = ui.painter_at(rect);
    if hover > 0.0 {
        let base = if is_close { t::danger() } else { t::text().gamma_multiply(0.08) };
        painter.rect_filled(rect, 0.0, base.gamma_multiply(hover));
    }
    let glyph = if is_close && hover > 0.5 { Color32::WHITE } else { t::text() };
    let c = rect.center();
    let s = Stroke::new(1.0, glyph);
    match kind {
        CaptionKind::Minimize => {
            painter.line_segment([c + Vec2::new(-5.0, 0.0), c + Vec2::new(5.0, 0.0)], s);
        }
        CaptionKind::Maximize => {
            painter.rect_stroke(Rect::from_center_size(c, Vec2::splat(10.0)), 0.0, s, StrokeKind::Inside);
        }
        CaptionKind::Restore => {
            painter.rect_stroke(Rect::from_center_size(c + Vec2::new(1.5, -1.5), Vec2::splat(9.0)), 0.0, s, StrokeKind::Inside);
            painter.rect_stroke(Rect::from_center_size(c + Vec2::new(-1.5, 1.5), Vec2::splat(9.0)), 0.0, s, StrokeKind::Inside);
        }
        CaptionKind::Close => {
            painter.line_segment([c + Vec2::new(-5.0, -5.0), c + Vec2::new(5.0, 5.0)], s);
            painter.line_segment([c + Vec2::new(-5.0, 5.0), c + Vec2::new(5.0, -5.0)], s);
        }
    }
    response
}

fn usb_glyph(painter: &egui::Painter, rect: Rect, alpha: f32) {
    painter.rect_filled(
        Rect::from_min_size(rect.min + Vec2::new(rect.width() * 0.2, 0.0), Vec2::new(rect.width() * 0.6, rect.height() * 0.45)),
        CornerRadius::same(2),
        t::accent().gamma_multiply(alpha),
    );
    painter.rect_filled(
        Rect::from_min_size(rect.min + Vec2::new(rect.width() * 0.3, rect.height() * 0.45), Vec2::new(rect.width() * 0.4, rect.height() * 0.55)),
        CornerRadius::same(3),
        t::accent().gamma_multiply(alpha * 0.85),
    );
}

fn live_dot(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
    let pulse = ((ui.input(|i| i.time) * 2.6).sin() as f32 + 1.0) / 2.0;
    ui.painter_at(rect)
        .circle_filled(rect.center(), 5.0 + 2.0 * pulse, t::success().gamma_multiply(0.45 + 0.55 * pulse));
    ui.ctx().request_repaint_after(Duration::from_millis(120));
}

fn dashed_rect(painter: &egui::Painter, rect: Rect, color: Color32) {
    let stroke = Stroke::new(1.2, color);
    let (dash, gap) = (7.0, 5.0);
    let edges = [
        (rect.left_top(), rect.right_top()),
        (rect.right_top(), rect.right_bottom()),
        (rect.right_bottom(), rect.left_bottom()),
        (rect.left_bottom(), rect.left_top()),
    ];
    for (a, b) in edges {
        let len = (b - a).length();
        let dir = (b - a) / len;
        let mut d = 0.0;
        while d < len {
            let end = (d + dash).min(len);
            painter.line_segment([a + dir * d, a + dir * end], stroke);
            d += dash + gap;
        }
    }
}

fn stage_labels(kind: JobKind, checksum: bool) -> Vec<&'static str> {
    match kind {
        JobKind::Verify => vec!["Read back", "Compare"],
        JobKind::Write => {
            let mut v = Vec::new();
            if checksum {
                v.push("Checksum");
            }
            v.push("Write");
            v.push("Verify");
            v
        }
    }
}

fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

fn back_out(t: f32) -> f32 {
    let c1 = 1.70158;
    let c3 = c1 + 1.0;
    1.0 + c3 * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2)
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

fn rich_medium(text: &str, size: f32) -> RichText {
    RichText::new(text).size(size).family(t::medium()).color(t::text())
}

fn rich_size(text: &str, color: Color32, size: f32) -> RichText {
    RichText::new(text).size(size).color(color)
}
