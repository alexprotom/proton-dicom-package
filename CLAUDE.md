# CLAUDE.md

Guidance for Claude Code in this repository. The human-facing documentation is
[README.md](README.md), [docs/](docs/) and [installer/README.md](installer/README.md);
this file only holds what an assistant needs on top of them.

## What this is

Rust DICOM Station: pCT package - a module of Rust DICOM Station:
open-source command-line tools, in Rust, for proton radiography and CT data
in DICOM, and a window that runs them. For research and QA - **not a
medical device**. The output is still clinical-looking data that people
measure on: a wrong pixel, unit or orientation is the worst kind of bug
here. Prefer failing a file with a clear message over writing a
plausible-looking wrong image.

Its names: *Rust DICOM Station: pCT package* where it is shown,
*Rust DICOM Station - pCT package* where it names a file or folder (no
colon on Windows), `rust-dicom-station-pct-package` for the repository,
the snap and the release files, `RDS.pCT-package` for winget and the
Windows product code, `rds-pct-*` for the crates and programs other than
the tools. Up to 0.6.0 it was *Proton DICOM Package*
(`proton-dicom-package`, `ProtonDicomPackage`, `pdp-*`).

## Layout: two Cargo workspaces

| path | what | notes |
|---|---|---|
| `crates/*` | the tools (`prad-rti-gen`, `radiograph-mlp`, `pct-recon`), the window that runs them (`rds-pct-gui`) and the library they share (`rds-pct-core`) | root workspace, edition 2024, Rust 1.85+ (pct-recon 1.87+, for wgpu; rds-pct-gui 1.95+, for eframe 0.36), shared version in the root `Cargo.toml` |
| `installer/` | `rds-pct-setup` (Windows installer) and `rds-pct-pack` | **its own workspace**, edition 2021, builds for Windows only |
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
* The tools and `rds-pct-core` report errors as `Result<_, String>` with the
  message the user sees; the installer uses `anyhow`, and
  `plan::failure(code, ..)` when the error has its own exit code (the codes
  are part of the winget manifest - do not renumber them).
* No third-party installer framework and no new dependency without a reason:
  the installer is plain Rust on Win32 (`windows` crate) and egui.
* `installer/src/product.rs` is compiled into `rds-pct-pack` by path: plain data
  and pure functions only, nothing from the Win32 layer.

### rds-pct-core

* What more than one tool needs is here, once: `rootfile.rs` (ROOT ntuple
  reader), `inputs.rs` (files, folders, wildcards), `dicom.rs` (UIDs,
  `ds()`, the common modules, file meta), `rtimage.rs` (the RT Image
  writer), `ctimage.rs` (a volume cut into slices and written as a CT
  series), `config.rs` (`Unit`, `[patient]`, `[study]`, `[geometry]`,
  overlaying a file on the compiled-in template), `tracker.rs` (`[input]`,
  `[tracker]` with Geometry.md / Geometry.txt, `[beam]`, hit positions,
  dither, the angle bins of a turning object), `physics.rs` (range table,
  slab entry and exit, MLP at a plane and in steps), `cuts.rs` (statistical
  cuts, energy layers, `[cuts]`) and `parallel.rs` (numbered jobs, results
  in job order). radiograph-mlp and pct-recon read a scan with the same
  code. No `src/main.rs`: the installer and the snap check skip it.
* An RT Image is written by `rds_pct_core::rtimage::write_rt_image` whichever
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
  (`volume.rs` reads it, `ctimage.rs` describes it). The ROOT reader, the
  slicing and both writers are in `rds-pct-core`.
* The fixtures in `crates/<tool>/tests/data/*.root` are written by ROOT
  itself (`make-fixtures.C` there), not by test code, and are ordinary Git
  files, not LFS: CI needs them.
* A volume is all or nothing: every voxel of the grid exactly once, finite,
  inside the grid - otherwise the file fails. No `missing_value` here.
* Volume pixels are signed 16-bit, one slope for the whole series:
  `rsp` stores `RSP / rescale_slope`; `hu` (the default - CT viewers read
  every CT as Hounsfield units) stores whole HU, the RSP read backwards
  through `[volume] hu_to_rsp` (`ctimage::HuCurve`), so that a planning
  system with that curve gets the RSP back. The default curve is the
  TOPAS Schneider conversion of the simulation workflow of the test data
  (docs/pct-recon.md, "Hounsfield units"); it is not 1000 x RSP.
* A slice is the overlap-weighted mean of the voxel layers in its
  thickness (`rds_pct_core::ctimage::slabs`); the native thickness must stay an
  exact copy.
* Orientation comes only from `volume.patient_axes`. The geometry test in
  `rds-pct-core/src/ctimage.rs` checks every pixel's patient position for all
  144 axis combinations: keep it passing when touching `ctimage::slice`.
* `--force` on a volume removes that volume's old slice files
  (`ctimage::is_slice_file`) before writing, and only after the new series
  was read and sliced successfully.

### radiograph-mlp

* A port of the ROOT macros `Radiograph_MLP.C` and `RotatingMovie.C` and
  their helpers, for `hull = 0` and `FP = 0`: particles of a WEPLator
  ntuple -> most likely path at the image plane -> (projections: sorted
  into angle bins, `events::Events::by_bin`) -> statistical cuts and energy
  layers per radiograph -> mean WEPL per pixel -> RT Image (`rds-pct-core`),
  PNG (`png.rs`, `font.rs`) and scan text; with projections also the
  rotation-axis estimate (`image::rotation_axis`).
* `tests/data/RG_Output_macro.txt` and `tests/data/rotating-movie/` are the
  output of the original macros for the two fixtures, and
  `the_radiograph_is_the_one_of_the_macro` /
  `the_projections_are_those_of_the_macro` compare with them. A change to
  `rds-pct-core`'s `physics.rs` or `cuts.rs` that makes one fail has changed the
  image (of pct-recon too): it
  needs a reason that is in `docs/radiograph-mlp.md` under "Compared with
  the macros", and a new reference from the macro when a fixture changes -
  never a reference regenerated with the tool itself. The macros run in
  ROOT in WSL (the Windows ROOT cannot compile them).
* The images must not depend on the number of threads, not in the last
  bit: work is split into numbered jobs (`rds_pct_core::parallel`) whose
  results come back in order, sums run over particles in file order, and the dither
  comes from seed, file and entry number. A projection is cut by its own
  particles only. Default threads: all processors but two.
* `radiograph-mlp.md` - Markdown, values in `| key | value |` tables under
  `## [section]` headings (`rds_pct_core::config::parse_markdown`) - is the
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

### pct-recon

* A port of `Filter.C`, `Save_MLP_steps.C` and `DV_Sequence.C` /
  `DV_Optimize.C` (with `VoxelChord.C`, `Read_MLP_steps.C` option 2,
  `GetVoxels.C`), for `hull = 0`, `FP = 0`, `start = 0`, `dp_cut = 0`,
  `frac = 1`, run as one command: particles -> `filter.rs` (slab entry and
  exit, MLP at the rotation axis, cuts per projection) -> `tracks.rs` (MLP
  polyline per particle of a block, turned into the object frame, cut to
  the grid plus 1 mm, 16-bit points of 10 um) -> `sart.rs` (OS-SART, the
  default) or `solver.rs` (the macros' DV sequence), both in double
  precision -> `output.rs` (mean of the blocks, one CT series per
  iteration - per step of every iteration for the DV sequence - via
  `rds_pct_core::ctimage`).
* Two solvers, `[reconstruction] algorithm`. `"dv"` is the port of the
  macros; `the_volume_is_the_one_of_the_macro` runs it as the macros do
  (`non_negative = false`, `tv_steps = 0`). `"sart"` is not in the macros:
  OS-SART over subsets of interleaved projections (`tracks::trace_subsets`
  puts a subset's tracks next to each other, `Gpu::new` never lets a chunk
  span two subsets, so `forward_part` / `backward_part` project one
  subset), RSP >= 0, and total-variation superiorization
  (`tv::Superiorization`, which the DV sequence can use too). Its defaults
  were chosen on the lungs scan with a digital twin (docs/pct-recon.md,
  "Choosing the settings"); change them only with such a comparison.
* Before block 2 is solved, the volumes of block 1 are projected along
  block 2's tracks (`held_out` in `main.rs`): the WEPL error on particles
  the volume has not seen. It is the measure for settings on real data
  (the rotation axis of the lungs scan was found with it); a block's own
  sigma_P is optimistic.
* `pct-recon.md` is the compiled-in default configuration *and* the
  `--init-config` template, same rules as radiograph-mlp's (template,
  struct with `deny_unknown_fields`, `Config::validate`, `docs/pct-recon.md`,
  `Cli::apply`). `config/pct-recon.md` in the repository root is the
  configuration of the test scan in `data-test/patient-lungs_0003`. Its
  `simulation = false` and the 0.100 cm `fiber_width_cm` of
  `config/Geometry.md` (not `Geometry.txt`'s 0.101) were measured against
  that scan's source CT (docs/pct-recon.md, "Checked against the source
  CT"): do not put the values of the real trackers back.
* The projections are a `project::Projector`: `project::Cpu` and
  `gpu::Gpu` (wgpu, shader `project.wgsl`). `Grid::walk` in `grid.rs` and
  `walk` in the shader are the same single-precision operations in the
  same order - change both or neither; the test
  `the_gpu_projects_as_the_processors_do` compares them (skipped without a
  graphics card, as in CI).
* Back projections add fixed-point numbers (64-bit integers of a
  power-of-two scale, `project::fixed_scale`; two 32-bit atomics with a
  carry on the GPU): the volume does not depend on the number of threads or
  on the GPU's scheduling, not in the last bit. CPU and GPU agree to about
  1e-5 per projection and 0.002 RSP in the volume after 7 iterations
  (single-precision walk and forward sums on the GPU).
* `tests/data/RSP_macro.root` is the output of the original macros
  (Filter -> Save_MLP_steps -> DV_Sequence, `run_macros.C`) for the
  phantom `phantom-rotation.root`; `the_volume_is_the_one_of_the_macro`
  compares with it. A change that makes it fail has changed the volume: it
  needs a reason in `docs/pct-recon.md` under "Compared with the macros",
  and a fixture change needs a new reference from the macros (WSL ROOT) -
  never one regenerated with the tool itself.
* Nothing of a track's voxels is stored: every projection walks the tracks
  again. A block lives on the GPU as its 16-bit points (~140 bytes per
  track); `[mlp] blocks` keeps a block within the card's memory.

### rds-pct-gui

* A window (eframe/egui 0.36, the version and look of Rust DICOM Station)
  that runs the tools; it does nothing a tool does not do on the command
  line. Run writes the tab's settings to `<state dir>/<tool>.md|toml`
  (`state.rs`) and starts the tool with `--config` it; the tool checks the
  values. The window validates no value itself - only what it cannot write
  (a list that is not TOML, a relative path).
* The settings of a tab are the tool's own template (`include_str!` in
  `tools.rs`), values read by `rds_pct_core::config::parse`; `settings.rs` only
  scans the template for order and explanations, and refuses a template
  where the two disagree (`every_template_reads_as_the_tool_reads_it`). A
  new configuration key needs nothing here; a new key that is an enum in
  the tool goes into `tools::CHOICES`, a new command-line option that is not
  a key into the tool's `options`, a new tool into `tools::TOOLS`.
* Every value written for a run must read back unchanged with the tool's
  reader (`the_settings_written_for_a_run_read_back_unchanged`); a number is
  shown as it is stored, never rounded by the widget.
* `--version` / `--help` answer without opening a window: the release, the
  snap and the installer smoke test call every executable with `--version`
  on machines without a screen.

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
* `APP_NAME` ("Rust DICOM Station: pCT package") is for display only; a
  folder or shortcut name is `PLAIN_NAME` (a colon in a Windows file name
  is an alternate data stream). `no_folder_or_shortcut_name_has_a_colon`
  guards it.
* An installation of Proton DICOM Package (<= 0.6.0, `plan::legacy`,
  `Product::Legacy`) is found through its own key and removed as one of the
  other installations - never updated in place - and `is_our_shortcut`
  accepts its shortcut names. Registry keys, shortcut names and the setup
  program's name come from a `Product`, so a removal works on the
  installation's own names. Keep `legacy` while such installations may
  still be around.
* The window is on the desktop by default (`desktop_shortcut`); the prompt
  only when chosen (`desktop_prompt`). A new option goes into `Options`,
  the flags, `args_for_relaunch` (tested by
  `every_choice_survives_the_elevated_relaunch`), `existing::options_from`,
  the wizard and the console summary.
* Command lines for a relaunch are built with `plan::quote_arg`, never with
  `format!("\"{}\"", path)`.
* `--silent` never opens a window, a console window included.
* The registry `PATH` value is only rewritten after it was read successfully.

## Adding a tool

`cargo new --bin crates/<tool>`, inherit the workspace fields, give it a
`description`; add it to `snap/snapcraft.yaml` (`rust-path` and an app);
document it in `docs/<tool>.md` and the README table. The Windows installer
finds it by itself. What it has in common with the other tools comes from
`rds-pct-core` (`rds-pct-core.workspace = true`), not from a copy.
Details: [docs/release-versioning.md](docs/release-versioning.md).
