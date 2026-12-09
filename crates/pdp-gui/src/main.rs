//! pdp-gui - one window for the tools of the Proton DICOM Package.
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
pdp-gui - a window for the tools of the Proton DICOM Package

Usage: pdp-gui [--version | --help]

Opens a window with a tab for each tool (prad-rti-gen, radiograph-mlp,
pct-recon): its input files, its options and every key of its
configuration, and a Run button that starts it and shows what it prints.
The tools are looked for next to pdp-gui, then on the PATH.";

fn main() -> ExitCode {
    // Answered without a window: the release and the snap check every
    // program of the package with --version, on machines without a screen.
    if let Some(arg) = std::env::args().nth(1) {
        return match arg.as_str() {
            "--version" | "-V" => {
                println!("pdp-gui {}", env!("CARGO_PKG_VERSION"));
                ExitCode::SUCCESS
            }
            "--help" | "-h" => {
                println!("{HELP}");
                ExitCode::SUCCESS
            }
            _ => {
                eprintln!("pdp-gui: unknown argument {arg}\n\n{HELP}");
                ExitCode::from(2)
            }
        };
    }

    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_title("Proton DICOM Package")
        .with_app_id("proton-dicom-package")
        .with_inner_size([980.0, 860.0])
        .with_min_inner_size([620.0, 420.0]);
    match eframe::icon_data::from_png_bytes(include_bytes!(
        "../../../assets/proton-dicom-package.png"
    )) {
        Ok(icon) => viewport = viewport.with_icon(icon),
        Err(e) => eprintln!("pdp-gui: the window icon could not be read: {e}"),
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    match eframe::run_native(
        "Proton DICOM Package",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(&cc.egui_ctx)))),
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            // Started from a shortcut there is no console to read this in.
            let text = format!("The window could not be opened: {e}");
            eprintln!("pdp-gui: {text}");
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title("Proton DICOM Package")
                .set_description(text)
                .show();
            ExitCode::FAILURE
        }
    }
}
