# pct-recon

Reconstructs proton radiographs and proton CT volumes from single-event
WEPL data and writes them as text, PNG and DICOM. It is a Rust port of the
ROOT macros in `reconstruction/` of
[alexprotom/pCT_sim](https://github.com/alexprotom/pCT_sim); the physics,
the event selection, the solver and the file contents follow the macros
step by step (see [Correspondence](#correspondence-with-the-root-macros)),
without ROOT and running on all cores.

```text
root -l -b -q 'export_ntuple.C("WEPLator.root", "WEPLator.bin")'
pct-recon --init-config                  # pct-recon.toml: geometry, angles, grid, ...
pct-recon radiograph WEPLator.bin -o run # WEPL radiograph per angle bin
pct-recon run WEPLator.bin -o run        # filter -> mlp -> reconstruct -> export
```

## Input

One row per proton, the TNtuple `E0:Xmu:Ymu:Xmd:Ymd:wepl:wepl_e:chi2:t` of
`WEPLator.root`:

| column | |
|---|---|
| `E0` | beam energy (MeV) |
| `Xmu`, `Ymu`, `Xmd`, `Ymd` | fibre indices hit in the upstream and downstream trackers (0 .. 767) |
| `wepl` | water-equivalent path length (cm) |
| `chi2` | quality of the residual-range determination |
| `t` | projection index or time; `[angles]` turns it into the gantry angle |

`pct-recon` does not read ROOT files. The macro
[`crates/pct-recon/root/export_ntuple.C`](../crates/pct-recon/root/export_ntuple.C)
exports any of the ntuples of the workflow:

```text
root -l -b -q 'export_ntuple.C("WEPLator.root", "WEPLator.bin")'   # binary table
root -l -b -q 'export_ntuple.C("TD.root", "TD.txt")'               # text table
```

The binary table (`.bin`) is compact and quick to read; the text form has a
header line with the column names and one row per line (any whitespace,
comma or tab separated; `#` starts a comment). `TTree::Scan()` output as
read by prad-rti-gen is accepted too. The column names are configurable
(`[input.columns]`); a `branch.leaf` name of a scan also matches its leaf.

The same formats serve for the calibration tables (`TD.root` for the
measured fibre positions, `SF.root` for the beam-spot map) and for a hull
exported from `Hull.root`.

## Configuration

`pct-recon --init-config` writes the commented `pct-recon.toml`; every key
is optional and falls back to the built-in default. The file is looked for
in the working directory, then next to the executable, or given with
`--config`. Relative file names inside it are taken from the working
directory first, then from the folder of the configuration file.

| section | holds |
|---|---|
| `[input]` | the event list and its column names |
| `[geometry]` | the eleven numbers of `Geometry.txt` (or `file = "Geometry.txt"` to read that file) |
| `[range_table]` | range–energy table (built-in: protons in water, 0–330 MeV, from `R_from_K.root`) and the water-equivalent thickness crossed before the object (`upstream_wet_cm`, the `K_to_R(E0) - 0.5` of the macros) |
| `[tracker]` | fibre index → position: `nominal`, `spot_map` (`Fiber_Positions`, SF table) or `fiber_map` (`GetTD`, TD table); dither; random seed |
| `[angles]` | angle = `degrees_per_unit * t - start_angle_deg`, bins of `step_deg`; the rotation axis (`axis_x_cm`, `axis_z_cm`) |
| `[selection]` | chi² cut, the statistical cuts (`sigma_cut`, `cut_pixel_size_cm`), energy layers for multi-energy scans, the fibre WET subtracted by `filter` for simulated data |
| `[hull]` | an object hull (`hull.bin` from `pct-recon hull`, or an export of `Hull.root`) |
| `[radiograph]` | pixel grid of the radiographs, image plane, display window, rows for the axis estimate |
| `[filter]` | field size (the cut grid of `filter`, and the vertical acceptance) |
| `[mlp]` | MLP step length and the number of blocks |
| `[reconstruction]` | voxel grid, cycles and directions of the solver, track storage, solved region, start map, `dp_cut` |
| `[export]` | iteration and projection to export, display window |
| `[dicom]`, `[patient]`, `[study]` | DICOM output (see below) |

## Commands

All commands take `--config FILE`, `--out DIR` (results and intermediate
files, default `.`) and `--threads N`.

### `radiograph [EVENTS]`

`Radiograph_MLP` / `RotatingMovie`: the events of every angle bin are
traced through the object (entry and exit points, most likely path) to the
image plane, selected with the statistical or energy-layer cuts and
averaged per pixel. Per bin with events, in `<out>/radiographs/`:

* `RG_Output_<bin>.txt` — the WEPL map as ROOT `TTree::Scan` text
  (`Row | x | y | WEPL`), the file prad-rti-gen and `results/plot_rad.py`
  read;
* `Angle<deg>.png` — 16-bit greyscale, windowed to `[radiograph]
  wepl_min .. wepl_max` and raised to `exponent`;
* `dicom/RG_Output_<bin>.dcm` — an RT Image (one series for all bins, the
  bin's angle as Gantry Angle) when `[dicom] rt_image` is on.

At the end the row medians of the summed radiograph are printed for the
rows `[radiograph] axis_rows` with their mean: the rotation-axis offset
estimate of `RotatingMovie`, to be entered as `[angles] axis_x_cm`.

### `filter [EVENTS]` → `filtered.bin`

`Filter`: chi² cut, hit positions, vertical acceptance, entry and exit
points (slab centred on the rotation axis, or the hull when configured),
MLP position at the axis plane, then the cuts per angle bin on the grid of
`[filter] field_size`. For simulated data (`[selection] simulation`) the
fibre WET is subtracted from the WEPL, as the macro did. The result is the
`FilteredData.root` ntuple (`E0 x0 y0 z0 x2 y2 z2 xd yd wepl Angle`) as a
binary table; `--text` writes a text table instead.

### `mlp [--blocks N] [--block B]` → `mlp_steps_<block>.bin`

`Save_MLP_steps`: the events are split into `N` interleaved blocks and
shuffled; for each one the most likely path through the object is computed
with one point per `[mlp] step_length_cm`, extended by the entry and exit
points and a point near each tracker, and rotated into the reconstruction
frame. The file holds the polylines with their WEPL and angle
(`pct-recon convert` turns it into the original `x y z` table with `-99`
separator rows).

### `reconstruct [--block B]` → `rsp_<block>.bin`

`Read_MLP_steps` + `DV_Sequence`: the voxels and chords of every track
(`VoxelChord`), then the iterative least-squares solver. The volume keeps
the RSP and the update map (dV) of every iteration; iteration 0 is the
initial map. The statistics of every cycle (pChi², vChi², σ_P, σ_V, RMS dV,
sum of dV and |dV| over the slices `low_slice..=high_slice`) are printed as
by the macro. `[reconstruction] storage` chooses the in-memory form of the
tracks (`voxels`, `codes`, `points` = `opt` 0, 1, 2) and `solve_region`
which voxels are solved (`cylinder` = `hull -1`, `all` = `-2`, or a hull
layer number).

### `export [--iteration N]` → `wet_<projection>_it<N>.txt`, `.png`, `dicom/`

`Read_RSP`: the blocks are averaged, the projection of `[export]`
(`xy`: sum over z, `zy`: over x, `xz`: over y) is written as a scan text
file (WET in cm; the RSP itself for a single slice; `dev = true` gives the
dV map) and a PNG, and the DICOM files below. `--no-dicom`, `--no-png`.

### `hull --cut RSP [--iteration N]` → `hull.bin`

`MakeHull`: from the averaged RSP volume, the object (RSP above the cut,
pruned of voxels with fewer than three face neighbours) and, outside it,
the distance to it in voxel layers. Set `[hull] file = "hull.bin"` to use it
in `filter` and `radiograph` (entry and exit points on the object surface)
and in `reconstruct` (`solve_region = <layer>`).

### `run [EVENTS] [--blocks N]`

`filter`, `mlp`, `reconstruct` and `export` in one go.

### `convert INPUT OUTPUT [--kind table|hull|mlp|rsp]`

Converts between the native binary files and text tables: an output
ending in `.bin` is the native form (a table, hull, MLP or RSP file,
depending on the input), `.scan` the ROOT `TTree::Scan` layout, anything
else a text table. Binary inputs are recognised by their magic number;
`--kind` says what a text table holds.

## DICOM output

`export` writes one CT series (SOP class CT Image Storage) per run into
`<out>/dicom/`: one image per y slice (the rotation axis), columns along x,
rows along the beam direction at 0°, 16-bit signed pixels with
`[dicom] rescale`:

* `hu` — stored = 1000 · RSP, Rescale Intercept −1000, so the displayed
  value is 1000 (RSP − 1), the Hounsfield convention viewers expect;
* `rsp` — stored = 1000 · RSP, Rescale Slope 0.001, Rescale Type `RSP`.

The patient coordinate system is: reconstruction x → x, beam direction z →
y, rotation axis y → z (Image Orientation Patient `1\0\0\0\1\0`, Image
Position Patient at the centre of the first voxel, in mm). `flip_x`,
`flip_y`, `flip_z` mirror the axes. Radiographs and the exported projection
are written as RT Images (as by prad-rti-gen: unsigned 16-bit pixels of
`rt_image_rescale_slope_mm` of WEPL, Rescale Type `WEPL_MM`). Patient,
study and equipment attributes come from `[patient]` and `[study]`; UIDs
are generated unless given.

## Files

| file | content |
|---|---|
| `filtered.bin` | binary table `E0 x0 y0 z0 x2 y2 z2 xd yd wepl Angle` (the `FilteredData.root` ntuple) |
| `mlp_steps_<b>.bin` | magic `PDPMLP01`, u64 track count, per track f32 WEPL, f32 angle, u32 point count, f32 x y z per point |
| `rsp_<b>.bin` | magic `PDPRSP01`, u32 bins x y z, f64 voxel size, f64 y origin, u32 iterations, then per iteration f32 RSP and f32 dV per voxel (x-major) |
| `hull.bin` | magic `PDPHULL1`, u32 bins x y z, f64 voxel size, f64 y origin, i16 layer per voxel |
| `*.bin` tables | magic `PDPTBL1\0`, u32 columns, names (u16 length + UTF-8), u64 rows, f32 values row by row |

All numbers are little-endian. `pct-recon convert` turns any of them into
the original ntuple layouts as text.

## Correspondence with the ROOT macros

| macro | here |
|---|---|
| `Get_Geometry` | `[geometry]` (`file` reads `Geometry.txt`) |
| `K_to_R`, `R_to_K` | built-in table from `R_from_K.root`, linear interpolation (the macros interpolated on 0.01 MeV / 0.001 cm grids) |
| `SigmaMatrix`, `MLI`, `MLP_plane`, `MLP_Calc` | unchanged formulas |
| `EntryExit` | unchanged; voxel indices use `floor` (the macros truncated towards zero, which differs only in the half-voxel below the lower volume edge) |
| `Statistical_Cuts`, `EnergyLayers` | unchanged, including the histogram binning of ROOT (`TH1D`, 800 bins over ±40 cm and 1200 over ±60 cm: means and RMS from bin centres, no under/overflow) and the exemption of the first energy from the upper range limit |
| `Fiber_Positions`, `GetTD` | `[tracker] fiber_position = "spot_map" / "fiber_map"`; only the single `SF.root` (`Angle = -1`) is supported; neighbours used for dither are bounds-checked |
| `Radiograph_MLP`, `RotatingMovie` | `radiograph`; all angle bins in one run; the special case of `RotatingMovie` for `E0 > 229.9 MeV` (raw coordinates in the fibre columns) is not ported |
| `Filter` | `filter`; the `Fiber_Positions` branch now also skips events without a calibrated position |
| `Save_MLP_steps` | `mlp`; Fisher–Yates shuffle with a seeded generator |
| `VoxelChord`, `Read_MLP_steps`, `GetVoxels` | `reconstruct` (`storage`) |
| `DV_Optimize`, `DV_Sequence` | `reconstruct`; the normal equations are solved by Gaussian elimination with pivoting; singular systems skip the cycle |
| `MakeHull` | `hull`; the pruning and the layer growth give the same result through a queue and a breadth-first search |
| `Read_RSP` | `export` |
| `run_reconstruction_3d.sh` (8 blocks in parallel processes) | `run --blocks 8`; blocks run one after the other, each on all cores |

Random numbers come from a seeded generator (`[tracker] seed`), so dither
and the event shuffle are reproducible; the numbers themselves differ from
ROOT's `TRandom`.

## Resources

The event list is held in memory as 32-bit values (36 bytes per event); the
tracks of a block as voxel indices and chords (6 bytes per crossed voxel,
`storage = "voxels"`) and the solver's work arrays as 64-bit values (8 bytes
per voxel per direction, 8 bytes per track per direction). Ten million
events of a 120³ volume need about 2 GB with one block; more blocks use
less memory per block and give the ensemble average the original workflow
relied on.
