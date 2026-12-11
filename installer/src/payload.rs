//! The installer payload - the files that end up in the install directory.
//!
//! A shipped `rust-dicom-station-pct-package-setup.exe` is the
//! `rds-pct-setup` binary with a zip appended to it and a small fixed-size
//! footer at the very end:
//!
//! ```text
//! [ rds-pct-setup.exe ][ payload.zip ][ "RDSPCT01" | u64 offset | u64 length ]
//! ```
//!
//! Appending rather than `include_bytes!`-ing the payload has one concrete
//! benefit: the first `offset` bytes are exactly the untouched setup binary,
//! so the uninstaller left behind in the install directory is a plain
//! truncated copy of ourselves - a few MB instead of a few hundred.
//!
//! A freshly `cargo build`-ed `rds-pct-setup.exe` has no payload; it then falls
//! back to a `payload/` directory next to the executable, which is handy when
//! working on the installer itself.

use anyhow::{bail, Context, Result};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Footer magic. Bump the trailing digits if the layout ever changes.
pub const MAGIC: &[u8; 8] = b"RDSPCT01";
/// magic + u64 offset + u64 length.
pub const FOOTER_LEN: usize = 8 + 8 + 8;

/// One file in the payload.
pub struct Entry {
    /// Path relative to the install directory, using `/` separators.
    pub name: String,
    /// Uncompressed size in bytes.
    pub size: u64,
}

pub enum Payload {
    /// Zip appended to our own executable.
    Embedded { exe: PathBuf, offset: u64, len: u64 },
    /// A `payload/` directory next to the executable (developer mode).
    Directory(PathBuf),
}

impl Payload {
    /// Locate the payload for the currently running executable.
    pub fn locate() -> Result<Payload> {
        let exe = std::env::current_exe().context("current_exe")?;
        if let Some((offset, len)) = read_footer(&exe)? {
            return Ok(Payload::Embedded { exe, offset, len });
        }
        let dir = exe
            .parent()
            .map(|p| p.join("payload"))
            .filter(|p| p.is_dir());
        match dir {
            Some(dir) => Ok(Payload::Directory(dir)),
            None => bail!(
                "no payload: this setup binary carries no embedded files and there is no \
                 'payload' directory next to {}.\nBuild a shippable installer with \
                 `cargo run --release --bin rds-pct-pack`.",
                exe.display()
            ),
        }
    }

    /// Byte length of the payload-free prefix of our executable, i.e. how many
    /// bytes to copy to obtain a working (payload-less) uninstaller.
    pub fn base_exe_len(&self) -> Result<u64> {
        Ok(match self {
            Payload::Embedded { offset, .. } => *offset,
            Payload::Directory(_) => std::env::current_exe()?.metadata()?.len(),
        })
    }

    /// List the files without extracting them.
    pub fn entries(&self) -> Result<Vec<Entry>> {
        match self {
            Payload::Embedded { .. } => {
                let mut zip = self.open_zip()?;
                let mut out = Vec::new();
                for i in 0..zip.len() {
                    let f = zip.by_index(i)?;
                    if f.is_file() {
                        out.push(Entry {
                            name: f.name().replace('\\', "/"),
                            size: f.size(),
                        });
                    }
                }
                Ok(out)
            }
            Payload::Directory(dir) => {
                let mut out = Vec::new();
                for e in walkdir::WalkDir::new(dir)
                    .into_iter()
                    .filter_map(|e| e.ok())
                {
                    if !e.file_type().is_file() {
                        continue;
                    }
                    let Ok(rel) = e.path().strip_prefix(dir) else {
                        continue;
                    };
                    out.push(Entry {
                        name: rel.to_string_lossy().replace('\\', "/"),
                        size: e.metadata().map(|m| m.len()).unwrap_or(0),
                    });
                }
                Ok(out)
            }
        }
    }

    /// Total uncompressed size of the payload.
    pub fn total_size(&self) -> Result<u64> {
        Ok(self.entries()?.iter().map(|e| e.size).sum())
    }

    /// Read a single small text file from the payload, if present.
    pub fn read_text(&self, name: &str) -> Option<String> {
        match self {
            Payload::Embedded { .. } => {
                let mut zip = self.open_zip().ok()?;
                let mut f = zip.by_name(name).ok()?;
                let mut s = String::new();
                f.read_to_string(&mut s).ok()?;
                Some(s)
            }
            Payload::Directory(dir) => std::fs::read_to_string(dir.join(name)).ok(),
        }
    }

    /// Write the payload into `dest`, leaving out the entries named in
    /// `skip`, and reporting progress as `(fraction, current file name)`.
    ///
    /// Every relative path is pushed onto `written` *before* its file is
    /// created, so the list is complete whenever this returns - with an
    /// error or without: the caller can then record or take back exactly
    /// what reached the disk, a half-written file included.
    ///
    /// `progress` is called before each file and answers whether to go on;
    /// `false` stops the copy there with a "cancelled" failure.
    ///
    /// `skip` is what makes a component optional: an installer carries every
    /// file it could install, and an unticked box means the file is passed
    /// over here rather than deleted afterwards - so it never lands on disk
    /// and never enters the manifest the uninstaller reads.
    pub fn extract_to(
        &self,
        dest: &Path,
        skip: &[&str],
        written: &mut Vec<String>,
        progress: &mut dyn FnMut(f32, &str) -> bool,
    ) -> Result<()> {
        let skipped = |name: &str| skip.iter().any(|s| s.eq_ignore_ascii_case(name));
        let cancelled = || crate::plan::failure(crate::plan::EXIT_CANCELLED, "cancelled");
        let entries = self.entries()?;
        let total: u64 = entries
            .iter()
            .filter(|e| !skipped(&e.name))
            .map(|e| e.size)
            .sum::<u64>()
            .max(1);
        let mut done: u64 = 0;
        match self {
            Payload::Embedded { .. } => {
                let mut zip = self.open_zip()?;
                for i in 0..zip.len() {
                    let mut f = zip.by_index(i)?;
                    if !f.is_file() {
                        continue;
                    }
                    let name = f.name().replace('\\', "/");
                    if skipped(&name) {
                        continue;
                    }
                    let out = safe_join(dest, &name)?;
                    if !progress(done as f32 / total as f32, &name) {
                        return Err(cancelled());
                    }
                    written.push(name);
                    if let Some(parent) = out.parent() {
                        std::fs::create_dir_all(parent)
                            .with_context(|| format!("create {}", parent.display()))?;
                    }
                    let mut w = std::io::BufWriter::new(
                        File::create(&out).with_context(|| format!("write {}", out.display()))?,
                    );
                    std::io::copy(&mut f, &mut w)
                        .with_context(|| format!("write {}", out.display()))?;
                    std::io::Write::flush(&mut w)
                        .with_context(|| format!("write {}", out.display()))?;
                    done += f.size();
                }
            }
            Payload::Directory(dir) => {
                for e in entries {
                    if skipped(&e.name) {
                        continue;
                    }
                    let src = dir.join(&e.name);
                    let out = safe_join(dest, &e.name)?;
                    if !progress(done as f32 / total as f32, &e.name) {
                        return Err(cancelled());
                    }
                    written.push(e.name);
                    if let Some(parent) = out.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    std::fs::copy(&src, &out)
                        .with_context(|| format!("copy {} -> {}", src.display(), out.display()))?;
                    done += e.size;
                }
            }
        }
        progress(1.0, "");
        Ok(())
    }

    fn open_zip(&self) -> Result<zip::ZipArchive<Section>> {
        let Payload::Embedded { exe, offset, len } = self else {
            bail!("not an embedded payload");
        };
        let section = Section::new(File::open(exe)?, *offset, *len);
        zip::ZipArchive::new(section).context("read embedded payload")
    }
}

/// Reject absolute paths and `..` components before joining onto `dest`.
fn safe_join(dest: &Path, rel: &str) -> Result<PathBuf> {
    let mut out = dest.to_path_buf();
    for part in rel.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." || part.contains(':') {
            bail!("payload contains an unsafe path: {rel}");
        }
        out.push(part);
    }
    Ok(out)
}

/// Read the payload footer of `exe`, if it has one.
pub fn read_footer(exe: &Path) -> Result<Option<(u64, u64)>> {
    let mut f = File::open(exe).with_context(|| format!("open {}", exe.display()))?;
    let file_len = f.metadata()?.len();
    if file_len < FOOTER_LEN as u64 {
        return Ok(None);
    }
    let mut buf = [0u8; FOOTER_LEN];
    f.seek(SeekFrom::End(-(FOOTER_LEN as i64)))?;
    f.read_exact(&mut buf)?;
    if &buf[..8] != MAGIC {
        return Ok(None);
    }
    let offset = u64::from_le_bytes(buf[8..16].try_into().unwrap());
    let len = u64::from_le_bytes(buf[16..24].try_into().unwrap());
    if offset + len + FOOTER_LEN as u64 != file_len {
        bail!("corrupt installer payload footer");
    }
    Ok(Some((offset, len)))
}

/// A read-only, seekable window into a larger file.
pub struct Section {
    file: File,
    start: u64,
    len: u64,
    pos: u64,
}

impl Section {
    pub fn new(file: File, start: u64, len: u64) -> Section {
        Section {
            file,
            start,
            len,
            pos: 0,
        }
    }
}

impl Read for Section {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let remaining = self.len.saturating_sub(self.pos);
        if remaining == 0 {
            return Ok(0);
        }
        let want = buf.len().min(remaining as usize);
        self.file.seek(SeekFrom::Start(self.start + self.pos))?;
        let n = self.file.read(&mut buf[..want])?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for Section {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        let new = match pos {
            SeekFrom::Start(n) => n as i64,
            SeekFrom::End(n) => self.len as i64 + n,
            SeekFrom::Current(n) => self.pos as i64 + n,
        };
        if new < 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "seek before start of payload",
            ));
        }
        self.pos = (new as u64).min(self.len);
        Ok(self.pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `payload/` folder with three files, and an empty folder to copy into.
    fn fixture(name: &str) -> (Payload, PathBuf) {
        let root =
            std::env::temp_dir().join(format!("rds-pct-payload-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let src = root.join("payload");
        std::fs::create_dir_all(src.join("docs")).unwrap();
        std::fs::write(src.join("a.exe"), b"aaaa").unwrap();
        std::fs::write(src.join("b.exe"), b"bbbb").unwrap();
        std::fs::write(src.join("docs").join("c.md"), b"cccc").unwrap();
        let dest = root.join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        (Payload::Directory(src), dest)
    }

    #[test]
    fn everything_that_was_copied_is_reported() {
        let (payload, dest) = fixture("all");
        let mut written = Vec::new();
        payload
            .extract_to(&dest, &[], &mut written, &mut |_, _| true)
            .unwrap();
        written.sort();
        assert_eq!(written, ["a.exe", "b.exe", "docs/c.md"]);
        assert_eq!(
            std::fs::read(dest.join("docs").join("c.md")).unwrap(),
            b"cccc"
        );
    }

    /// The caller takes back - or records - what `written` lists, so the
    /// list has to be exact when the copy stops early.
    #[test]
    fn a_cancelled_copy_reports_exactly_what_reached_the_disk() {
        let (payload, dest) = fixture("cancel");
        let mut written = Vec::new();
        let mut calls = 0;
        let err = payload
            .extract_to(&dest, &[], &mut written, &mut |_, _| {
                calls += 1;
                calls < 3
            })
            .unwrap_err();
        assert_eq!(crate::plan::exit_code_of(&err), crate::plan::EXIT_CANCELLED);
        assert_eq!(
            written.len(),
            2,
            "two files were started, the third was not"
        );
        let mut on_disk: Vec<String> = walkdir::WalkDir::new(&dest)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file())
            .map(|e| {
                e.path()
                    .strip_prefix(&dest)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        on_disk.sort();
        written.sort();
        assert_eq!(on_disk, written);
    }

    #[test]
    fn unsafe_payload_paths_are_refused() {
        let dest = Path::new("/inst");
        assert!(safe_join(dest, "docs/a.md").is_ok());
        assert!(safe_join(dest, "../x").is_err());
        assert!(safe_join(dest, "C:/Windows/x.dll").is_err());
    }
}
