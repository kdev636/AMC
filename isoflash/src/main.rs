//! isoflash: write a Linux ISO image to a USB drive, with a friendly graphical interface.
//!
//! Usage:
//!   isoflash                         start the app
//!   isoflash --demo                  start with sample drives (no hardware needed)
//!   isoflash --demo --screen writing --progress 0.62
//!                                    open a specific screen (used for screenshots)

mod app;
mod devices;
mod recent;
mod settings;
mod theme;
mod writer;

use eframe::egui;

fn arg_value(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("isoflash - write ISO images to USB drives\n\nOptions:\n  --demo               use sample drives\n  --light              start in light mode (dark is the default)\n  --screen <name>      ready | targets | settings | help | confirm | writing | verify | done | failed (with --demo)\n  --progress <0..1>    progress for --screen writing");
        return Ok(());
    }

    let demo = args.iter().any(|a| a == "--demo");
    let settings_file = if demo { None } else { settings::default_path() };
    let saved = settings_file.as_deref().map(settings::load).unwrap_or_default();
    let light = args.iter().any(|a| a == "--light");
    let screen = arg_value(&args, "--screen");
    let progress = arg_value(&args, "--progress").and_then(|p| p.parse::<f32>().ok());

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("isoflash")
            .with_decorations(false)
            .with_resizable(true)
            .with_inner_size([1040.0, 680.0])
            .with_min_inner_size([900.0, 600.0]),
        ..Default::default()
    };

    eframe::run_native(
        "isoflash",
        options,
        Box::new(move |cc| {
            theme::set_dark(if light { false } else { saved.dark });
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(app::App::new(demo, screen.as_deref(), progress, saved, settings_file)))
        }),
    )
}
