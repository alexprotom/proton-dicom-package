# Rust DICOM Station: pCT package

Open-source command-line tools for proton radiography and CT data in DICOM,
written in Rust, and a window to set them up and run them. For research and
QA - **not a medical device**.

A module of [Rust DICOM Station](https://github.com/alexprotom/rust-dicom-station)
(winget `RDS.pCT-package`, snap `rust-dicom-station-pct-package`). Up to
0.6.0 it was called *Proton DICOM Package* (`proton-dicom-package`, programs
`pdp-*`); its setup removes an installation of that
([installer/README.md](installer/README.md#an-installation-of-proton-dicom-package)).

| tool | does |
|---|---|
| [`rds-pct-gui`](docs/rds-pct-gui.md) | a window for the tools below: a tab per tool with its input files, its options and every key of its configuration (with the template's explanations as tooltips), and a Run button that starts the tool and shows what it prints |
| [`prad-rti-gen`](docs/prad-rti-gen.md) | converts proton radiography WEPL maps (ROOT `TTree::Scan` text output) into DICOM RT Image files, and reconstructed proton CT volumes (ROOT ntuples with the RSP) into DICOM CT Image series with a chosen slice thickness |
| [`pct-recon`](docs/pct-recon.md) | reconstructs a proton CT volume from the same lists of particles in one run of the three steps of the ROOT macros - `Filter` (cuts per projection), `Save_MLP_steps` (most likely paths), then the solver: OS-SART with RSP >= 0 and total-variation steps (default), or the macros' `DV_Sequence` - with the projections on the graphics card (Direct3D 12 / Vulkan / Metal) or on all processors, and writes the relative stopping power as DICOM CT series, one per iteration; configured in Markdown |
| [`radiograph-mlp`](docs/radiograph-mlp.md) | reconstructs proton radiographs from the list of measured particles (ROOT ntuple of WEPLator) - every particle placed where its most likely path crosses the image plane, as the ROOT macros `Radiograph_MLP.C` and `RotatingMovie.C` do: one radiograph per file, or one per angle of a turning object with an estimate of the rotation axis - and writes them as DICOM RT Images and, on request, PNG pictures; multithreaded, configured in Markdown |

More tools for proton radiographs and CT will join them; they share one
version, one installer and one snap.

## Installing

**Windows** - download
`rust-dicom-station-pct-package-X.Y.Z-windows-x86_64.exe` from the
[latest release](https://github.com/alexprotom/rust-dicom-station-pct-package/releases/latest)
and run it. It installs per user (no administrator rights) or for all users,
puts the tools on `PATH`, adds *Rust DICOM Station - pCT package* (the
window, `rds-pct-gui`) to the Start menu and the desktop, a *Rust DICOM
Station - pCT package prompt* to the Start menu and **Open pCT package
prompt here** to the context menu of folders. *Start ▶ Update Rust DICOM
Station - pCT package* fetches newer releases. Details and silent-install
options: [installer/README.md](installer/README.md). Once published to
winget:

```text
winget install RDS.pCT-package
```

**Linux** - from the Snap Store ([docs/snap.md](docs/snap.md)):

```text
sudo snap install rust-dicom-station-pct-package
rust-dicom-station-pct-package.prad-rti-gen --help
```

or unpack `rust-dicom-station-pct-package-X.Y.Z-linux-x86_64.tar.gz` from
the release and put its `bin/` on `PATH`.

**From source** (Rust 1.95 or newer; 1.87 for the command-line tools alone):

```text
cargo build --release          # every tool -> target/release/
cargo install --path crates/prad-rti-gen
cargo install --path crates/radiograph-mlp
cargo install --path crates/pct-recon
cargo install --path crates/rds-pct-gui
```

On Linux the window needs the X11 / Wayland client libraries to build:
`sudo apt install libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev
libxrandr-dev libxi-dev`.

## Quick start

```text
cd D:\data\cylindrical-phantom
prad-rti-gen --init-config                 # writes prad-rti-gen.toml; edit pixel size, SAD/SID, …
prad-rti-gen RG_Output_*.txt -o dicom      # one RT Image per projection, one series
prad-rti-gen RSP_7.root -o dicom --slice-thickness 3   # proton CT volume -> CT series in 3 mm slices
radiograph-mlp WEPLator.root --geometry Geometry.md --png -o dicom    # particles -> radiograph (RT Image + picture)
radiograph-mlp scan.root --angle-step 10 --deg-per-time 10 -o dicom    # a turning object -> one radiograph per 10 degrees
pct-recon scan.root -o dicom               # the same scan -> proton CT, one CT series per iteration (GPU)
rds-pct-gui                                # the same, in a window: a tab per tool and a Run button
```

## Repository

```text
crates/                one crate per tool (a Cargo workspace; shared version in Cargo.toml)
  prad-rti-gen/
  radiograph-mlp/
  pct-recon/
  rds-pct-gui/         the window: a tab per tool, Run starts the tool
  rds-pct-core/        library the tools share: ROOT reader, DICOM RT Image and CT writers, the
                       physics and cuts of a scan, common configuration
config/                configurations of the test data in data-test/ (radiograph-mlp, pct-recon, Geometry.md)
installer/             Windows installer (rds-pct-setup, rds-pct-pack) - its own workspace
snap/snapcraft.yaml    snap recipe
docs/                  documentation, shipped with the installer and the tarball
data-test/             test radiographs (Git LFS); the small ROOT files the tests read
                       are in crates/<tool>/tests/data/
assets/                icon
.github/workflows/     ci.yml (pull requests), release.yml (push to main), snap.yml
```

* [docs/release-versioning.md](docs/release-versioning.md) - branches, CI,
  how a release is made, winget, **adding a tool**.
* [docs/snap.md](docs/snap.md) - the snap: confinement, building,
  publishing.
* [installer/README.md](installer/README.md) - the Windows installer.

The test data in `data-test/` is stored with [Git LFS](https://git-lfs.com).
`git clone` fetches it when Git LFS is installed; `GIT_LFS_SKIP_SMUDGE=1 git
clone …` skips it.

## License

[MIT](LICENSE.txt).
