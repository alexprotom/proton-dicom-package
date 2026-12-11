//! Installations that are already on the machine.
//!
//! Running a setup over an existing installation updates it in place rather
//! than adding a second copy: the one in the chosen folder keeps its folder
//! and the answers given when it was installed, and every other registered
//! installation (another folder, or the other scope) is removed. That is
//! also what winget relies on - `winget upgrade` simply runs the new setup.
//!
//! An installation is found through its Add/Remove Programs key, one per
//! hive, and described by the manifest in its folder. Installations made
//! under the package's earlier name ([`legacy`]) are found the same way,
//! through their own key: they are never updated in place, only removed.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};

use crate::install::Manifest;
use crate::plan::*;
use crate::win::registry::Key;

/// One registered installation.
#[derive(Clone, Debug)]
pub struct Installed {
    pub product: Product,
    pub scope: Scope,
    pub dir: PathBuf,
    /// `DisplayVersion` of its Apps & features entry.
    pub version: String,
    /// Empty when the folder or its manifest has gone missing - the entry is
    /// then only a registry leftover, which removing it cleans up.
    pub manifest: Manifest,
}

impl Installed {
    pub fn machine_wide(&self) -> bool {
        self.scope == Scope::AllUsers
    }

    /// "0.1.0 for all users in C:\Program Files\Rust DICOM Station - pCT
    /// package"; one of the [`legacy`] product says so: "Proton DICOM
    /// Package 0.6.0 for this user in ...".
    pub fn describe(&self) -> String {
        let who = match self.scope {
            Scope::CurrentUser => "for this user",
            Scope::AllUsers => "for all users",
        };
        let version = match (self.product, self.version.is_empty()) {
            (Product::Current, true) => "An unknown version".to_string(),
            (Product::Current, false) => self.version.clone(),
            (Product::Legacy, true) => format!("{} (version unknown)", legacy::NAME),
            (Product::Legacy, false) => format!("{} {}", legacy::NAME, self.version),
        };
        format!("{version} {who} in {}", self.dir.display())
    }
}

/// Every registered installation, this product's before the [`legacy`]
/// one's, the per-user one first.
pub fn find_all() -> Vec<Installed> {
    let mut out = Vec::new();
    for (product, scope) in Product::ALL
        .into_iter()
        .flat_map(|p| [(p, Scope::CurrentUser), (p, Scope::AllUsers)])
    {
        let Ok(key) = Key::open(scope.hive().hkey(), &product.uninstall_key_path(), false) else {
            continue;
        };
        let Some(dir) = key
            .get_str("InstallLocation")
            .filter(|s| !s.trim().is_empty())
        else {
            continue;
        };
        let dir = PathBuf::from(dir.trim());
        let mut manifest = std::fs::read_to_string(dir.join(MANIFEST_FILE))
            .map(|t| Manifest::parse(&t))
            .unwrap_or_default();
        if manifest.install_dir.as_os_str().is_empty() {
            manifest.install_dir = dir.clone();
        }
        manifest.machine_wide = scope == Scope::AllUsers;
        out.push(Installed {
            product,
            scope,
            version: key.get_str("DisplayVersion").unwrap_or_default(),
            dir,
            manifest,
        });
    }
    out
}

/// The installation in `dir`, which an install there updates in place, and
/// the others, which it removes (unless told to keep them). A [`legacy`]
/// installation is always one of the others, even in the same folder: its
/// registry entries and shortcuts carry the old names and have to go.
pub fn split(all: &[Installed], dir: &Path) -> (Option<Installed>, Vec<Installed>) {
    let mut same = None;
    let mut others = Vec::new();
    for i in all {
        if same.is_none() && i.product == Product::Current && paths_equal(&i.dir, dir) {
            same = Some(i.clone());
        } else {
            others.push(i.clone());
        }
    }
    (same, others)
}

/// Which installation a setup started without `--dir` should update: the one
/// in the scope asked for, else the newest (the per-user one on a tie, which
/// needs no administrator rights).
pub fn preferred<'a>(
    all: &'a [Installed],
    scope: Option<Scope>,
    dir: Option<&Path>,
) -> Option<&'a Installed> {
    if let Some(dir) = dir {
        return all.iter().find(|i| paths_equal(&i.dir, dir));
    }
    if let Some(scope) = scope {
        return all.iter().find(|i| i.scope == scope);
    }
    let mut best: Option<&Installed> = None;
    for i in all {
        best = match best {
            None => Some(i),
            Some(b) if compare_versions(&i.version, &b.version) == Ordering::Greater => Some(i),
            keep => keep,
        };
    }
    best
}

/// The options an installation was made with, as far as they can be read
/// back: its folder and scope, which shortcuts it has, the folder context
/// menu and the `PATH` entry. An update starts from these, so running it
/// changes nothing the user did not ask to change.
///
/// From a [`legacy`] installation, which is replaced rather than updated,
/// the folder is the new default one of its scope (its own carries the old
/// name), and the window is on the desktop as for a first installation:
/// the old setup put it there only together with the prompt, and off by
/// default.
pub fn options_from(i: &Installed) -> Options {
    let mut o = Options {
        scope: i.scope,
        dir: match i.product {
            Product::Current => i.dir.clone(),
            Product::Legacy => default_install_dir(i.scope),
        },
        ..Options::default()
    };
    let m = &i.manifest;
    // A manifest that could not be read says nothing about the rest; keep
    // the defaults rather than switch everything off.
    if m.files.is_empty() {
        return o;
    }
    // The scope's own folders first; an installation for all users made by
    // an earlier setup has its shortcuts in one account's profile, which
    // `classify_shortcut` still recognises by the path.
    let start = i.scope.start_menu_programs().ok();
    let desktop = i.scope.desktop_dir().ok();
    let on_desktop: Vec<&PathBuf> = m
        .shortcuts
        .iter()
        .filter(|l| {
            classify_shortcut(l, start.as_deref(), desktop.as_deref())
                == Some(ShortcutKind::Desktop)
        })
        .collect();
    o.start_menu_shortcut = m.shortcuts.iter().any(|l| {
        classify_shortcut(l, start.as_deref(), desktop.as_deref()) == Some(ShortcutKind::StartMenu)
    });
    o.desktop_shortcut = match i.product {
        Product::Current => on_desktop.iter().any(|l| !is_prompt_shortcut(l)),
        Product::Legacy => true,
    };
    o.desktop_prompt = on_desktop.iter().any(|l| is_prompt_shortcut(l));
    o.folder_menu = m.folder_menu;
    o.add_to_path = m.path_added;
    o
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShortcutKind {
    StartMenu,
    Desktop,
}

/// Which of the two shortcuts a recorded `.lnk` path was. Compared with the
/// folders of the user running the setup first, then by the path itself,
/// so a manifest written for another account still reads sensibly.
pub fn classify_shortcut(
    link: &Path,
    start_menu: Option<&Path>,
    desktop: Option<&Path>,
) -> Option<ShortcutKind> {
    let parent = link.parent()?;
    if start_menu.is_some_and(|s| paths_equal(parent, s)) {
        return Some(ShortcutKind::StartMenu);
    }
    if desktop.is_some_and(|d| paths_equal(parent, d)) {
        return Some(ShortcutKind::Desktop);
    }
    let lower = link
        .to_string_lossy()
        .to_ascii_lowercase()
        .replace('/', "\\");
    if lower.contains("\\start menu\\") {
        Some(ShortcutKind::StartMenu)
    } else if lower.contains("\\desktop\\") {
        Some(ShortcutKind::Desktop)
    } else {
        None
    }
}

/// Case- and separator-insensitive path equality, as Windows sees it.
pub fn paths_equal(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        p.to_string_lossy()
            .trim()
            .trim_end_matches(['\\', '/'])
            .to_ascii_lowercase()
            .replace('/', "\\")
    };
    norm(a) == norm(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inst(scope: Scope, dir: &str, version: &str) -> Installed {
        Installed {
            product: Product::Current,
            scope,
            dir: PathBuf::from(dir),
            version: version.to_string(),
            manifest: Manifest::default(),
        }
    }

    #[test]
    fn the_folder_decides_what_is_updated_and_what_is_removed() {
        let all = vec![
            inst(
                Scope::CurrentUser,
                r"C:\Users\a\AppData\Local\Programs\pCT",
                "0.8.7",
            ),
            inst(Scope::AllUsers, r"C:\Program Files\pCT", "0.8.5"),
        ];
        let (same, others) = split(&all, Path::new(r"c:\program files\pct\"));
        assert_eq!(same.unwrap().scope, Scope::AllUsers);
        assert_eq!(others.len(), 1);
        assert_eq!(others[0].scope, Scope::CurrentUser);

        let (same, others) = split(&all, Path::new(r"D:\Apps\pCT"));
        assert!(same.is_none(), "a new folder updates nothing in place");
        assert_eq!(others.len(), 2, "and both old copies are in the way");
    }

    fn legacy(scope: Scope, dir: &str, shortcuts: &[&str]) -> Installed {
        Installed {
            product: Product::Legacy,
            scope,
            dir: PathBuf::from(dir),
            version: "0.6.0".to_string(),
            manifest: Manifest {
                version: "0.6.0".to_string(),
                install_dir: PathBuf::from(dir),
                path_added: true,
                folder_menu: false,
                files: vec!["pdp-gui.exe".to_string(), "pdp-setup.exe".to_string()],
                shortcuts: shortcuts.iter().map(PathBuf::from).collect(),
                ..Manifest::default()
            },
        }
    }

    #[test]
    fn a_proton_dicom_package_installation_is_removed_even_in_the_same_folder() {
        let dir = r"D:\Apps\Tools";
        let all = vec![legacy(Scope::CurrentUser, dir, &[])];
        let (same, others) = split(&all, Path::new(dir));
        assert!(same.is_none(), "never updated in place");
        assert_eq!(others.len(), 1);
        assert_eq!(others[0].product, Product::Legacy);
        assert!(
            others[0]
                .describe()
                .starts_with("Proton DICOM Package 0.6.0 for this user"),
            "{}",
            others[0].describe()
        );
    }

    /// The new installation keeps what the old one was set up with - its
    /// scope, `PATH`, the folder menu, the prompt on the desktop - in a
    /// folder of the new name, with the window on the desktop.
    #[test]
    fn a_proton_dicom_package_installation_hands_on_its_choices_but_not_its_folder() {
        let old = legacy(
            Scope::CurrentUser,
            r"C:\Users\a\AppData\Local\Programs\Proton DICOM Package",
            &[
                r"C:\Users\a\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Proton DICOM Package.lnk",
                r"C:\Users\a\Desktop\Proton DICOM Package prompt.lnk",
            ],
        );
        let o = options_from(&old);
        assert_eq!(o.scope, Scope::CurrentUser);
        assert_eq!(o.dir, default_install_dir(Scope::CurrentUser));
        assert!(o.add_to_path && !o.folder_menu);
        assert!(o.start_menu_shortcut);
        assert!(o.desktop_shortcut && o.desktop_prompt);

        let bare = legacy(Scope::CurrentUser, r"C:\x", &[]);
        let o = options_from(&bare);
        assert!(!o.start_menu_shortcut);
        assert!(
            o.desktop_shortcut,
            "the window on the desktop, as by default"
        );
        assert!(!o.desktop_prompt);
    }

    /// An update of this product keeps the two desktop shortcuts as they
    /// were: either may have been switched off on purpose.
    #[test]
    fn an_update_keeps_the_desktop_shortcuts_it_finds() {
        let mut i = inst(Scope::CurrentUser, r"C:\x", "0.7.0");
        i.manifest.files = vec!["rds-pct-gui.exe".to_string()];
        i.manifest.shortcuts = vec![PathBuf::from(
            r"C:\Users\a\Desktop\Rust DICOM Station - pCT package prompt.lnk",
        )];
        let o = options_from(&i);
        assert_eq!(o.dir, PathBuf::from(r"C:\x"));
        assert!(!o.desktop_shortcut && o.desktop_prompt);
    }

    #[test]
    fn without_a_folder_the_newest_installation_is_the_one_to_update() {
        let all = vec![
            inst(Scope::CurrentUser, r"C:\u", "0.8.5"),
            inst(Scope::AllUsers, r"C:\m", "0.8.10"),
        ];
        assert_eq!(preferred(&all, None, None).unwrap().scope, Scope::AllUsers);
        assert_eq!(
            preferred(&all, Some(Scope::CurrentUser), None)
                .unwrap()
                .scope,
            Scope::CurrentUser,
            "unless a scope was asked for"
        );
        assert!(preferred(&all, None, Some(Path::new(r"D:\x"))).is_none());
        let tie = vec![
            inst(Scope::CurrentUser, r"C:\u", "0.8.7"),
            inst(Scope::AllUsers, r"C:\m", "0.8.7"),
        ];
        assert_eq!(
            preferred(&tie, None, None).unwrap().scope,
            Scope::CurrentUser,
            "a tie goes to the copy that needs no administrator rights"
        );
    }

    #[test]
    fn shortcuts_are_recognised_by_folder_then_by_path() {
        let start = Path::new(r"C:\Users\a\AppData\Roaming\Microsoft\Windows\Start Menu\Programs");
        let desk = Path::new(r"C:\Users\a\OneDrive\Desktop");
        let s = start.join("Rust DICOM Station - pCT package prompt.lnk");
        let d = desk.join("Rust DICOM Station - pCT package prompt.lnk");
        assert_eq!(
            classify_shortcut(&s, Some(start), Some(desk)),
            Some(ShortcutKind::StartMenu)
        );
        assert_eq!(
            classify_shortcut(&d, Some(start), Some(desk)),
            Some(ShortcutKind::Desktop)
        );
        // Another account's folders: the path alone still tells.
        assert_eq!(
            classify_shortcut(&s, None, None),
            Some(ShortcutKind::StartMenu)
        );
        assert_eq!(
            classify_shortcut(Path::new(r"C:\Users\b\Desktop\x.lnk"), None, None),
            Some(ShortcutKind::Desktop)
        );
        assert_eq!(classify_shortcut(Path::new(r"D:\x.lnk"), None, None), None);
    }
}
