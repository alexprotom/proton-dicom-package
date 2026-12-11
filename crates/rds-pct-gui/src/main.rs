//! rds-pct-gui - one window for the tools of Rust DICOM Station: pCT package.
//!
//! A tab per tool holds its input files, its command-line options and every
//! key of its configuration; Run writes the settings to a configuration
//! file, starts the tool with it and shows what the tool prints. The window
//! checks no value of its own: the tool does, as it checks any file.

// No console window behind the window. In a debug build the console stays,
// for whatever the program prints while it is worked on.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod run;
mod settings;
mod state;
mod tools;

use std::process::ExitCode;

const HELP: &str = "\
rds-pct-gui - a window for the tools of Rust DICOM Station: pCT package

Usage: rds-pct-gui [--version | --help]

Opens a window with a tab for each tool (prad-rti-gen, radiograph-mlp,
pct-recon): its input files, its options and every key of its
configuration, and a Run button that starts it and shows what it prints.
The tools are looked for next to rds-pct-gui, then on the PATH.";

fn main() -> ExitCode {
    // Answered without a window: the release and the snap check every
    // program of the package with --version, on machines without a screen.
    if let Some(arg) = std::env::args().nth(1) {
        return match arg.as_str() {
            "--version" | "-V" => {
                println!("rds-pct-gui {}", env!("CARGO_PKG_VERSION"));
                ExitCode::SUCCESS
            }
            "--help" | "-h" => {
                println!("{HELP}");
                ExitCode::SUCCESS
            }
            _ => {
                eprintln!("rds-pct-gui: unknown argument {arg}\n\n{HELP}");
                ExitCode::from(2)
            }
        };
    }

    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_title("Rust DICOM Station: pCT package")
        .with_app_id("rust-dicom-station-pct-package")
        .with_inner_size([980.0, 860.0])
        .with_min_inner_size([620.0, 420.0]);
    match eframe::icon_data::from_png_bytes(include_bytes!(
        "../../../assets/rust-dicom-station-pct-package.png"
    )) {
        Ok(icon) => viewport = viewport.with_icon(icon),
        Err(e) => eprintln!("rds-pct-gui: the window icon could not be read: {e}"),
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    match eframe::run_native(
        "Rust DICOM Station: pCT package",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(&cc.egui_ctx)))),
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            // Started from a shortcut there is no console to read this in.
            let text = format!("The window could not be opened: {e}");
            eprintln!("rds-pct-gui: {text}");
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title("Rust DICOM Station: pCT package")
                .set_description(text)
                .show();
            ExitCode::FAILURE
        }
    }
}
