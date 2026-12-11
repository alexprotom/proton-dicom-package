//! The install itself: copy the payload, leave the setup program behind (it
//! uninstalls and updates), create the shortcuts - the window, the prompt,
//! *Update* - and write the registry entries - Apps & features, the folder
//! context menu and `PATH`.
//!
//! The tools need nothing from outside the payload: they link the C runtime
//! statically (`.cargo/config.toml`), so there is no Visual C++ runtime to
//! fetch.
//!
//! Every filesystem and registry change is recorded in `install-manifest.txt`
//! so the uninstaller can undo exactly what was done and nothing else.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{bail, Context, Result};

use crate::payload::Payload;
use crate::plan::*;
use crate::win::registry::{self, Key};
use crate::win::shortcut::{self, Shortcut};

/// Progress and log messages from the worker thread to whatever UI is driving.
pub enum Event {
    /// Overall progress in `0..=1` plus a one-line status.
    Progress(f32, String),
    /// A line for the detail log.
    Log(String),
}

pub type Sink<'a> = &'a (dyn Fn(Event) + Sync);

/// What the uninstaller needs to know, in the same order it should undo it.
/// An update reads the previous one to find what the new version no longer
/// ships and which choices were made last time.
#[derive(Clone, Debug, Default)]
pub struct Manifest {
    pub version: String,
    pub install_dir: PathBuf,
    pub machine_wide: bool,
    pub path_added: bool,
    pub folder_menu: bool,
    /// Relative to the install directory, `/`-separated.
    pub files: Vec<String>,
    /// Absolute paths of `.lnk` files.
    pub shortcuts: Vec<PathBuf>,
}

impl Manifest {
    pub fn render(&self) -> String {
        let mut out = String::from(
            "# rust-dicom-station-pct-package install manifest - used by rds-pct-setup.exe to update and uninstall.\n\
             # Editing this file changes what the uninstaller removes.\n",
        );
        out.push_str(&format!("version = {}\n", self.version));
        out.push_str(&format!("install_dir = {}\n", self.install_dir.display()));
        out.push_str(&format!("machine_wide = {}\n", self.machine_wide));
        out.push_str(&format!("path_added = {}\n", self.path_added));
        out.push_str(&format!("folder_menu = {}\n", self.folder_menu));
        for s in &self.shortcuts {
            out.push_str(&format!("shortcut = {}\n", s.display()));
        }
        for f in &self.files {
            out.push_str(&format!("file = {f}\n"));
        }
        out
    }

    pub fn parse(text: &str) -> Manifest {
        let mut m = Manifest::default();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let (key, value) = (key.trim(), value.trim());
            match key {
                "version" => m.version = value.to_string(),
                "install_dir" => m.install_dir = PathBuf::from(value),
                "machine_wide" => m.machine_wide = value == "true",
                "path_added" => m.path_added = value == "true",
                "folder_menu" => m.folder_menu = value == "true",
                "shortcut" => m.shortcuts.push(PathBuf::from(value)),
                "file" => m.files.push(value.to_string()),
                _ => {}
            }
        }
        m
    }
}

/// What an update still has to remember of the installation it replaces.
///
/// The new manifest starts empty and fills up step by step; until a step has
/// run, the shortcuts, the `PATH` entry and the folder menu of the previous
/// installation are still there. They stay in the manifest on disk until
/// this run has replaced or removed them, so an update that fails half-way
/// leaves an installation whose uninstaller - and whose next update - still
/// knows about all of it.
#[derive(Clone, Debug, Default)]
struct Carried {
    /// Files the new version no longer ships, until they are deleted.
    files: Vec<String>,
    /// The previous shortcuts, until the new set is in place.
    shortcuts: Vec<PathBuf>,
    /// The previous registry entries, while they are the ones that exist.
    registration: Option<Registration>,
}

/// The registry side of a manifest: which hive, and what was added there.
#[derive(Clone, Copy, Debug)]
struct Registration {
    machine_wide: bool,
    path_added: bool,
    folder_menu: bool,
}

/// The manifest to keep on disk at this moment: `new` plus everything of the
/// previous installation this run has not dealt with yet.
fn on_disk(new: &Manifest, carried: &Carried) -> Manifest {
    let mut m = new.clone();
    let key = |f: &str| f.replace('\\', "/").to_ascii_lowercase();
    for f in &carried.files {
        if !m.files.iter().any(|have| key(have) == key(f)) {
            m.files.push(f.clone());
        }
    }
    for s in &carried.shortcuts {
        if !m
            .shortcuts
            .iter()
            .any(|have| crate::existing::paths_equal(have, s))
        {
            m.shortcuts.push(s.clone());
        }
    }
    if let Some(r) = carried.registration {
        // The uninstaller looks in one hive: the previous one, as long as
        // its entries are the ones that exist.
        m.machine_wide = r.machine_wide;
        m.path_added |= r.path_added;
        m.folder_menu |= r.folder_menu;
    }
    m
}

/// Run the whole installation.
///
/// `cancel` stops a first installation between two files, and what was
/// copied is taken away again. An update finishes its copy before it looks
/// at `cancel`: a folder half of the old and half of the new version would
/// be worse than either.
pub fn run(opts: &Options, payload: &Payload, sink: Sink, cancel: &AtomicBool) -> Result<()> {
    let log = |s: String| sink(Event::Log(s));
    let step = |f: f32, s: &str| sink(Event::Progress(f, s.to_string()));

    // ---- preflight -------------------------------------------------------
    step(0.0, "Preparing");
    let dir_is_new = !opts.dir.exists();
    std::fs::create_dir_all(&opts.dir)
        .with_context(|| format!("create install directory {}", opts.dir.display()))?;
    check_writable(&opts.dir)?;
    let tools = payload_executables(payload);
    if let Some(busy) = running_in(&opts.dir, &tools) {
        return Err(failure(
            EXIT_IN_USE,
            format!(
                "{busy} is running from {} - wait for it to finish (or close it) and start \
                 the installer again",
                opts.dir.display()
            ),
        ));
    }
    // A setup program an earlier update had to move aside while it ran.
    let _ = std::fs::remove_file(opts.dir.join(SETUP_EXE_OLD));

    let version = payload_version(payload);
    let installed = crate::existing::find_all();
    let (same, others) = crate::existing::split(&installed, &opts.dir);
    match &same {
        Some(prev) => log(format!("Updating {} to {version}", prev.describe())),
        None => log(format!("Installing {version} into {}", opts.dir.display())),
    }

    let mut manifest = Manifest {
        version,
        install_dir: opts.dir.clone(),
        machine_wide: opts.scope == Scope::AllUsers,
        ..Default::default()
    };

    // ---- other installations ----------------------------------------------
    // One copy per machine: a previous installation in another folder, or in
    // the other scope, goes before this one is written - including its
    // Apps & features entry, which may be the very key this one is about to
    // create.
    if opts.remove_others {
        for other in &others {
            if other.machine_wide() && !crate::win::is_elevated() {
                log(format!(
                    "Kept {}: removing an installation for all users needs administrator rights",
                    other.describe()
                ));
                continue;
            }
            step(0.02, "Removing the other installation");
            log(format!("Removing {}", other.describe()));
            let target = crate::uninstall::Target {
                product: other.product,
                dir: other.dir.clone(),
                manifest: other.manifest.clone(),
            };
            let nested = |ev: Event| {
                if let Event::Log(line) = ev {
                    sink(Event::Log(format!("  {line}")));
                }
            };
            crate::uninstall::run(&target, &nested)
                .with_context(|| format!("remove {}", other.describe()))?;
        }
    } else {
        for other in &others {
            if other.scope == opts.scope && other.product == Product::Current {
                // One Apps & features entry per scope: this installation
                // takes it over, and the copy left behind is no longer
                // listed anywhere. (A legacy one keeps its own.)
                log(format!(
                    "Leaving {} in place. It is no longer listed in Apps & features; \
                     remove it later with \"{}\" --uninstall",
                    other.describe(),
                    other.dir.join(SETUP_EXE).display()
                ));
            } else {
                log(format!("Leaving {} in place", other.describe()));
            }
        }
    }

    // ---- files -----------------------------------------------------------
    let total_bytes = payload.total_size().unwrap_or(0);
    log(format!(
        "Copying {} of program files",
        human_size(total_bytes)
    ));
    let stop_between_files = same.is_none();
    let mut written: Vec<String> = Vec::new();
    let mut last = 0.0f32;
    let copied = payload
        .extract_to(&opts.dir, &[], &mut written, &mut |frac, name| {
            // The copy owns 0.05..0.75 of the bar.
            let f = 0.05 + 0.70 * frac;
            if f - last > 0.005 || frac >= 1.0 {
                last = f;
                sink(Event::Progress(f, format!("Copying {name}")));
            }
            !(stop_between_files && cancel.load(Ordering::Relaxed))
        })
        .and_then(|()| {
            if cancel.load(Ordering::Relaxed) {
                Err(failure(EXIT_CANCELLED, "cancelled"))
            } else {
                Ok(())
            }
        });
    if let Err(e) = copied {
        // Nothing below has run: no manifest of this run, no registry
        // entry. Without this, whatever was copied would sit in the folder
        // with nothing that knows how to remove it.
        abandon_copy(opts, same.as_ref(), &written, dir_is_new, &log);
        return Err(e);
    }
    manifest.files = written;

    // On an update, what the previous installation had - the files the new
    // version no longer ships, its shortcuts, its registry entries - stays
    // in the manifest until this run has dealt with it (see `Carried`).
    let mut carried = Carried::default();
    if let Some(prev) = &same {
        carried.files = obsolete_files(&prev.manifest.files, &manifest.files);
        carried.shortcuts = prev.manifest.shortcuts.clone();
        carried.registration = Some(Registration {
            machine_wide: prev.machine_wide(),
            path_added: prev.manifest.path_added,
            folder_menu: prev.manifest.folder_menu,
        });
    }
    // The manifest is saved after every step that creates something, so an
    // installation interrupted half-way can still be uninstalled cleanly.
    let save_manifest = |m: &Manifest, carried: &Carried| -> Result<()> {
        std::fs::write(opts.manifest_path(), on_disk(m, carried).render())
            .with_context(|| format!("write {}", opts.manifest_path().display()))
    };
    save_manifest(&manifest, &carried)?;

    // ---- files the new version no longer ships ----------------------------
    // Extracting over the old files replaced everything the new version
    // carries; what it does not carry any more would otherwise stay behind
    // for good, since the new manifest no longer lists it.
    if !carried.files.is_empty() {
        step(0.76, "Removing files of the previous version");
        let removed = remove_relative(&opts.dir, &carried.files, &log);
        log(format!(
            "Removed {removed} file(s) the new version no longer ships"
        ));
        carried.files.clear();
    }

    // ---- the setup program ------------------------------------------------
    step(0.78, "Writing the setup program");
    write_setup_exe(payload, &opts.setup_path())?;
    manifest.files.push(SETUP_EXE.to_string());
    log(format!(
        "Setup program (uninstall, update): {}",
        opts.setup_path().display()
    ));

    save_manifest(&manifest, &carried)?;

    // ---- shortcuts --------------------------------------------------------
    // In the scope's own folders: an installation for all users puts them
    // where every account finds them.
    step(0.80, "Creating shortcuts");
    shortcut::init_com();
    let cmd = cmd_exe();
    let prompt_args = shell_args(&opts.shell_path(), None);
    let setup = opts.setup_path();
    let window = opts.dir.join(GUI_EXE);
    for (place, launch) in wanted_shortcuts(opts, has_window(&tools)) {
        let (folder, label) = match place {
            Place::StartMenu => (opts.scope.start_menu_programs()?, "Start menu"),
            Place::Desktop => (opts.scope.desktop_dir()?, "Desktop"),
        };
        let link = folder.join(launch.file_name());
        // Every shortcut names the program folder as its working folder.
        // The window does not depend on it: it accepts absolute paths only
        // and hands each tool its `--config`, which a tool would otherwise
        // look for in the working folder.
        let s = match launch {
            // The window's own icon is the package's (its build script
            // embeds it), so the target's icon is the one to show.
            Launch::Window => Shortcut {
                link: &link,
                target: &window,
                args: "",
                working_dir: &opts.dir,
                description:
                    "A window to set up and run the tools of Rust DICOM Station: pCT package",
                icon: None,
            },
            Launch::Prompt => Shortcut {
                link: &link,
                target: &cmd,
                args: &prompt_args,
                working_dir: &opts.dir,
                description: "Command prompt with the pCT package tools on PATH",
                icon: Some(&setup),
            },
            Launch::Update => Shortcut {
                link: &link,
                target: &setup,
                args: "--update",
                working_dir: &opts.dir,
                description: "Download and install the newest release",
                icon: None,
            },
        };
        shortcut::create(&s)?;
        log(format!("{label}: {}", link.display()));
        manifest.shortcuts.push(link);
        save_manifest(&manifest, &carried)?;
    }
    // Shortcuts the previous installation had and this one does not want -
    // or has in another place now, after a change of scope.
    for link in std::mem::take(&mut carried.shortcuts) {
        let kept = manifest
            .shortcuts
            .iter()
            .any(|l| crate::existing::paths_equal(l, &link));
        if kept || !link.exists() {
            continue;
        }
        if !is_our_shortcut(&link) {
            log(format!(
                "Left {} alone: not a shortcut of this setup",
                link.display()
            ));
            continue;
        }
        match std::fs::remove_file(&link) {
            Ok(()) => log(format!("Removed {}", link.display())),
            Err(e) => log(format!("Could not remove {}: {e}", link.display())),
        }
    }

    save_manifest(&manifest, &carried)?;

    // ---- registry ---------------------------------------------------------
    step(0.85, "Registering the application");
    let hive = opts.scope.hive();
    // The same folder, but switched to the other scope: the old scope's
    // entries would otherwise list a second installation.
    let same_hive_prev = match &same {
        Some(prev) if prev.scope != opts.scope => {
            let prev_hive = prev.scope.hive();
            match crate::uninstall::remove_registration(
                Product::Current,
                &prev.manifest,
                &opts.dir,
                prev_hive,
                &log,
            ) {
                Ok(()) => log(format!("Removed the entries in {}", prev_hive.label())),
                Err(e) => log(format!(
                    "Could not remove the entries in {}: {e:#}",
                    prev_hive.label()
                )),
            }
            // From here on the manifest describes the new scope.
            carried.registration = None;
            save_manifest(&manifest, &carried)?;
            None
        }
        other => other.as_ref().map(|p| &p.manifest),
    };
    write_uninstall_entry(opts, hive, total_bytes, &manifest.version)?;
    log(format!("Listed in Apps & features ({})", hive.label()));
    if opts.folder_menu {
        write_folder_menu(opts, hive)?;
        manifest.folder_menu = true;
        log("Added \"Open pCT package prompt here\" to folders".into());
    } else if same_hive_prev.is_some_and(|m| m.folder_menu) {
        crate::uninstall::remove_folder_menu(Product::Current, hive)?;
        if let Some(r) = carried.registration.as_mut() {
            r.folder_menu = false;
        }
        log("Removed the folder context-menu entry".into());
    }
    save_manifest(&manifest, &carried)?;
    // `path_add` reports whether it changed anything, and on an update the
    // folder is usually on PATH already - put there by the previous
    // installation, which the manifest has to go on remembering or the
    // uninstaller would leave the entry behind.
    let path_was_ours = same_hive_prev.is_some_and(|m| m.path_added);
    let dir = opts.dir.to_string_lossy().to_string();
    if opts.add_to_path {
        if registry::path_add(hive, &dir)? {
            crate::win::broadcast_environment_change();
            log("Added the program folder to PATH".into());
            manifest.path_added = true;
        } else {
            manifest.path_added = path_was_ours;
        }
    } else if path_was_ours && registry::path_remove(hive, &dir)? {
        crate::win::broadcast_environment_change();
        log("Removed the program folder from PATH".into());
    }

    // Everything of the previous installation has been replaced or removed.
    save_manifest(&manifest, &Carried::default())?;

    step(1.0, "Installation complete");
    Ok(())
}

/// The copy stopped - cancelled, or a file could not be written - before
/// this run recorded anything. Leave the folder in a state something can
/// still clean up.
fn abandon_copy(
    opts: &Options,
    prev: Option<&crate::existing::Installed>,
    written: &[String],
    dir_is_new: bool,
    log: &dyn Fn(String),
) {
    match prev {
        // An update: the previous manifest stays the truth, and learns about
        // the files this run added to the folder.
        Some(prev) => {
            let mut m = prev.manifest.clone();
            if m.version.is_empty() {
                m.version = prev.version.clone();
            }
            let carried = Carried {
                files: written.to_vec(),
                ..Carried::default()
            };
            if let Err(e) = std::fs::write(opts.manifest_path(), on_disk(&m, &carried).render()) {
                log(format!(
                    "Could not update {}: {e}",
                    opts.manifest_path().display()
                ));
            }
        }
        // A first installation: take back what was copied.
        None => {
            let removed = remove_relative(&opts.dir, written, log);
            if dir_is_new {
                // Only succeeds when the folder is empty again.
                let _ = std::fs::remove_dir(&opts.dir);
            }
            if removed > 0 {
                log(format!("Removed the {removed} file(s) copied so far"));
            }
        }
    }
}

/// The setup program kept in the folder is this very binary with the
/// appended payload cut off, so it stays a few megabytes instead of carrying
/// a copy of the program.
fn write_setup_exe(payload: &Payload, dest: &Path) -> Result<()> {
    use std::io::{Read, Write};
    // The copy being replaced may still be running: the Update shortcut
    // starts it, and it hands over to the setup it downloaded. Windows will
    // not overwrite a running program but will rename one, so wait a moment
    // for it to exit and otherwise move it aside; the next run deletes it.
    if dest.exists() {
        let mut freed = false;
        for _ in 0..20 {
            if std::fs::remove_file(dest).is_ok() {
                freed = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        if !freed {
            let aside = dest.with_file_name(SETUP_EXE_OLD);
            let _ = std::fs::remove_file(&aside);
            std::fs::rename(dest, &aside).with_context(|| format!("replace {}", dest.display()))?;
        }
    }
    let exe = std::env::current_exe()?;
    let base_len = payload.base_exe_len()?;
    let mut src = std::fs::File::open(&exe)?;
    let mut out = std::io::BufWriter::new(
        std::fs::File::create(dest).with_context(|| format!("write {}", dest.display()))?,
    );
    let mut left = base_len;
    let mut buf = vec![0u8; 1 << 20];
    while left > 0 {
        let want = buf.len().min(left as usize);
        let n = src.read(&mut buf[..want])?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        left -= n as u64;
    }
    out.flush()?;
    Ok(())
}

fn write_uninstall_entry(
    opts: &Options,
    hive: registry::Hive,
    size_bytes: u64,
    version: &str,
) -> Result<()> {
    let key = Key::create(hive.hkey(), &Product::Current.uninstall_key_path())?;
    let uninst = opts.setup_path();
    key.set_str("DisplayName", APP_NAME)?;
    key.set_str("DisplayVersion", version)?;
    key.set_str("Publisher", PUBLISHER)?;
    key.set_str("InstallLocation", &opts.dir.to_string_lossy())?;
    key.set_str("DisplayIcon", &format!("{},0", uninst.display()))?;
    key.set_str(
        "UninstallString",
        &format!("\"{}\" --uninstall", uninst.display()),
    )?;
    key.set_str(
        "QuietUninstallString",
        &format!("\"{}\" --uninstall --silent", uninst.display()),
    )?;
    if !HOMEPAGE.is_empty() {
        key.set_str("URLInfoAbout", HOMEPAGE)?;
    }
    key.set_u32("NoModify", 1)?;
    key.set_u32("NoRepair", 1)?;
    key.set_u32("EstimatedSize", (size_bytes / 1024) as u32)?;
    Ok(())
}

/// "Open pCT package prompt here" on a folder and on the empty space inside
/// one: a command prompt in that folder with every tool on `PATH` - the way
/// a folder of radiographs is usually converted.
fn write_folder_menu(opts: &Options, hive: registry::Hive) -> Result<()> {
    let root = hive.hkey();
    let command = format!(
        "\"{}\" {}",
        cmd_exe().display(),
        shell_args(&opts.shell_path(), Some("%V"))
    );
    let icon = format!("{},0", opts.setup_path().display());
    for base in Product::Current.folder_menu_keys() {
        let k = Key::create(root, &base)?;
        k.set_str("", "Open pCT package prompt here")?;
        k.set_str("Icon", &icon)?;
        Key::create(root, &format!(r"{base}\command"))?.set_str("", &command)?;
    }
    Ok(())
}

/// Where a shortcut goes: the scope's own Start menu or desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    StartMenu,
    Desktop,
}

/// What a shortcut starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Launch {
    /// [`GUI_EXE`], the window that runs the tools.
    Window,
    /// The pCT package prompt: `cmd.exe` running [`SHELL_CMD`].
    Prompt,
    /// [`SETUP_EXE`] `--update`.
    Update,
}

impl Launch {
    /// The `.lnk` file name, one that [`is_our_shortcut`] accepts.
    fn file_name(self) -> String {
        match self {
            Launch::Window => Product::Current.window_shortcut(),
            Launch::Prompt => Product::Current.prompt_shortcut(),
            Launch::Update => Product::Current.update_shortcut(),
        }
    }
}

/// The shortcuts `opts` asks for, in the order they are made. The window
/// gets them only when the payload has it (`has_window`): a pack made before
/// `rds-pct-gui` existed would otherwise leave shortcuts to nothing.
fn wanted_shortcuts(opts: &Options, has_window: bool) -> Vec<(Place, Launch)> {
    let mut out = Vec::new();
    if opts.start_menu_shortcut {
        if has_window {
            out.push((Place::StartMenu, Launch::Window));
        }
        out.push((Place::StartMenu, Launch::Prompt));
        out.push((Place::StartMenu, Launch::Update));
    }
    if opts.desktop_shortcut && has_window {
        out.push((Place::Desktop, Launch::Window));
    }
    if opts.desktop_prompt {
        out.push((Place::Desktop, Launch::Prompt));
    }
    out
}

/// True when [`GUI_EXE`] is among `executables`, the payload's top-level
/// programs ([`payload_executables`]).
fn has_window(executables: &[String]) -> bool {
    executables.iter().any(|n| n.eq_ignore_ascii_case(GUI_EXE))
}

/// The executables at the top of the payload - the tools, which must not be
/// running while they are replaced.
pub fn payload_executables(payload: &Payload) -> Vec<String> {
    payload
        .entries()
        .unwrap_or_default()
        .into_iter()
        .map(|e| e.name)
        .filter(|n| !n.contains('/') && n.to_ascii_lowercase().ends_with(".exe"))
        .collect()
}

/// The first of `exes` (file names in `dir`) that is running, if any.
pub fn running_in(dir: &Path, exes: &[String]) -> Option<String> {
    exes.iter()
        .find(|name| !name.eq_ignore_ascii_case(SETUP_EXE) && is_running(&dir.join(name)))
        .cloned()
}

/// Product version: from the payload if `rds-pct-pack` recorded one, else ours.
pub fn payload_version(payload: &Payload) -> String {
    payload
        .read_text("payload-info.txt")
        .and_then(|t| {
            t.lines()
                .filter_map(|l| l.split_once('='))
                .find(|(k, _)| k.trim() == "version")
                .map(|(_, v)| v.trim().to_string())
        })
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
}

/// Files the previous installation listed that the new one does not, less
/// the few this installation writes itself after the copy.
fn obsolete_files(old: &[String], new: &[String]) -> Vec<String> {
    let norm = |f: &str| f.replace('\\', "/").to_ascii_lowercase();
    let keep: std::collections::HashSet<String> = new
        .iter()
        .map(|f| norm(f))
        .chain([MANIFEST_FILE, SETUP_EXE].map(norm))
        .collect();
    old.iter()
        .filter(|f| !keep.contains(&norm(f)))
        .cloned()
        .collect()
}

/// Delete `rels` (relative to `dir`, `/`-separated) and then the folders they
/// leave empty, never `dir` itself or anything outside it. Returns how many
/// files went.
fn remove_relative(dir: &Path, rels: &[String], log: &dyn Fn(String)) -> usize {
    let mut removed = 0;
    let mut parents: Vec<PathBuf> = Vec::new();
    for rel in rels {
        let Some(path) = safe_relative(dir, rel) else {
            continue;
        };
        if path.is_file() {
            match std::fs::remove_file(&path) {
                Ok(()) => removed += 1,
                Err(e) => log(format!("Could not remove {}: {e}", path.display())),
            }
        }
        let mut p = path.parent().map(Path::to_path_buf);
        while let Some(d) = p {
            if d == dir || !d.starts_with(dir) {
                break;
            }
            if !parents.contains(&d) {
                parents.push(d.clone());
            }
            p = d.parent().map(Path::to_path_buf);
        }
    }
    parents.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
    for d in parents {
        let _ = std::fs::remove_dir(&d);
    }
    removed
}

/// Writability probe - cheaper and more honest than inspecting ACLs.
fn check_writable(dir: &Path) -> Result<()> {
    let probe = dir.join(".rds-pct-write-test");
    match std::fs::write(&probe, b"x") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            Ok(())
        }
        Err(e) => bail!(
            "cannot write to {} ({e}).\nChoose another folder, or re-run the installer as \
             administrator for a machine-wide installation.",
            dir.display()
        ),
    }
}

/// A running executable cannot be overwritten on Windows; detect that early
/// by trying to open the file for writing.
fn is_running(exe: &Path) -> bool {
    if !exe.exists() {
        return false;
    }
    std::fs::OpenOptions::new().write(true).open(exe).is_err()
}

#[cfg(test)]
mod shortcut_tests {
    use super::*;

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn opts(start_menu: bool, desktop: bool, desktop_prompt: bool) -> Options {
        Options {
            start_menu_shortcut: start_menu,
            desktop_shortcut: desktop,
            desktop_prompt,
            ..Options::default()
        }
    }

    #[test]
    fn the_window_gets_a_start_menu_shortcut_and_a_desktop_one() {
        assert!(has_window(&strings(&[
            "prad-rti-gen.exe",
            "RDS-PCT-GUI.exe"
        ])));
        assert_eq!(
            wanted_shortcuts(&Options::default(), true),
            vec![
                (Place::StartMenu, Launch::Window),
                (Place::StartMenu, Launch::Prompt),
                (Place::StartMenu, Launch::Update),
                (Place::Desktop, Launch::Window),
            ],
            "the defaults: the Start menu, and the window on the desktop"
        );
        assert_eq!(
            wanted_shortcuts(&opts(false, true, true), true),
            vec![
                (Place::Desktop, Launch::Window),
                (Place::Desktop, Launch::Prompt)
            ],
            "the prompt on the desktop when asked"
        );
        assert_eq!(
            wanted_shortcuts(&opts(false, false, true), true),
            vec![(Place::Desktop, Launch::Prompt)],
            "the two desktop shortcuts are separate choices"
        );
        assert!(wanted_shortcuts(&opts(false, false, false), true).is_empty());
    }

    /// A pack made before the window existed: a shortcut to a missing
    /// `rds-pct-gui.exe` would only show an error.
    #[test]
    fn no_shortcut_to_the_window_is_made_when_the_payload_has_no_rds_pct_gui() {
        let tools = strings(&[
            "prad-rti-gen.exe",
            "radiograph-mlp.exe",
            "rds-pct-setup.exe",
        ]);
        assert!(!has_window(&tools));
        assert!(
            !has_window(&strings(&["bin/rds-pct-gui.exe"])),
            "only a program at the top of the payload is installed next to the tools"
        );
        let wanted = wanted_shortcuts(&opts(true, true, true), has_window(&tools));
        assert!(wanted.iter().all(|(_, l)| *l != Launch::Window));
        assert_eq!(
            wanted,
            vec![
                (Place::StartMenu, Launch::Prompt),
                (Place::StartMenu, Launch::Update),
                (Place::Desktop, Launch::Prompt),
            ],
            "the other shortcuts as before"
        );
    }

    /// The uninstaller, and an update that no longer wants a shortcut, only
    /// delete what [`is_our_shortcut`] recognises.
    #[test]
    fn every_shortcut_the_installation_makes_is_one_it_can_remove_again() {
        let folder = PathBuf::from(r"C:\Users\a\Desktop");
        for (_, launch) in wanted_shortcuts(&opts(true, true, true), true) {
            let link = folder.join(launch.file_name());
            assert!(is_our_shortcut(&link), "{}", link.display());
        }
    }
}

#[cfg(test)]
mod update_tests {
    use super::*;

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn an_update_removes_what_the_new_version_no_longer_ships() {
        let old = strings(&[
            "prad-rti-gen.exe",
            "retired-tool.exe",
            "docs/old-page.md",
            "docs/prad-rti-gen.md",
            "rds-pct-setup.exe",
        ]);
        let new = strings(&["prad-rti-gen.exe", "DOCS/prad-rti-gen.md", "new-tool.exe"]);
        assert_eq!(
            obsolete_files(&old, &new),
            strings(&["retired-tool.exe", "docs/old-page.md"]),
            "a retired tool goes; the setup program is rewritten, not removed"
        );
    }

    #[test]
    fn nothing_is_obsolete_when_the_file_list_is_unchanged() {
        let files = strings(&[
            "a.exe",
            "docs/b.md",
            "rds-pct-setup.exe",
            "install-manifest.txt",
        ]);
        assert!(obsolete_files(&files, &files).is_empty());
    }

    /// An update that fails after the copy must not leave a manifest that
    /// has forgotten the PATH entry, the folder menu and the shortcuts of
    /// the installation it was replacing: nothing would ever remove them.
    #[test]
    fn an_unfinished_update_still_lists_what_the_previous_installation_had() {
        let new = Manifest {
            version: "0.2.0".into(),
            install_dir: PathBuf::from(r"C:\pCT"),
            files: strings(&["prad-rti-gen.exe", "docs/prad-rti-gen.md"]),
            ..Manifest::default()
        };
        let link = PathBuf::from(r"C:\Users\a\Desktop\Rust DICOM Station - pCT package prompt.lnk");
        let carried = Carried {
            files: strings(&["retired-tool.exe", "DOCS/prad-rti-gen.md"]),
            shortcuts: vec![link.clone()],
            registration: Some(Registration {
                machine_wide: true,
                path_added: true,
                folder_menu: true,
            }),
        };
        let m = on_disk(&new, &carried);
        assert_eq!(
            m.files,
            strings(&[
                "prad-rti-gen.exe",
                "docs/prad-rti-gen.md",
                "retired-tool.exe"
            ]),
            "obsolete files stay listed, once"
        );
        assert_eq!(m.shortcuts, vec![link]);
        assert!(m.machine_wide && m.path_added && m.folder_menu);
        assert_eq!(m.version, "0.2.0");

        // Once every step has run, the manifest is the new one alone.
        let done = on_disk(&new, &Carried::default());
        assert_eq!(done.files, new.files);
        assert!(done.shortcuts.is_empty());
        assert!(!done.machine_wide && !done.path_added && !done.folder_menu);
    }

    /// A first installation that stops during the copy has no manifest and
    /// no Apps & features entry yet: nothing would ever remove what was
    /// copied, so it is taken back - and only that.
    #[test]
    fn a_first_installation_that_stops_takes_its_files_back() {
        let root = std::env::temp_dir().join(format!("rds-pct-abandon-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join(PLAIN_NAME);
        std::fs::create_dir_all(dir.join("docs")).unwrap();
        std::fs::write(dir.join("prad-rti-gen.exe"), b"x").unwrap();
        std::fs::write(dir.join("docs").join("a.md"), b"x").unwrap();
        let opts = Options {
            dir: dir.clone(),
            ..Options::default()
        };
        let written = strings(&["prad-rti-gen.exe", "docs/a.md"]);
        abandon_copy(&opts, None, &written, true, &|_| {});
        assert!(!dir.exists(), "the folder this run created is gone again");

        // A folder that was there before keeps what the user had in it.
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("prad-rti-gen.exe"), b"x").unwrap();
        std::fs::write(dir.join("prad-rti-gen.toml"), b"mine").unwrap();
        abandon_copy(&opts, None, &strings(&["prad-rti-gen.exe"]), false, &|_| {});
        assert!(!dir.join("prad-rti-gen.exe").exists());
        assert!(dir.join("prad-rti-gen.toml").exists());
        assert!(!opts.manifest_path().exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// An update that stops during the copy keeps the previous manifest -
    /// shortcuts, PATH and all - and adds the files this run brought.
    #[test]
    fn an_update_that_stops_keeps_the_previous_manifest_and_adds_the_new_files() {
        let root = std::env::temp_dir().join(format!("rds-pct-abandon-upd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let opts = Options {
            dir: root.clone(),
            ..Options::default()
        };
        let link = PathBuf::from(r"C:\Users\a\Desktop\Rust DICOM Station - pCT package prompt.lnk");
        let prev = crate::existing::Installed {
            product: Product::Current,
            scope: Scope::CurrentUser,
            dir: root.clone(),
            version: "0.1.0".into(),
            manifest: Manifest {
                version: "0.1.0".into(),
                install_dir: root.clone(),
                path_added: true,
                folder_menu: true,
                files: strings(&["prad-rti-gen.exe", "rds-pct-setup.exe"]),
                shortcuts: vec![link.clone()],
                ..Manifest::default()
            },
        };
        let written = strings(&["prad-rti-gen.exe", "new-tool.exe"]);
        abandon_copy(&opts, Some(&prev), &written, false, &|_| {});
        let m = Manifest::parse(&std::fs::read_to_string(opts.manifest_path()).unwrap());
        assert_eq!(m.version, "0.1.0", "still the installed version");
        assert_eq!(
            m.files,
            strings(&["prad-rti-gen.exe", "rds-pct-setup.exe", "new-tool.exe"])
        );
        assert_eq!(m.shortcuts, vec![link]);
        assert!(m.path_added && m.folder_menu);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_manifest_round_trips() {
        let m = Manifest {
            version: "0.1.1".into(),
            install_dir: PathBuf::from(r"C:\Program Files\Rust DICOM Station - pCT package"),
            machine_wide: true,
            path_added: true,
            folder_menu: false,
            files: strings(&["prad-rti-gen.exe", "docs/prad-rti-gen.md"]),
            shortcuts: vec![PathBuf::from(
                r"C:\x\Rust DICOM Station - pCT package prompt.lnk",
            )],
        };
        let back = Manifest::parse(&m.render());
        assert_eq!(back.version, m.version);
        assert_eq!(back.install_dir, m.install_dir);
        assert_eq!(
            (back.machine_wide, back.path_added, back.folder_menu),
            (true, true, false)
        );
        assert_eq!(back.files, m.files);
        assert_eq!(back.shortcuts, m.shortcuts);
    }
}
