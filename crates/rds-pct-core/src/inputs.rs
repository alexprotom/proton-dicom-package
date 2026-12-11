//! The input files of a run, from what was typed on the command line:
//! files, folders and wildcards, in an order a person would expect.

use std::path::{Path, PathBuf};

/// Sort key that orders embedded numbers numerically:
/// RG_Output_2 < RG_Output_10 (plain string order would put 10 first).
pub fn natural_key(p: &Path) -> Vec<(String, u64)> {
    let name = p.to_string_lossy().to_lowercase();
    let mut key = Vec::new();
    let mut text = String::new();
    let mut digits = String::new();
    for c in name.chars() {
        if c.is_ascii_digit() {
            digits.push(c);
        } else {
            if !digits.is_empty() {
                key.push((
                    std::mem::take(&mut text),
                    digits.parse().unwrap_or(u64::MAX),
                ));
                digits.clear();
            }
            text.push(c);
        }
    }
    let n = if digits.is_empty() {
        0
    } else {
        digits.parse().unwrap_or(u64::MAX)
    };
    key.push((text, n));
    key
}

/// `*` / `?` matching of one file name (case-insensitive), so that
/// `RG_Output_*.txt` also works in cmd.exe, which does not expand wildcards.
pub fn wildcard_match(pattern: &str, name: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let n: Vec<char> = name.to_lowercase().chars().collect();
    let (mut pi, mut ni, mut star, mut mark) = (0, 0, None, 0);
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ni;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ni = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

fn list_dir(dir: &Path, keep: impl Fn(&Path) -> bool) -> Result<Vec<PathBuf>, String> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|f| f.is_file() && keep(f))
        .collect();
    v.sort_by_cached_key(|p| natural_key(p));
    Ok(v)
}

/// Whether the file has one of the `extensions` (given without the dot),
/// in any case.
pub fn has_extension(path: &Path, extensions: &[&str]) -> bool {
    path.extension()
        .is_some_and(|x| extensions.iter().any(|e| x.eq_ignore_ascii_case(e)))
}

/// The files to work on: every file as it is given, every file a wildcard
/// matches, and of every folder the files with one of the `extensions`.
/// Something that is none of these is an error, and so is a wildcard that
/// matches nothing; an empty folder is a warning.
pub fn collect(inputs: &[PathBuf], extensions: &[&str]) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    for p in inputs {
        if p.is_dir() {
            let in_dir = list_dir(p, |f| has_extension(f, extensions))?;
            if in_dir.is_empty() {
                let kinds: Vec<String> = extensions.iter().map(|e| format!(".{e}")).collect();
                eprintln!(
                    "warning: no {} files in {}",
                    kinds.join(" or "),
                    p.display()
                );
            }
            files.extend(in_dir);
        } else if p.is_file() {
            files.push(p.clone());
        } else if let Some(pattern) = p
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .filter(|f| f.contains(['*', '?']))
        {
            let dir = match p.parent() {
                Some(d) if !d.as_os_str().is_empty() => d.to_path_buf(),
                _ => PathBuf::from("."),
            };
            let matched = list_dir(&dir, |f| {
                f.file_name()
                    .is_some_and(|n| wildcard_match(&pattern, &n.to_string_lossy()))
            })?;
            if matched.is_empty() {
                return Err(format!("no files match {}", p.display()));
            }
            files.extend(matched);
        } else {
            return Err(format!("input not found: {}", p.display()));
        }
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbered_files_sort_numerically() {
        let mut v: Vec<PathBuf> = [
            "RG_Output_10.txt",
            "RG_Output_2.txt",
            "RG_Output_1.txt",
            "RG_Output_0.txt",
        ]
        .iter()
        .map(PathBuf::from)
        .collect();
        v.sort_by_cached_key(|p| natural_key(p));
        let names: Vec<_> = v.iter().map(|p| p.to_string_lossy().into_owned()).collect();
        assert_eq!(
            names,
            [
                "RG_Output_0.txt",
                "RG_Output_1.txt",
                "RG_Output_2.txt",
                "RG_Output_10.txt"
            ]
        );
    }

    #[test]
    fn wildcards_match_file_names() {
        assert!(wildcard_match("RG_Output_*.txt", "RG_Output_12.txt"));
        assert!(wildcard_match("rg_output_?.TXT", "RG_Output_3.txt"));
        assert!(!wildcard_match("RG_Output_?.txt", "RG_Output_12.txt"));
        assert!(!wildcard_match("*.txt", "RG_Output_0.dcm"));
        assert!(wildcard_match("*", "anything"));
    }

    #[test]
    fn a_folder_gives_its_files_of_the_wanted_kinds_in_natural_order() {
        let dir = std::env::temp_dir().join(format!("rds-pct-core-inputs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["W_10.root", "W_2.ROOT", "notes.txt", "W_1.root"] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        let names = |files: Vec<PathBuf>| -> Vec<String> {
            files
                .iter()
                .map(|f| f.file_name().unwrap().to_string_lossy().into_owned())
                .collect()
        };
        let found = collect(std::slice::from_ref(&dir), &["root"]).unwrap();
        assert_eq!(names(found), ["W_1.root", "W_2.ROOT", "W_10.root"]);

        // A wildcard takes what it matches, whatever the kind.
        let found = collect(&[dir.join("*_1*")], &["root"]).unwrap();
        assert_eq!(names(found), ["W_1.root", "W_10.root"]);
        // A file is taken as it is.
        let found = collect(&[dir.join("notes.txt")], &["root"]).unwrap();
        assert_eq!(names(found), ["notes.txt"]);

        let err = collect(&[dir.join("*.dcm")], &["root"]).unwrap_err();
        assert!(err.contains("no files match"), "{err}");
        let err = collect(&[dir.join("missing.root")], &["root"]).unwrap_err();
        assert!(err.contains("input not found"), "{err}");
    }
}
