//! Removal of an installation, driven entirely by `install-manifest.txt`:
//! only files, shortcuts and registry keys that were actually created get
//! deleted, so an install into a shared folder cannot take the folder's other
//! contents with it.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::existing::paths_equal;
use crate::install::{Event, Manifest, Sink};
use crate::plan::*;
use crate::win::registry::{self, Hive};

/// Everything the uninstaller needs to know, resolved from disk.
pub struct Target {
    /// This product, or the one it was before ([`legacy`]), when a setup
    /// removes an installation of that.
    pub product: Product,
    pub dir: PathBuf,
    pub manifest: Manifest,
}

/// Load the manifest for an installation. `dir` defaults to the folder the
/// running uninstaller sits in.
pub fn discover(dir: Option<PathBuf>) -> Result<Target> {
    let dir = match dir {
        Some(d) => d,
        None => std::env::current_exe()?
            .parent()
            .context("executable has no parent directory")?
            .to_path_buf(),
    };
    let manifest_path = dir.join(MANIFEST_FILE);
    let text = std::fs::read_to_string(&manifest_path).with_context(|| {
        format!(
            "{} not found - this uninstaller must run from the folder it was installed into",
            manifest_path.display()
        )
    })?;
    let mut manifest = Manifest::parse(&text);
    if manifest.install_dir.as_os_str().is_empty() {
        manifest.install_dir = dir.clone();
    }
    Ok(Target {
        product: Product::Current,
        dir,
        manifest,
    })
}

/// True when the running uninstaller lives inside the folder it must delete.
pub fn running_from_target(target: &Target) -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|p| p.to_path_buf()))
        .map(|p| paths_equal(&p, &target.dir))
        .unwrap_or(false)
}

/// Copy ourselves to `%TEMP%` and re-run from there, so the install folder can
/// be deleted completely. Returns the spawned child.
pub fn relaunch_from_temp(target: &Target, extra_args: &[&str]) -> Result<std::process::Child> {
    let exe = std::env::current_exe()?;
    let tmp = std::env::temp_dir().join(format!("{PRODUCT_ID}-uninstall.exe"));
    // A leftover from an earlier run may still be scheduled for deletion.
    let _ = std::fs::remove_file(&tmp);
    std::fs::copy(&exe, &tmp).with_context(|| format!("copy uninstaller to {}", tmp.display()))?;
    let mut cmd = std::process::Command::new(&tmp);
    cmd.arg("--uninstall")
        .arg("--from")
        .arg(&target.dir)
        .args(extra_args);
    cmd.spawn()
        .with_context(|| format!("start {}", tmp.display()))
}

/// Remove the installation.
///
/// The manifest says *what* was installed; it does not get to say *where*.
/// It is a text file anyone can edit, and this may run elevated, so the
/// folder is the one the manifest was found in, every file entry has to
/// stay inside it, and a shortcut is only deleted when it carries one of
/// the names the setup gives its shortcuts.
pub fn run(target: &Target, sink: Sink) -> Result<()> {
    let log = |s: String| sink(Event::Log(s));
    let step = |f: f32, s: &str| sink(Event::Progress(f, s.to_string()));
    let m = &target.manifest;
    let dir = &target.dir;

    let exes: Vec<String> = m
        .files
        .iter()
        .filter(|f| !f.contains('/') && f.to_ascii_lowercase().ends_with(".exe"))
        .cloned()
        .collect();
    if let Some(busy) = crate::install::running_in(dir, &exes) {
        return Err(failure(
            EXIT_IN_USE,
            format!(
                "{busy} is still running from {} - wait for it to finish (or close it) and \
                 try again",
                dir.display()
            ),
        ));
    }

    // ---- registry ---------------------------------------------------------
    step(0.05, "Removing registry entries");
    let hive = if m.machine_wide {
        Hive::LocalMachine
    } else {
        Hive::CurrentUser
    };
    remove_registration(target.product, m, dir, hive, &log)?;

    // ---- shortcuts --------------------------------------------------------
    step(0.15, "Removing shortcuts");
    for link in &m.shortcuts {
        if !is_our_shortcut(link) {
            log(format!(
                "Left {} alone: not a shortcut of this setup",
                link.display()
            ));
            continue;
        }
        if link.exists() {
            match std::fs::remove_file(link) {
                Ok(()) => log(format!("Removed {}", link.display())),
                Err(e) => log(format!("Could not remove {}: {e}", link.display())),
            }
        }
    }

    // ---- files ------------------------------------------------------------
    step(0.25, "Removing program files");
    let total = m.files.len().max(1) as f32;
    let mut dirs: Vec<PathBuf> = Vec::new();
    for (i, rel) in m.files.iter().enumerate() {
        if is_setup_exe(target.product, rel) {
            continue; // handled last, it may be the running image
        }
        let Some(path) = safe_relative(dir, rel) else {
            log(format!("Left {rel} alone: not inside the program folder"));
            continue;
        };
        if path.is_file() {
            if let Err(e) = remove_with_retry(&path) {
                log(format!("Could not remove {}: {e}", path.display()));
            }
        }
        let mut p = path.parent().map(Path::to_path_buf);
        while let Some(d) = p {
            if paths_equal(&d, dir) || !d.starts_with(dir) {
                break;
            }
            if !dirs.contains(&d) {
                dirs.push(d.clone());
            }
            p = d.parent().map(Path::to_path_buf);
        }
        step(0.25 + 0.45 * (i as f32 / total), "Removing program files");
    }
    // Deepest first, and only when empty.
    dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
    for d in dirs {
        let _ = std::fs::remove_dir(&d);
    }

    // ---- the last few files -----------------------------------------------
    step(0.9, "Cleaning up");
    let _ = remove_with_retry(&dir.join(MANIFEST_FILE));
    for name in target.product.setup_exes() {
        let _ = remove_with_retry(&dir.join(name));
    }
    // Only removes the folder when nothing unexpected is left in it.
    match std::fs::remove_dir(dir) {
        Ok(()) => log(format!("Removed {}", dir.display())),
        Err(_) => log(format!(
            "Left {} in place - it still contains files that were not installed by the setup",
            dir.display()
        )),
    }

    step(1.0, "Uninstall complete");
    Ok(())
}

/// Undo the registry entries in `hive` of `product`'s installation in
/// `dir`: its Apps & features key, the folder context menu when it made
/// one, and its `PATH` entry when it added one. Also used by an update that
/// moves an installation to the other scope.
///
/// There is one Apps & features key and one folder-menu verb per hive, named
/// after the product, not the folder. A copy that was kept when another one
/// was installed in the same scope (`--keep-others`) no longer owns them:
/// they describe the newer installation and stay.
pub fn remove_registration(
    product: Product,
    m: &Manifest,
    dir: &Path,
    hive: Hive,
    log: &dyn Fn(String),
) -> Result<()> {
    match registered_dir(product, hive).filter(|owner| !paths_equal(owner, dir)) {
        Some(owner) => log(format!(
            "Left the Apps & features entry and the folder menu in place: they belong to \
             the installation in {}",
            owner.display()
        )),
        None => {
            registry::delete_tree(hive.hkey(), &product.uninstall_key_path())?;
            if m.folder_menu {
                remove_folder_menu(product, hive)?;
                log("Removed the folder context-menu entry".into());
            }
        }
    }
    if m.path_added {
        // The folder as it is now and, should it have been moved since, as
        // it was when PATH got its entry.
        let mut dirs = vec![dir.to_path_buf()];
        if !m.install_dir.as_os_str().is_empty() && !paths_equal(&m.install_dir, dir) {
            dirs.push(m.install_dir.clone());
        }
        let mut changed = false;
        for d in dirs {
            changed |= registry::path_remove(hive, &d.to_string_lossy())?;
        }
        if changed {
            crate::win::broadcast_environment_change();
            log("Removed the program folder from PATH".into());
        }
    }
    Ok(())
}

/// The folder `product`'s Apps & features entry in `hive` names, if there
/// is an entry.
fn registered_dir(product: Product, hive: Hive) -> Option<PathBuf> {
    registry::Key::open(hive.hkey(), &product.uninstall_key_path(), false)
        .ok()?
        .get_str("InstallLocation")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

/// Remove the folder verbs `install::write_folder_menu` created (or the
/// [`legacy`] setup did).
pub fn remove_folder_menu(product: Product, hive: Hive) -> Result<()> {
    for key in product.folder_menu_keys() {
        registry::delete_tree(hive.hkey(), &key)?;
    }
    Ok(())
}

/// Windows keeps files locked briefly after the owning process exits; the
/// uninstaller races its own parent, so retry for a few seconds.
fn remove_with_retry(path: &Path) -> std::io::Result<()> {
    if !path.exists() {
        return Ok(());
    }
    let mut last = Ok(());
    for attempt in 0..25 {
        match std::fs::remove_file(path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last = Err(e);
                std::thread::sleep(std::time::Duration::from_millis(if attempt < 5 {
                    50
                } else {
                    200
                }));
            }
        }
        if !path.exists() {
            return Ok(());
        }
    }
    last
}

/// The setup program `product` keeps in its folder.
fn is_setup_exe(product: Product, rel: &str) -> bool {
    rel.eq_ignore_ascii_case(product.setup_exes()[0])
}
