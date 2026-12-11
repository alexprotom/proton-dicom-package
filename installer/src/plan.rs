//! Product constants, install options, exit codes and the defaults the UI
//! starts from.

use std::path::{Path, PathBuf};

use crate::win::registry::Hive;

pub use crate::product::*;

/// Shown in Apps & features. Empty means "do not write the value".
pub const HOMEPAGE: &str = "https://github.com/alexprotom/rust-dicom-station-pct-package";
/// The setup program itself, left in the program folder without its
/// payload: Apps & features runs it to uninstall (`--uninstall`) and the
/// *Update* shortcut runs it to fetch the newest release (`--update`).
pub const SETUP_EXE: &str = "rds-pct-setup.exe";
/// Where a [`SETUP_EXE`] that was still running when an update replaced it
/// is moved aside (Windows lets a running program be renamed, not
/// overwritten). Deleted by the next installation, update or uninstall.
pub const SETUP_EXE_OLD: &str = "rds-pct-setup.exe.old";
pub const MANIFEST_FILE: &str = "install-manifest.txt";
/// The window that runs the tools (crate `rds-pct-gui`). The shortcut named
/// after the product starts it - when the payload has it: a pack made
/// before the window existed does not.
pub const GUI_EXE: &str = "rds-pct-gui.exe";

/// What the package was installed as up to 0.6.0, before it became a module
/// of Rust DICOM Station: "Proton DICOM Package". A setup finds such an
/// installation like one of its own and removes it, so that the machine
/// keeps one copy and one set of tools on `PATH` (`existing::find_all`).
pub mod legacy {
    pub const PRODUCT_ID: &str = "ProtonDicomPackage";
    /// Its name, which was also its folder's and its shortcuts'.
    pub const NAME: &str = "Proton DICOM Package";
    pub const SETUP_EXE: &str = "pdp-setup.exe";
    pub const SETUP_EXE_OLD: &str = "pdp-setup.exe.old";
}

/// Whose an installation on the machine is: this product's, or one made
/// under the names of [`legacy`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Product {
    Current,
    Legacy,
}

impl Product {
    pub const ALL: [Product; 2] = [Product::Current, Product::Legacy];

    pub fn id(self) -> &'static str {
        match self {
            Product::Current => PRODUCT_ID,
            Product::Legacy => legacy::PRODUCT_ID,
        }
    }

    /// The name its folder and shortcuts carry.
    fn plain_name(self) -> &'static str {
        match self {
            Product::Current => PLAIN_NAME,
            Product::Legacy => legacy::NAME,
        }
    }

    /// The setup program it leaves in its folder, and where that is moved
    /// aside while it runs.
    pub fn setup_exes(self) -> [&'static str; 2] {
        match self {
            Product::Current => [SETUP_EXE, SETUP_EXE_OLD],
            Product::Legacy => [legacy::SETUP_EXE, legacy::SETUP_EXE_OLD],
        }
    }

    /// File name of the shortcut to the window, [`GUI_EXE`] (Start menu,
    /// desktop): the product's own name, since the window is what a user
    /// who does not live in command prompts opens.
    pub fn window_shortcut(self) -> String {
        format!("{}.lnk", self.plain_name())
    }

    /// File name of the shortcut to the pCT package prompt (Start menu,
    /// desktop).
    pub fn prompt_shortcut(self) -> String {
        format!("{} prompt.lnk", self.plain_name())
    }

    /// File name of the Start-menu shortcut that runs `rds-pct-setup
    /// --update`.
    pub fn update_shortcut(self) -> String {
        format!("Update {}.lnk", self.plain_name())
    }

    /// Its Add/Remove Programs key, below `HKCU` or `HKLM`.
    pub fn uninstall_key_path(self) -> String {
        format!(
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{}",
            self.id()
        )
    }

    /// The two registry keys of its folder context-menu entry, below
    /// `Software\Classes`: on a folder, and on the empty space inside one.
    pub fn folder_menu_keys(self) -> [String; 2] {
        [
            format!(r"Software\Classes\Directory\shell\{}", self.id()),
            format!(r"Software\Classes\Directory\Background\shell\{}", self.id()),
        ]
    }
}

/// Exit codes. Anything but 0 is a failure; the specific ones are listed in
/// the winget manifest (`ExpectedReturnCodes`), so winget can tell the user
/// what happened instead of printing a number.
pub const EXIT_OK: u8 = 0;
/// Any failure without a more specific code.
pub const EXIT_FAILED: u8 = 1;
/// A tool is running from the folder being installed into or removed.
pub const EXIT_IN_USE: u8 = 2;
/// The user cancelled.
pub const EXIT_CANCELLED: u8 = 3;
/// `--silent` would replace a newer installed version (see
/// `--allow-downgrade`).
pub const EXIT_DOWNGRADE: u8 = 4;
/// The newest release could not be looked up or downloaded.
pub const EXIT_NO_NETWORK: u8 = 5;

/// An error that carries its own exit code.
#[derive(Debug)]
pub struct Failure {
    pub code: u8,
    pub message: String,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Failure {}

/// An `anyhow` error that `main` turns into exit code `code`.
pub fn failure(code: u8, message: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(Failure {
        code,
        message: message.into(),
    })
}

/// The exit code an error stands for: the first [`Failure`] in its chain,
/// else [`EXIT_FAILED`].
pub fn exit_code_of(e: &anyhow::Error) -> u8 {
    e.chain()
        .find_map(|c| c.downcast_ref::<Failure>())
        .map(|f| f.code)
        .unwrap_or(EXIT_FAILED)
}

/// Who the installation is for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scope {
    /// `%LOCALAPPDATA%\Programs\…` - no administrator rights needed.
    CurrentUser,
    /// `C:\Program Files\…` - needs elevation.
    AllUsers,
}

impl Scope {
    pub fn hive(self) -> Hive {
        match self {
            Scope::CurrentUser => Hive::CurrentUser,
            Scope::AllUsers => Hive::LocalMachine,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Scope::CurrentUser => "Just me (no administrator rights needed)",
            Scope::AllUsers => "All users (requires administrator rights)",
        }
    }

    /// Start Menu ▸ Programs for this scope: the user's own, or the one
    /// every account sees. An installation for all users that put its
    /// shortcuts into the profile of whoever ran the setup would leave
    /// everybody else without them.
    pub fn start_menu_programs(self) -> anyhow::Result<PathBuf> {
        match self {
            Scope::CurrentUser => crate::win::start_menu_programs(),
            Scope::AllUsers => crate::win::common_start_menu_programs(),
        }
    }

    /// The desktop for this scope: the user's own, or the public one.
    pub fn desktop_dir(self) -> anyhow::Result<PathBuf> {
        match self {
            Scope::CurrentUser => crate::win::desktop_dir(),
            Scope::AllUsers => crate::win::public_desktop_dir(),
        }
    }
}

/// True when `link` carries the name of a shortcut this setup creates, or
/// one the [`legacy`] setup created. The manifest lists shortcuts by
/// absolute path and is a text file anyone can edit, so only files with
/// these names are ever deleted on its word.
pub fn is_our_shortcut(link: &Path) -> bool {
    link.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
        Product::ALL.iter().any(|p| {
            n.eq_ignore_ascii_case(&p.window_shortcut())
                || n.eq_ignore_ascii_case(&p.prompt_shortcut())
                || n.eq_ignore_ascii_case(&p.update_shortcut())
        })
    })
}

/// True when `link` is a shortcut to the prompt (of this product or the
/// [`legacy`] one), rather than to the window or *Update*.
pub fn is_prompt_shortcut(link: &Path) -> bool {
    link.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
        Product::ALL
            .iter()
            .any(|p| n.eq_ignore_ascii_case(&p.prompt_shortcut()))
    })
}

/// `dir` joined with a manifest entry (relative, `/`- or `\`-separated),
/// refusing anything that would climb out of it or name the folder itself -
/// the manifest is a text file anyone can edit.
pub fn safe_relative(dir: &Path, rel: &str) -> Option<PathBuf> {
    let mut out = dir.to_path_buf();
    for part in rel.split(['/', '\\']) {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." || part.contains(':') {
            return None;
        }
        out.push(part);
    }
    (out != dir).then_some(out)
}

/// Quote one argument for a Windows command line, the way the C runtime (and
/// Rust's `std::env::args`) reads it back: backslashes are literal except in
/// front of a quote, so the ones at the end of the value are doubled - or
/// `"D:\Apps\"` would end in an escaped quote and swallow every argument
/// after it.
pub fn quote_arg(arg: &str) -> String {
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0;
    for c in arg.chars() {
        if c == '\\' {
            backslashes += 1;
        } else {
            if c == '"' {
                // The run of backslashes before a quote is doubled, and one
                // more escapes the quote itself.
                out.extend(std::iter::repeat_n('\\', backslashes + 1));
            }
            backslashes = 0;
        }
        out.push(c);
    }
    out.extend(std::iter::repeat_n('\\', backslashes));
    out.push('"');
    out
}

/// Everything the user can decide before the copy starts.
#[derive(Clone, Debug)]
pub struct Options {
    pub scope: Scope,
    pub dir: PathBuf,
    /// Start menu: the window (when the payload has [`GUI_EXE`]), the pCT
    /// package prompt and *Update*.
    pub start_menu_shortcut: bool,
    /// Desktop: the window (likewise).
    pub desktop_shortcut: bool,
    /// Desktop: the pCT package prompt.
    pub desktop_prompt: bool,
    /// Put the program folder on `PATH`, so every tool runs from any prompt.
    pub add_to_path: bool,
    /// "Open pCT package prompt here" on folders.
    pub folder_menu: bool,
    /// Open the prompt when the wizard closes.
    pub launch_after: bool,
    /// Remove every other registered installation - another folder, or the
    /// other scope - so that one copy remains. The installation in [`dir`]
    /// itself is always updated in place.
    ///
    /// [`dir`]: Options::dir
    pub remove_others: bool,
}

impl Default for Options {
    fn default() -> Self {
        let scope = Scope::CurrentUser;
        Options {
            dir: default_install_dir(scope),
            scope,
            start_menu_shortcut: true,
            // On: the window is how most people start the tools, as Rust
            // DICOM Station is started from its own desktop shortcut.
            desktop_shortcut: true,
            // Off: the prompt is in the Start menu and on every folder's
            // context menu already.
            desktop_prompt: false,
            // On: command-line tools are of little use until a prompt finds them.
            add_to_path: true,
            folder_menu: true,
            launch_after: true,
            // On: a second copy is almost always a leftover, and one copy
            // per machine is what the Update shortcut and winget assume.
            remove_others: true,
        }
    }
}

impl Options {
    /// The setup program kept in the program folder, see [`SETUP_EXE`].
    pub fn setup_path(&self) -> PathBuf {
        self.dir.join(SETUP_EXE)
    }

    /// The prompt script, see [`SHELL_CMD`].
    pub fn shell_path(&self) -> PathBuf {
        self.dir.join(SHELL_CMD)
    }

    pub fn manifest_path(&self) -> PathBuf {
        self.dir.join(MANIFEST_FILE)
    }

    pub fn set_dir(&mut self, dir: PathBuf) {
        self.dir = dir;
    }

    /// Switching scope moves the default folder along with it, unless the
    /// user has already typed a path of their own.
    pub fn set_scope(&mut self, scope: Scope) {
        let dir_was_default = self.dir == default_install_dir(self.scope);
        self.scope = scope;
        if dir_was_default {
            self.dir = default_install_dir(scope);
        }
    }
}

/// `%LOCALAPPDATA%\Programs\<PLAIN_NAME>` or `%ProgramFiles%\<PLAIN_NAME>`,
/// with a plain-C: fallback should the shell folder lookup fail.
pub fn default_install_dir(scope: Scope) -> PathBuf {
    match scope {
        Scope::CurrentUser => crate::win::local_app_data()
            .unwrap_or_else(|_| PathBuf::from(r"C:\Users\Public"))
            .join("Programs")
            .join(PLAIN_NAME),
        Scope::AllUsers => crate::win::program_files()
            .unwrap_or_else(|_| PathBuf::from(r"C:\Program Files"))
            .join(PLAIN_NAME),
    }
}

/// `cmd.exe`, by its full path: registry commands and shortcuts are not run
/// through a shell that would search `PATH` for it.
pub fn cmd_exe() -> PathBuf {
    std::env::var_os("ComSpec")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| {
            std::env::var_os("SystemRoot")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
                .join("System32")
                .join("cmd.exe")
        })
}

/// Arguments that make `cmd.exe` run the prompt script, optionally in
/// `folder` (`%V` for a context-menu verb).
///
/// `cmd /k` strips the first and the last quote of what follows when there
/// are more than two, so the whole command is wrapped once more:
/// `/k ""C:\…\rds-pct-shell.cmd" "D:\data""` runs `"C:\…\rds-pct-shell.cmd" "D:\data"`.
pub fn shell_args(script: &Path, folder: Option<&str>) -> String {
    match folder {
        Some(f) => format!("/k \"\"{}\" \"{f}\"\"", script.display()),
        None => format!("/k \"\"{}\"\"", script.display()),
    }
}

/// Human-readable byte size, e.g. `1.3 GB`.
pub fn human_size(bytes: u64) -> String {
    const KB: f64 = 1_000.0;
    let b = bytes as f64;
    if b >= KB * KB * KB {
        format!("{:.1} GB", b / (KB * KB * KB))
    } else if b >= KB * KB {
        format!("{:.0} MB", b / (KB * KB))
    } else if b >= KB {
        format!("{:.0} kB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prompt_command_survives_cmd_quote_stripping() {
        let script =
            Path::new(r"C:\Program Files\Rust DICOM Station - pCT package\rds-pct-shell.cmd");
        assert_eq!(
            shell_args(script, None),
            r#"/k ""C:\Program Files\Rust DICOM Station - pCT package\rds-pct-shell.cmd"""#
        );
        assert_eq!(
            shell_args(script, Some("%V")),
            r#"/k ""C:\Program Files\Rust DICOM Station - pCT package\rds-pct-shell.cmd" "%V"""#
        );
    }

    #[test]
    fn a_trailing_backslash_does_not_escape_the_closing_quote() {
        assert_eq!(quote_arg(r"D:\Apps\pCT"), r#""D:\Apps\pCT""#);
        assert_eq!(quote_arg(r"D:\Apps\"), r#""D:\Apps\\""#);
        assert_eq!(quote_arg(r"D:\"), r#""D:\\""#);
        assert_eq!(quote_arg(r#"a\"b"#), r#""a\\\"b""#);
        assert_eq!(quote_arg(""), r#""""#);
    }

    #[test]
    fn a_manifest_entry_cannot_reach_outside_the_folder() {
        let dir = Path::new("/inst");
        assert_eq!(
            safe_relative(dir, "docs/a.md"),
            Some(PathBuf::from("/inst/docs/a.md"))
        );
        assert_eq!(safe_relative(dir, "../other/file"), None);
        assert_eq!(safe_relative(dir, r"docs\..\..\x"), None);
        assert_eq!(safe_relative(dir, "C:/Windows/x.dll"), None);
        assert_eq!(
            safe_relative(dir, "./"),
            None,
            "and never names the folder itself"
        );
    }

    #[test]
    fn only_shortcuts_with_our_names_are_ours() {
        assert!(is_our_shortcut(Path::new(
            r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\Rust DICOM Station - pCT package prompt.lnk"
        )));
        assert!(is_our_shortcut(Path::new(
            r"C:\Users\a\Desktop\update rust dicom station - pct package.LNK"
        )));
        assert!(!is_our_shortcut(Path::new(
            r"C:\Users\a\Documents\thesis.docx"
        )));
        assert!(!is_our_shortcut(Path::new(r"C:\Users\a\Desktop\Other.lnk")));
    }

    /// The uninstaller and an update delete a recorded shortcut only when
    /// it has one of the setup's names: the window's must be one of them, or
    /// it would be left behind - and nothing that merely resembles it is.
    #[test]
    fn the_shortcut_to_the_window_is_ours() {
        assert!(is_our_shortcut(Path::new(
            r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\Rust DICOM Station - pCT package.lnk"
        )));
        assert!(is_our_shortcut(Path::new(
            r"C:\Users\Public\Desktop\RUST DICOM STATION - PCT PACKAGE.LNK"
        )));
        assert!(!is_our_shortcut(Path::new(
            r"C:\Users\a\Desktop\Rust DICOM Station - pCT package (2).lnk"
        )));
        assert!(!is_our_shortcut(Path::new(
            r"C:\Users\a\Desktop\Rust DICOM Station - pCT package.exe"
        )));
    }

    /// An installation of Proton DICOM Package is removed by this setup, its
    /// shortcuts included; Rust DICOM Station's own, whose names start the
    /// same way, are never touched.
    #[test]
    fn the_shortcuts_of_proton_dicom_package_are_ours_and_those_of_rust_dicom_station_are_not() {
        for name in [
            "Proton DICOM Package.lnk",
            "Proton DICOM Package prompt.lnk",
            "Update Proton DICOM Package.lnk",
        ] {
            let link =
                Path::new(r"C:\Users\a\AppData\Roaming\Microsoft\Windows\Start Menu\Programs")
                    .join(name);
            assert!(is_our_shortcut(&link), "{name}");
        }
        for name in ["Rust DICOM Station.lnk", "Update Rust DICOM Station.lnk"] {
            let link = Path::new(r"C:\Users\a\Desktop").join(name);
            assert!(!is_our_shortcut(&link), "{name}");
        }
    }

    #[test]
    fn the_prompt_is_told_from_the_window_by_its_name() {
        let desk = Path::new(r"C:\Users\a\Desktop");
        for p in Product::ALL {
            assert!(is_prompt_shortcut(&desk.join(p.prompt_shortcut())));
            assert!(!is_prompt_shortcut(&desk.join(p.window_shortcut())));
            assert!(!is_prompt_shortcut(&desk.join(p.update_shortcut())));
        }
    }

    /// A colon in a file name is an alternate data stream on NTFS: the
    /// display name must never become a folder or shortcut name.
    #[test]
    fn no_folder_or_shortcut_name_has_a_colon() {
        assert!(
            APP_NAME.contains(':'),
            "the display name is the one with it"
        );
        let p = Product::Current;
        for name in [
            PLAIN_NAME.to_string(),
            p.window_shortcut(),
            p.prompt_shortcut(),
            p.update_shortcut(),
        ] {
            assert!(
                !name.contains([':', '\\', '/', '*', '?', '"', '<', '>', '|']),
                "{name}"
            );
        }
        for scope in [Scope::CurrentUser, Scope::AllUsers] {
            let dir = default_install_dir(scope);
            assert_eq!(dir.file_name().unwrap(), PLAIN_NAME, "{}", dir.display());
        }
    }

    #[test]
    fn the_registry_keys_are_named_after_the_product() {
        assert!(Product::Current
            .uninstall_key_path()
            .ends_with(r"\Uninstall\RDS.pCT-package"));
        assert!(Product::Legacy
            .uninstall_key_path()
            .ends_with(r"\Uninstall\ProtonDicomPackage"));
        assert_eq!(
            Product::Current.folder_menu_keys()[0],
            r"Software\Classes\Directory\shell\RDS.pCT-package"
        );
    }

    #[test]
    fn a_command_line_package_goes_on_path_by_default() {
        let o = Options::default();
        assert!(o.add_to_path);
        assert!(o.start_menu_shortcut && o.folder_menu);
    }

    #[test]
    fn the_window_is_on_the_desktop_by_default_and_the_prompt_is_not() {
        let o = Options::default();
        assert!(o.desktop_shortcut);
        assert!(!o.desktop_prompt);
    }
}
