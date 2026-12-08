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
| `crates/*` | the tools (`prad-rti-gen`, `radiograph-mlp`) and the library they share (`pdp-core`) | root workspace, edition 2024, Rust 1.85+, shared version in the root `Cargo.toml` |
| `installer/` | `pdp-setup` (Windows installer) and `pdp-pack` | **its own workspace**, edition 2021, builds for Windows only |
| `snap/snapcraft.yaml` | snap recipe | every tool is listed here by hand (CI checks it) |
| `docs/` | user documentation | shipped inside the installer and the tarball |
| `data-test/` | test radiographs | Git LFS; CI checks out without LFS. Fixtures that tests need live in `crates/<tool>/tests/data/` |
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
* The tools and `pdp-core` report errors as `Result<_, String>` with the
  message the user sees; the installer uses `anyhow`, and
  `plan::failure(code, ..)` when the error has its own exit code (the codes
  are part of the winget manifest - do not renumber them).
* No third-party installer framework and no new dependency without a reason:
  the installer is plain Rust on Win32 (`windows` crate) and egui.
* `installer/src/product.rs` is compiled into `pdp-pack` by path: plain data
  and pure functions only, nothing from the Win32 layer.

### pdp-core

* What more than one tool needs is here, once: `rootfile.rs` (ROOT ntuple
  reader), `inputs.rs` (files, folders, wildcards), `dicom.rs` (UIDs,
  `ds()`, the common modules, file meta), `rtimage.rs` (the RT Image
  writer) and `config.rs` (`Unit`, `[patient]`, `[study]`, `[geometry]`,
  overlaying a file on the compiled-in template). No `src/main.rs`: the
  installer and the snap check skip it.
* An RT Image is written by `pdp_core::rtimage::write_rt_image` whichever
  tool it comes from; a tool hands over values and resolved texts
  (`RtImage`) and says who it is with its `PRODUCT` (`dicom::Product`).
* `rootfile.rs` is a hand-written reader for exactly what a ROOT 6
  `TNtuple` needs (TTree v20, TBranch v13, `TLeafF`, zlib or uncompressed,
  baskets on disk or embedded). Anything else is refused by name; do not
  widen it without a file written by ROOT to test against. Every length and
  offset from the file is checked against the bytes that are there, and
  every streamed object has to end where its byte count says. Its tests
  read the fixtures of `prad-rti-gen`.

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
* Two paths, chosen by the extension: `*.txt` radiograph -> RT Image
  (`reader.rs`, `rtimage.rs`), `*.root` volume -> CT Image series
  (`volume.rs`, `ctimage.rs`). The ROOT reader and what both writers share
  are in `pdp-core`.
* The fixtures in `crates/<tool>/tests/data/*.root` are written by ROOT
  itself (`make-fixtures.C` there), not by test code, and are ordinary Git
  files, not LFS: CI needs them.
* A volume is all or nothing: every voxel of the grid exactly once, finite,
  inside the grid - otherwise the file fails. No `missing_value` here.
* Volume pixels are signed 16-bit, `pixel = RSP / rescale_slope`, the same
  for both output scales; only the Rescale tags differ. One slope for the
  whole series.
* A slice is the overlap-weighted mean of the voxel layers in its
  thickness (`volume::slabs`); the native thickness must stay an exact copy.
* Orientation comes only from `volume.patient_axes`. The geometry test in
  `volume.rs` checks every pixel's patient position for all 144 axis
  combinations: keep it passing when touching `volume::slice`.
* `--force` on a volume removes that volume's old slice files
  (`ctimage::is_slice_file`) before writing, and only after the new series
  was read and sliced successfully.

### radiograph-mlp

* A port of the ROOT macros `Radiograph_MLP.C` and `RotatingMovie.C` and
  their helpers, for `hull = 0` and `FP = 0`: particles of a WEPLator
  ntuple -> most likely path at the image plane -> (projections: sorted
  into angle bins, `events::Events::by_bin`) -> statistical cuts and energy
  layers per radiograph -> mean WEPL per pixel -> RT Image (`pdp-core`),
  PNG (`png.rs`, `font.rs`) and scan text; with projections also the
  rotation-axis estimate (`image::rotation_axis`).
* `tests/data/RG_Output_macro.txt` and `tests/data/rotating-movie/` are the
  output of the original macros for the two fixtures, and
  `the_radiograph_is_the_one_of_the_macro` /
  `the_projections_are_those_of_the_macro` compare with them. A change to
  `physics.rs` or `cuts.rs` that makes one fail has changed the image: it
  needs a reason that is in `docs/radiograph-mlp.md` under "Compared with
  the macros", and a new reference from the macro when a fixture changes -
  never a reference regenerated with the tool itself. The macros run in
  ROOT in WSL (the Windows ROOT cannot compile them).
* The images must not depend on the number of threads, not in the last
  bit: work is split into numbered jobs (`parallel.rs`) whose results come
  back in order, sums run over particles in file order, and the dither
  comes from seed, file and entry number. A projection is cut by its own
  particles only. Default threads: all processors but two.
* `radiograph-mlp.md` - Markdown, values in `| key | value |` tables under
  `## [section]` headings (`pdp_core::config::parse_markdown`) - is the
  compiled-in default configuration *and* the `--init-config` template: a
  new key goes into the template, the struct in `config.rs`
  (`deny_unknown_fields`), `Config::validate`, the table in
  `docs/radiograph-mlp.md` and - if it is an option too - `Cli::apply`.
  Options are laid over the file (and its `tracker.geometry_file`) before
  the one validation. TOML user files (0.3) are still read.
* A scan can be hundreds of millions of particles: keep per-particle data
  at its few numbers (`Events`, about 45 bytes at the peak) and free it
  before the files are written.
* Lengths are cm and energies MeV, as in the ntuple and the macros; mm
  only in the DICOM keys named `_mm`. Pixels follow the same rules as in
  `prad-rti-gen` (unsigned 16-bit, nothing non-finite).
* A position becomes a pixel or a cut cell with `floor`, never with a
  cast: a cast rounds towards zero and pulls the strip outside the lower
  edges into the image (`image::Grid::pixel_of`).
* A radiograph without a single particle is an error, not an empty file.
* The PNG is for looking at (`png.fill_holes` fills single empty pixels
  there only); the RT Image and the scan text never get invented values.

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
finds it by itself. What it has in common with the other tools comes from
`pdp-core` (`pdp-core.workspace = true`), not from a copy.
Details: [docs/release-versioning.md](docs/release-versioning.md).
