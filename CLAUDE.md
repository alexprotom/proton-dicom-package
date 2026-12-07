# CLAUDE.md

Guidance for Claude Code in this repository. The human-facing documentation is
[README.md](README.md), [docs/](docs/) and [installer/README.md](installer/README.md);
this file only holds what an assistant needs on top of them.

## What this is

Proton DICOM Package: open-source command-line tools, in Rust, for proton
radiography and CT data in DICOM. For research and QA - **not a medical
device**. The output is still clinical-looking data that people measure on:
a wrong pixel, unit or orientation is the worst kind of bug here. Prefer
failing a file with a clear message over writing a plausible-looking wrong
image.

## Layout: two Cargo workspaces

| path | what | notes |
|---|---|---|
| `crates/*` | the tools (today `prad-rti-gen`) | root workspace, edition 2024, Rust 1.85+, shared version in the root `Cargo.toml` |
| `installer/` | `pdp-setup` (Windows installer) and `pdp-pack` | **its own workspace**, edition 2021, builds for Windows only |
| `snap/snapcraft.yaml` | snap recipe | every tool is listed here by hand (CI checks it) |
| `docs/` | user documentation | shipped inside the installer and the tarball |
| `data-test/` | test radiographs | Git LFS; CI checks out without LFS |
| `.github/` | `ci.yml` (pull requests), `release.yml` (push to `main`), `snap.yml` | |

`cargo` in the repository root never builds the installer, and the other way
round. A change that touches both needs both sets of checks.

## Checks to run before calling a change done

Exactly what CI runs (`-D warnings` included):

```text
# tools - repository root
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# installer - in installer/
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Do **not** run `.github/scripts/smoke-test-installer.ps1` or a packed
installer on the developer's machine without being asked: it installs for
the current user (registry, `PATH`, Start menu) and would replace a real
installation. CI runs it on a throw-away runner.

## Git workflow

* Work lands on `develop`; a pull request `develop` -> `main` releases it.
  ([docs/release-versioning.md](docs/release-versioning.md) describes the
  full `feature/* -> develop -> release -> main` scheme.)
* **A push to `main` is a release.** `release.yml` fails when the tag
  `v<version>` already exists, so a pull request into `main` must raise
  `version` in the root `Cargo.toml` and carry the refreshed `Cargo.lock`
  (`cargo build`). The installer's own `installer/Cargo.toml` version is not
  the package version and stays as it is.
* After the merge, `main` is merged back into `develop`.
* Never push, and do not commit unless asked. The maintainer runs git by
  hand: prepare the commands, the commit message and the pull-request title
  and text in the reply instead.
* Never `git add -A` / `git add .`. Stage named paths. `data-test/` can hold
  untracked local data (ROOT files of real acquisitions) that must not be
  committed; everything under `data-test/` that *is* committed goes through
  Git LFS.

## Conventions the code already follows

* Comments say *why*, in full sentences; tests are named as sentences
  (`a_trailing_backslash_does_not_escape_the_closing_quote`) and each new
  behaviour gets one.
* `prad-rti-gen` reports errors as `Result<_, String>` with the message the
  user sees; the installer uses `anyhow`, and `plan::failure(code, ..)` when
  the error has its own exit code (the codes are part of the winget
  manifest - do not renumber them).
* No third-party installer framework and no new dependency without a reason:
  the installer is plain Rust on Win32 (`windows` crate) and egui.
* `installer/src/product.rs` is compiled into `pdp-pack` by path: plain data
  and pure functions only, nothing from the Win32 layer.

### prad-rti-gen

* `crates/prad-rti-gen/prad-rti-gen.toml` is the compiled-in default
  configuration *and* the `--init-config` template. A new key goes into the
  template, the struct in `config.rs` (`deny_unknown_fields`),
  `Config::validate` and the table in `docs/prad-rti-gen.md`.
* Pixels are unsigned 16-bit with `WEPL = pixel * RescaleSlope`. Nothing
  non-finite may reach a pixel or a Decimal String: TOML accepts `nan` and
  `inf`, DICOM does not, so config numbers are validated as finite and
  `ds()` keeps Decimal Strings within 16 characters.
* Input files are untrusted text: sizes derived from them are computed with
  checked arithmetic and bounded before anything is allocated.

### Installer

* `install-manifest.txt` is untrusted input (plain text, and the uninstaller
  may run elevated). Paths from it go through `plan::safe_relative`,
  shortcuts through `plan::is_our_shortcut`, and the folder is the one the
  manifest was found in, never the one it names.
* The manifest on disk must always describe what is really there: it is
  saved after every step that creates something, and during an update it
  keeps the previous installation's shortcuts and registry flags until they
  have been replaced (`install::Carried`).
* Shortcut folders depend on the scope (`Scope::start_menu_programs`,
  `Scope::desktop_dir`); per-user folders are wrong for an all-users install.
* One Apps & features key and one folder-menu verb exist per hive, named
  after the product: check ownership (`InstallLocation`) before deleting.
* Command lines for a relaunch are built with `plan::quote_arg`, never with
  `format!("\"{}\"", path)`.
* `--silent` never opens a window, a console window included.
* The registry `PATH` value is only rewritten after it was read successfully.

## Adding a tool

`cargo new --bin crates/<tool>`, inherit the workspace fields, give it a
`description`; add it to `snap/snapcraft.yaml` (`rust-path` and an app);
document it in `docs/<tool>.md` and the README table. The Windows installer
finds it by itself. Details: [docs/release-versioning.md](docs/release-versioning.md).
