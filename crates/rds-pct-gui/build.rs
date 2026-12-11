//! Build script: give the Windows executable the package's icon.
//!
//! On Windows the icon of a program is a resource inside the `.exe`: Explorer,
//! the task bar and Alt+Tab read it from there. The window's own icon comes
//! from the PNG of the same picture (`main.rs`). Elsewhere this does nothing.
fn main() {
    println!("cargo:rerun-if-changed=../../assets/rust-dicom-station-pct-package.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        #[cfg(windows)]
        {
            let mut res = winresource::WindowsResource::new();
            res.set_icon("../../assets/rust-dicom-station-pct-package.ico");
            // The program works without its icon: not worth failing a build.
            if let Err(e) = res.compile() {
                println!("cargo:warning=could not embed the application icon: {e}");
            }
        }
    }
}
