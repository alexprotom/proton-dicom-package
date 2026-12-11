# pct-recon

Reconstructs a proton CT volume from the list of measured particles and
writes it as DICOM:

| input | output |
|---|---|
| the particles of a scan of a turning object: a ROOT file (`*.root`) as WEPLator writes it, one entry per particle with its beam energy, its hits in the two trackers, its water-equivalent path length (WEPL) and its time (the angle step) | the **relative stopping power** (RSP, water = 1) of every voxel as **DICOM CT Image series** (SOP class 1.2.840.10008.5.1.4.1.1.2), one series per iteration of the solver (with the DV sequence: per step of every iteration) |

It runs the three steps of the ROOT macros of the reconstruction one after
the other, in one command:

| step | macro | what it does |
|---|---|---|
| 1. Filter | `Filter.C` | the entry and exit point of every particle on the slab of water it is taken to cross, its most likely position at the rotation axis, and the statistical cuts - every projection (angle bin) on its own |
| 2. MLP steps | `Save_MLP_steps.C` | the most likely path (MLP) of every particle through the object, one point per `[mlp] step_cm`, turned into the frame of the object |
| 3. Solver | `DV_Sequence.C`, `DV_Optimize.C` (with `VoxelChord.C`, `Read_MLP_steps.C`, `GetVoxels.C`) | the voxels each path crosses and its length in them, and the RSP that explains the WEPL of all particles: by default with **OS-SART**, RSP >= 0 and total-variation steps (not in the macros, [below](#os-sart-the-default)); or with the macros' **DV sequence** |

The projections of step 3 - hundreds of millions of paths walked through
the grid, forward and back, tens of times - run on the **graphics card**
by default, through wgpu (Direct3D 12 or Vulkan on Windows, Vulkan on
Linux, Metal on macOS: no CUDA or other vendor SDK, only the graphics
driver), or on **all processors**. ROOT does not have to be installed.

## Running it

```text
pct-recon scan.root                       # -> scan\RSP_it01\ ... next to the input
pct-recon scan.root -o out                # -> out\scan\RSP_it01\ ...
pct-recon scan.root --device cpu          # on the processors instead of the graphics card
pct-recon scan.root --iterations 16       # OS-SART (the default)
pct-recon scan.root --algorithm dv --steps 5 --iterations 7   # the DV sequence of the macros
pct-recon scan.root --algorithm dv --last-step-only            # ... one series per iteration
pct-recon -c lungs.md scan.root           # explicit configuration file
pct-recon --init-config                   # write the commented pct-recon.md
```

| option | |
|---|---|
| `-o, --out-dir <DIR>` | output folder (default: next to the first input); the series go into a folder inside it named after the first input |
| `--device <gpu\|cpu>` | where the projections run; overrides `reconstruction.device` (default `gpu`) |
| `--geometry <FILE>` | beam and trackers from a `Geometry.md`, or a `Geometry.txt` of the macros, instead of the `[tracker]` section |
| `--algorithm <sart\|dv>` | the solver; overrides `reconstruction.algorithm` (default `sart`) |
| `--iterations <N>` | iterations (`nIt`); overrides `reconstruction.iterations` |
| `--steps <N>` | DV sequence: directions per iteration (`nSteps`); overrides `reconstruction.steps` |
| `--blocks <N>` | blocks the particles are dealt into; overrides `mlp.blocks` |
| `--last-step-only` | DV sequence: one series per iteration instead of one per step (`output.every_step = false`) |
| `--threads <N>` | threads on the processors; `0` = all but two; overrides `reconstruction.threads` |
| `-c, --config <FILE>` | configuration file ([below](#configuration)) |
| `-f, --force` | replace the series of an earlier run (otherwise the run stops before it starts) |
| `--init-config [FILE]` | write the commented default configuration (default `pct-recon.md`) and exit |

Several input files are one scan: their particles make one volume, named
after the first file. The exit status is 0 when the series were written, 1
otherwise. In the snap the command is `rust-dicom-station-pct-package.pct-recon`
([snap.md](snap.md)).

## Input

The same files as [radiograph-mlp](radiograph-mlp.md#input) reads: a
`TNtuple` with one entry per particle (`E0:Xmu:Ymu:Xmd:Ymd:wepl:wepl_e:chi2:t`
by default, the names in `[input]`), and the geometry of the beam source
and the trackers in `[tracker]` or a `Geometry.md`. The time column turns
into the angle of the object:

    angle = time x deg_per_time - start_deg, within 0 to 360 degrees

and the particles are sorted into angle bins of `[angles] step_deg`: these
are the projections the cuts work on. Each particle is turned into the
frame of the object with its own angle, not with the angle of its bin.

## The three steps

### 1. Filter

For every particle, as in `Filter.C`:

* the chi2 cut (`[cuts] chi2_max`), and for simulated data
  (`[filter] simulation`) the WET of the tracker fibres taken off the WEPL
  (`fiber_wet_cm`, the macro's 0.5 cm);
* the hits: the middle of the channels (or spread over the channel with
  `dither`), plus the tracker offsets; a particle whose hits are both
  further from the middle than half the field in y is dropped;
* the slab of water as thick as the WEPL, centred on the rotation axis
  (`[angles] axis_z_cm`): the entry point on the line from the source
  through the upstream hit, the most likely exit point, and the most likely
  position at the rotation axis;
* a particle whose position at the axis is outside the field
  (`[filter] field_size_cm`) is dropped;
* then, projection by projection, the statistical cuts of
  `Statistical_Cuts.C` (or the energy layers of `EnergyLayers.C`), in cells
  of `[cuts] cell_size_cm` that cover the field.

What passes is what `FilteredData.root` would hold, in its order:
projection after projection, the particles of each in the order of the
file.

### 2. MLP steps

The particles are dealt out in turn into `[mlp] blocks` blocks - particle
`i * blocks + b` into block `b`, as `Save_MLP_steps.C` takes them - and
each block is reconstructed on its own (steps 2 and 3); the volume is the
mean of the blocks, as `Read_RSP.C` takes it. Fewer blocks give each
reconstruction more particles; more blocks need less memory.

For every particle of a block, the most likely path from 1 cm behind the
upstream tracker, along the line from the source to the entry point, then
one point every `step_cm` along the beam through the object (`MLP_Calc.C`),
the exit point, and on to 1 cm before the downstream tracker - turned about
the rotation axis by the particle's angle into the frame of the object.
The path is then cut where it enters and leaves the voxel grid, with a
margin of 1 mm, and its points are kept to 10 micrometres in 16-bit
numbers, as `Read_MLP_steps.C` does with its option 2: a block of 30
million paths is 4 GB.

### 3. The solver

The voxel grid, `[reconstruction] voxels` of `voxel_size_cm`, is centred on
the rotation axis in x and z and on `centre_y_cm` in y; x runs across the
beam at angle 0, y up, z along the beam at angle 0. The voxels that are
solved are those of the largest cylinder about the y axis that fits into
the grid (`region = "cylinder"`, the macros' `hull = -1`), or all of them
(`"all"`, `hull = -2`).

**The grid has to hold the whole object** - all of it that any particle
crosses, not only the part the field covers at every angle. The WEPL of
tissue outside the grid has nowhere to go: the solver puts it into the
voxels at the edge (a bright rim), the residuals stay large (sigma_P of
centimetres) and the iterations amplify the inconsistency into streaks and
grain. A patient wider than the field still needs a grid as wide as the
patient; voxels outside the field are seen from fewer angles, but they
take up their WEPL.

Every path is walked through the grid as in `VoxelChord.C`: the voxels it
crosses and the length of the path in each (the chord). A path that leaves
the grid at the top or the bottom is dropped: the WEPL it collected there
is not in the volume.

#### OS-SART (the default)

`algorithm = "sart"`: ordered-subsets SART, not in the macros. The
projections of a block are dealt into `subsets` subsets, projection p into
subset p mod `subsets`, so that each looks at the object from angles far
apart (with 36 projections and 12 subsets: 3 projections 120 degrees
apart). An iteration goes through the subsets one after the other - in an
order that keeps successive subsets far apart in angle too - and after
each one updates every voxel j:

    RSP_j += relaxation x sum_i (c_ij (WEPL_i - sum_k c_ik RSP_k) / L_i) / sum_i c_ij

over the particles i of the subset, c_ij the chord of path i in voxel j and
L_i the length of path i in the grid; then RSP below 0 is set to 0
(`non_negative`). One update per subset moves the volume as far as many
iterations of a method that looks at all projections at once.

After every iteration come `tv_steps` steps against the gradient of the
total variation of the volume (the sum over the voxels of the length of
the difference to the neighbours), each `tv_weight` times as long as the
change the measurements made in that iteration - total-variation
superiorization in the form of ASD-POCS (Sidky and Pan, 2008). With only a
few dozen projections, a least-squares solution has streaks along the
projection directions and grain that grow from iteration to iteration;
the total-variation steps take them out and keep edges, and since they
follow the size of the data's change they fade when the measurements stop
changing the volume. `tv_steps = 0` leaves them out.

The report shows per iteration: `sigma_P`, the RMS of WEPL - sum of chord
x RSP over the particles, each taken just before its subset updated the
volume; the RMS change the measurements and the total-variation steps made
(RSP); and the total variation per voxel.

#### DV sequence (the macros)

`algorithm = "dv"`. With `uni` = 1 / width of the grid, the residual of a particle is
`dp = uni (sum of chord x RSP - WEPL)` and the update map of a voxel
`dV = sum of uni x chord x dp / sum of uni x chord` over the particles
through it. From RSP = 0, every iteration takes `steps` further directions
- each the previous one projected forward along the paths and back into
the voxels - and the combination of them that makes the residuals as small
as possible: in odd iterations the sum of dV², in even ones the sum of dp²,
as `DV_Sequence.C` alternates. After every iteration the report shows what
the macro prints:

| | |
|---|---|
| `sigma_P` | residual per particle, `sqrt(sum dp² / (particles - voxels))` |
| `sigma_V` | what that leaves per voxel: `sigma_P / sqrt(crossings per voxel)` |
| `RMS dV` | RMS of the update map in the slices `report_slices` |
| `pChi2`, `vChi2` | sum of dp² and of dV², cm² |

`weight_along_track` weights a voxel's share of a residual by 1 - j / n
(the j-th of the n voxels of the path), the macro's `jWeight`.

`non_negative` and `tv_steps` act on the DV sequence too, after every
iteration (the macros have neither); the next iteration then starts from
the update map of the residuals of the changed volume. It converges more
slowly that way: for RSP >= 0 and total variation, use OS-SART.

#### The held-out check

Before the second block is solved, the volumes the first block gave (one
per iteration) are projected along the paths of the second block, which
the first never saw, and the report prints the RMS of WEPL - projection:

    held-out check, RMS WEPL - projection of block 1's volume over block 2's tracks, mm, by iteration: 1: 11.37 2: 7.33 ...

A block's own sigma_P is optimistic - with a few particles per voxel a
solution fits part of the noise of its own particles; the held-out figure
is not, and it rises when the volume is wrong (a wrong rotation axis, a
grid smaller than the object). It is the figure to compare settings of the
geometry with on real data.

## Graphics card or processors

`device = "gpu"` (the default) runs the projections on the graphics card
that wgpu finds - the high-performance one, through Direct3D 12, Vulkan or
Metal. Without one (or with only a software renderer), the run says so and
uses the processors. `--device cpu` asks for the processors.

* The paths of a block are uploaded once and stay on the card for all
  iterations: about 140 bytes per path, 4.4 GB for a block of 30 million.
  A block that does not fit stops the run with a message; take more
  `[mlp] blocks`, or `--device cpu`.
* What the solver needs in double precision - the dot products, the small
  system of every iteration, the volume itself, the total-variation steps -
  stays on the processors. OS-SART projects one subset at a time: the
  paths of a subset lie together on the card.
* A back projection adds the contributions of many paths in the same voxel
  in whatever order they arrive. Both on the card and on the processors
  every contribution is rounded to a fixed-point number first (a 64-bit
  integer of a power-of-two scale), and integers add up to the same sum in
  any order: **the volume does not change with the number of threads or
  with the card's scheduling, not in the last bit**.
* The card walks the paths in single precision, with the same operations
  as the processors, and sums a path's projection in single precision; the
  processors sum in double precision. A projection agrees to about 1e-5;
  the volumes of the test scan, after 7 iterations of the DV sequence on
  the macro's grid, to 0.002 RSP at most (RMS 0.0002) - two stored pixel
  values. The tests check both solvers on the phantom to 0.003 RSP.

On the test scan (268 million particles, 8 blocks of 32 million, an NVIDIA
GeForce RTX 4070 through Vulkan and 32 processors) a run takes:

| | `config/pct-recon.md`: 250 x 160 x 250 voxels, OS-SART, 16 iterations, GPU | the same grid, DV sequence 5 steps x 5 iterations, GPU | the macro's grid, 150³ voxels, DV sequence 5 x 7: GPU / CPU (30 threads) |
|---|---|---|---|
| Filter | 12 s | 12 s | 14 s / 14 s |
| MLP steps, per block | 6 - 8 s | 6 - 8 s | 6 - 11 s / 6 - 11 s |
| solver, per block | 45 - 51 s | 40 - 45 s | 35 s / 4 - 6 min |
| the whole run | 7.4 min, 16 series | 6.1 min, 25 series | 6.1 min / 42 min, 35 series |

Memory: the particles that the Filter step traced are kept at 44 bytes
each until the last block (11 GB for the test scan; 62 bytes, 15 GB, while
the cuts run); a block adds its paths (140 bytes each), and the solver its
volumes: the DV sequence its directions (8 bytes per path and direction),
OS-SART the weights of its subsets (4 bytes per voxel and subset, 0.5 GB
for 10 million voxels and 12 subsets). The test scan needs about 20 GB in
all.

## What is written

The series go into a folder named after the first input, inside `-o` or
next to the input; each series into a folder of its own:

```text
out\WEPLator_10deg_rotation\
    RSP_it01\RSP_it01_0001.dcm ... RSP_it01_0160.dcm
    RSP_it02\...
    ...
    RSP_it16\...                       the result: iteration 16
```

`RSP_itNN` is the volume after iteration NN of OS-SART. The DV sequence
writes one series per step of every iteration:

```text
out\WEPLator_10deg_rotation\
    RSP_it01_step1\RSP_it01_step1_0001.dcm ...
    RSP_it01_step2\...
    ...
    RSP_it05_step5\...                 the result: iteration 5, all 5 steps
```

`RSP_itNN_stepM` is the volume of iteration NN after its step M: the
combination of its first M directions, what the iteration gives with
`steps = M` (the last step is the iteration's result, the start of the
next). With `[output] every_step = false` (`--last-step-only`) only the
last step of every iteration is written, as `RSP_itNN`. Iteration 0, the
start, is RSP = 0 everywhere and is not written.

Every series is a CT Image series of its own (its own Series Instance UID
and number, counting up from `[volume] series_number`), all of them in one
study and one frame of reference. The volume is the mean of the blocks.
How it is cut into slices and stored is the same as for a volume that
[prad-rti-gen](prad-rti-gen.md#volumes) converts - the same writer:

* slices along `[volume] slice_axis` (default y, transverse) of
  `slice_thickness_mm` (default the voxel size), each the mean of the
  volume over its thickness;
* `patient_axes` says where the x, y and z axes of the grid point in the
  patient (default `["L", "S", "P"]`, as the macros' reconstructions look);
  the images are laid out as each plane is conventionally shown;
* signed 16-bit pixels: Hounsfield units (`output = "hu"`, the default;
  Rescale Type HU, 1 HU per pixel value) - the RSP read backwards through
  the calibration curve `[volume] hu_to_rsp`, see
  [Hounsfield units](#hounsfield-units) - or the RSP itself
  (`output = "rsp"`; Rescale Type RSP, `RSP = pixel x rescale_slope`) for
  software that reads the Rescale Type. A CT viewer takes every CT for
  Hounsfield units and would show the RSP as 0 to 2. The slope is raised
  when the volume would not fit.

A run that would replace series of an earlier run stops before it starts,
unless `--force`; then the old slice files of each series go when the new
one is written.

The report ends with the list of series written: iteration, step, folder,
series number and the range of the RSP.

## Hounsfield units

A proton CT measures the RSP. Hounsfield units belong to x-rays (the
attenuation relative to water), and no formula turns one into the other.
What connects them is the calibration curve of a planning system, HU ->
RSP (a stoichiometric calibration, Schneider et al. 1996). `output = "hu"`
stores the HU that `[volume] hu_to_rsp` turns into the reconstructed RSP:
the curve read backwards. A planning system with the same curve then works
with the RSP of the proton CT, to within half an HU (0.0005 RSP).

To fit the series to a planning system, put its curve into `hu_to_rsp` as
points `[HU, RSP]`:

* both columns rise from point to point, so that every RSP has one HU:
  leave out the flat parts of a curve, such as a cap for metal;
* between the points the curve is a straight line; beyond the first and the
  last point it goes on along the first and the last segment. With the
  default curve RSP 0 is -1010 HU, and a negative RSP (noise of the DV
  sequence) lies below that: nothing is clipped at -1024;
* the pixels are whole HU (Rescale Slope 1, Intercept 0); the slope is
  raised to 10 if the volume would not fit 16 bits. The default window is
  -1000 to 1000 HU.

The default is the curve of the simulation workflow of the test data:
`ts_HUtoMaterialSchneider.topas`, which its `ts_main.topas` includes - the
TOPAS Schneider conversion, a density for every HU (by sections, times a correction per
HU that matches Geant4's stopping power to the XiO planning system) and a
composition by HU sections. The RSP of every HU from -1000 to 2995 is that
density times the Bethe mass stopping power of the composition (Bragg
additivity, Geant4's I-values of the elements) at 200 MeV, over that of
G4_WATER (I = 78 eV). Five points follow it to within 0.0022 RSP (2 HU)
over the whole range:

| HU | RSP | |
|---|---|---|
| -1000 | 0.0101 | air |
| -120 | 0.8836 | adipose tissue |
| 40 | 1.0444 | soft tissue |
| 2000 | 2.0369 | dense bone |
| 2995 | 2.5713 | end of the table |

At 100 MeV the RSP differs by 0.3 % at most. With this curve water is
-4 HU, lung (RSP 0.15 - 0.3) -860 to -710 HU and bone (RSP 1.5 - 1.8)
940 to 1530 HU. For a patient simulated with this conversion, an exact
reconstruction would give back the HU of the CT it was made from. A real
one blurs, is noisy and can be biased: on the lungs test scan its RSP is a
few per cent low, and its HU are low by as much
([Checked against the source CT](#checked-against-the-source-ct)). Which
conversion a scan was simulated with is not recorded in its ntuple: check
the TOPAS settings of the run, or compare its radiographs with the WEPL
through the source CT, as was done for the lungs scan.

## Configuration

The configuration is a **Markdown** file, like radiograph-mlp's: a document
to read, whose values are in tables. `pct-recon --init-config` writes the
complete one, with every key, its default and what it means; a file of
your own only needs the rows it changes. Without `-c` the tool looks for
`pct-recon.md` and then `config/pct-recon.md` in the current folder, then
next to the executable. The repository keeps the configurations of its
test data in one folder, `config/`: `config/pct-recon.md` (the scan below)
next to `config/radiograph-mlp.md`, both naming the same
`config/Geometry.md`.

| section | holds |
|---|---|
| `[input]` | the ntuple and its column names (as radiograph-mlp) |
| `[tracker]` | beam source and trackers, or `geometry_file` (as radiograph-mlp) |
| `[beam]` | rest energy, range lost before the object |
| `[angles]` | angle bins (`step_deg`), time to angle (`deg_per_time`, `start_deg`), the rotation axis (`axis_x_cm`, `axis_z_cm`) |
| `[filter]` | field size, simulated data and the fibres' WET, dither |
| `[cuts]` | chi2, WEPL range, statistical cuts, energy layers (as radiograph-mlp) |
| `[mlp]` | step of the paths, number of blocks |
| `[reconstruction]` | voxel grid, solver (`algorithm`), iterations, DV steps and weighting, OS-SART subsets and relaxation, RSP >= 0, total-variation steps, solved region, report slices, device, threads |
| `[output]` | DV sequence: one series per step, or per iteration |
| `[volume]` | the CT series: slicing, orientation, HU (with the HU-to-RSP curve) or RSP, rescale, window, patient position, series number and description (as prad-rti-gen's `[volume]`) |
| `[patient]`, `[study]` | DICOM patient and study |

The arguments of the macros and where they are here:

| macro argument | here |
|---|---|
| `Filter(field_size_x_cm, field_size_y_cm, ...)` | `filter.field_size_cm` |
| `sigma_cut`, `cut_pixel_size` | `cuts.sigma`, `cuts.cell_size_cm` |
| `hull`, `xaxis`, `zaxis` | `hull = 0` only; `angles.axis_x_cm`, `axis_z_cm` |
| `startAngle`, `aV`, `A_step` | `angles.start_deg`, `deg_per_time` (the macro's `0`, "the time is the angle", is `1` here), `step_deg` |
| `dither`, `FP` | `filter.dither`; `FP = 0` only (nominal fibre positions) |
| `chi2_cut` | `cuts.chi2_max` |
| `EL`, `minRR`, `maxRR`, `count_cut` | `cuts.energy_layers`, `min_residual_range_cm`, `max_residual_range_cm`, `min_events` |
| `sim` | `filter.simulation` (and `fiber_wet_cm`) |
| `Save_MLP_steps(step_length, xaxis, zaxis, nBlocks, block)` | `mlp.step_cm`, the axis of `[angles]`, `mlp.blocks`; every block is run |
| `DV_Sequence(start, It, ...)` | `start = 0` only: every reconstruction starts from RSP = 0 |
| `pixel_size`, `binsX`, `binsY`, `binsZ`, `ylow` | `reconstruction.voxel_size_cm`, `voxels`, `centre_y_cm` (`ylow` = centre - half the height) |
| `LowSlice`, `HighSlice` | `reconstruction.report_slices` |
| `nSteps`, `nIt` | `reconstruction.steps`, `iterations` |
| `frac` | `1` only |
| `jWeight` | `reconstruction.weight_along_track` |
| `dp_cut` | `0` only |
| `opt` | `2` only: the paths are kept as points and walked again for every projection |
| `hull` (of `DV_Sequence`) | `reconstruction.region`: `-1` cylinder, `-2` all |
| `Read_RSP(..., It, ..., nBlocks, ...)` | every iteration (and step) is written, the mean of the blocks |
| the `0.5` cm taken off the range of the beam | `beam.upstream_range_loss_cm` |
| `Geometry.txt` | `[tracker]`, a `Geometry.md`, or `--geometry Geometry.txt` |

## Compared with the macros

The physics of steps 1 and 2 - slab, exit point, MLP, cuts - is the code
of radiograph-mlp, which was checked against `Radiograph_MLP.C` and
`RotatingMovie.C` ([there](radiograph-mlp.md#compared-with-the-macros)).
Where pct-recon does something differently from the macros, on purpose:

* **The direction in which a path enters the object** is that of the line
  from the source through the entry point, as in `MLP_plane.C`.
  `Save_MLP_steps.C` divides the entry point by the distance of the source
  from the *tracker* instead of from the entry point, which tilts the
  direction by a few per cent (for an entry 10 cm in front of the axis, by
  3 %).
* **Paths are cut to the grid** (with 1 mm all round) before their points
  are rounded to 10 micrometres. `Read_MLP_steps.C` (option 2) rounds first
  - a point beyond 32.767 cm from the axis, near the trackers, does not
  fit into 16 bits - and moves only the first and the last point, with a
  margin of 1 mm on five sides of the grid and none on the top. Points are
  rounded to the nearest 10 micrometres, not cut off towards zero.
* **No shuffle** of the particles of a block: `Save_MLP_steps.C` shuffles
  them, which only matters for `frac < 1`.
* **Range and energy** are interpolated in the range table in double
  precision; the macros read them from tables in steps of 0.01 MeV and
  0.001 cm.
* **Sums** of the back projections are exact fixed-point sums (see above);
  the macros sum in double precision in the order of the particles.
* **A particle without a path** (a WEPL beyond its range) is dropped and
  counted; the macro computes a path from energies the table does not have.

The test scan `data-test/patient-lungs_0003/WEPLator_10deg_rotation.root`
(36 projections of 268 million simulated particles, 300 MeV) has next to it
the macro's own reconstruction, `RSP_0.root` .. `RSP_7.root`: 8 blocks of
150³ voxels of 2 mm, 7 iterations. With the DV sequence on the same grid
(5 steps and 7 iterations, field 30 cm, axis at 0 - the settings of
pct-recon 0.5.0's `config/pct-recon.md`):

* the same anatomy, the same orientation and the same artefacts at the edge
  of the solved cylinder (the body is wider than the grid; see
  [below](#choosing-the-settings-the-lungs-test-scan));
* after iteration 1, the RSP in the body agrees to 0.035 RMS (mean
  difference -0.001, correlation 0.998); later iterations differ more
  (0.24 RMS after iteration 7, mean -0.015), because the macro's volume is
  noisier - the settings of its run (cuts, field) are not recorded with it.

A closer comparison is made on the small phantom of the tests
(`crates/pct-recon/tests/data`), on which the macros themselves were run
with the same settings (`run_macros.C` there; the test
`the_volume_is_the_one_of_the_macro` repeats it):

| iteration | sigma_P, macro / here | RMS dV, macro / here | RSP here - macro: mean, RMS |
|---|---|---|---|
| 0 | 31.907 / 31.908 mm | 28.195 / 28.195 mm | |
| 1 | 1.2909 / 1.2904 mm | 0.1821 / 0.1825 mm | +0.0001, 0.005 |
| 2 | 0.9151 / 0.9154 mm | 0.0989 / 0.0945 mm | +0.0001, 0.006 |
| 3 | 0.8930 / 0.8917 mm | 0.0174 / 0.0175 mm | +0.0001, 0.007 |
| 4 | 0.8759 / 0.8737 mm | 0.0159 / 0.0157 mm | +0.0001, 0.012 |

28 145 particles pass the macro's cuts, 28 147 these. The phantom (water
with an insert of RSP 1.6) comes out at 0.99 - 1.01 and 1.60 - 1.62.

## Checking a result

* Open the last iteration (`RSP_it16`; `RSP_it07_step5` with the DV
  sequence) in a DICOM viewer: is the patient the right way up and round?
  Heart on the left, spine at the back - if not, `[volume] patient_axes`.
* Water should come out at RSP 1.0, air near 0, lung around 0.15 - 0.3,
  bone 1.5 - 1.8 - in HU with the default curve about 0, -1010, -860 to
  -710 and 940 to 1530. Values a few per cent low in the whole body can be
  the reconstruction rather than the data: see
  [Checked against the source CT](#checked-against-the-source-ct).
* Is all of the patient inside the grid, with air all round? A bright rim
  at the edge of the solved cylinder means it is not: widen the grid (and
  the field, up to what the trackers saw).
* The report: `sigma_P` should fall over the first iterations and then
  level off. Many particles "outside the field at the axis" mean that the
  field is smaller than what the trackers saw. The held-out check should
  be a few millimetres; compare it for a few values of `axis_x_cm` - it is
  smallest at the true axis.
* A run on `--device cpu` gives the same volume to about 0.002 RSP.

## Choosing the settings: the lungs test scan

pct-recon 0.5.0 reproduced the macros on the lungs scan - and with them
their poor volume: the projections (radiograph-mlp) look clean, the
reconstruction was grainy and streaked, with a bright rim, and got worse
with every iteration. Three things were wrong, and the defaults now avoid
all three. Each was measured with the held-out check on a slab of the scan
(the middle 8 cm), and the solvers also on a **digital twin**: a volume of
the same anatomy taken as the truth, the WEPL of every real particle
replaced by its projection along that particle's path plus noise
(1.1 % of the WEPL + 0.5 mm), reconstructed, and compared voxel by voxel
with the truth.

**1. The grid was smaller than the patient.** The patient is about 42 cm
wide; the macro's grid, 150 voxels of 2 mm, holds a cylinder of 30 cm. Every
particle that crossed the part outside brought WEPL the grid could not
hold: sigma_P stayed at 25.6 mm, the edge of the cylinder turned bright,
and the misfit grew into streaks and grain. A grid of 250 x 160 x 250
voxels (50 cm across) with the field of all the trackers saw (32 cm
instead of 30) brings sigma_P to 9.8 mm and the noise in soft tissue after
7 iterations from 0.124 to 0.043 RSP.

**2. The rotation axis.** The held-out check over a slab, after 5
iterations of the DV sequence:

| `axis_x_cm` | -0.41 | 0 | 0.16 | 0.28 | 0.30 | 0.45 | 0.60 | 0.80 | 1.14 |
|---|---|---|---|---|---|---|---|---|---|
| held-out, mm | 15.7 | 8.9 | 7.3 | 7.0 | 7.0 | 8.1 | 10.0 | 13.0 | 18.0 |

The axis is at +0.28 cm, not at the -0.41 cm that radiograph-mlp (and
`RotatingMovie.C`) estimate from the sum of the projections and that the
macro run used: with the body wider than the field, that estimate is off.
Matching each projection with the mirrored one 180 degrees on gives
+0.16 cm.

**3. The solver amplifies what does not fit.** The DV sequence is
unconstrained least squares: with 36 angles, the misfit that is left
(noise, and the paths that are only most likely) grows into streaks along
the projection directions and into grain, and air gets negative RSP. On the
digital twin, RMS error against the truth in the body (soft tissue / lung /
bone), RSP:

| solver | iterations | body | soft tissue | lung | bone | air |
|---|---|---|---|---|---|---|
| DV sequence, 3 steps | 14 | 0.057 | 0.036 | 0.059 | 0.023 | 0.049 |
| DV sequence, 5 steps | 5 | 0.062 | 0.043 | 0.062 | 0.024 | 0.053 |
| DV sequence, 5 steps | 14 | 0.054 | 0.030 | 0.058 | 0.023 | 0.044 |
| DV sequence, 8 steps | 7 | 0.060 | 0.035 | 0.064 | 0.026 | 0.049 |
| OS-SART, RSP >= 0, no TV | 16 | 0.050 | 0.020 | 0.061 | 0.016 | 0.021 |
| OS-SART, RSP >= 0, TV 0.02 | 16 | 0.043 | 0.017 | 0.056 | 0.015 | 0.019 |
| **OS-SART, RSP >= 0, TV 0.05** | **16** | **0.040** | **0.018** | **0.053** | **0.018** | **0.019** |
| OS-SART, RSP >= 0, TV 0.10 | 16 | 0.039 | 0.022 | 0.052 | 0.025 | 0.020 |
| OS-SART, TV 0.05, relaxation 1.5 | 16 | 0.038 | 0.013 | 0.051 | 0.012 | 0.018 |
| OS-SART, TV 0.05 | 32 | 0.037 | 0.012 | 0.050 | 0.011 | 0.017 |
| OS-SART, TV 0.05, 18 subsets | 16 | 0.050 | 0.024 | 0.058 | 0.011 | 0.030 |
| OS-SART, TV 0.05, 36 subsets | 16 | 0.048 | 0.024 | 0.058 | 0.014 | 0.027 |

OS-SART with RSP >= 0 and total-variation steps of 0.05 is a quarter
closer to the truth than the best DV sequence (0.040 against 0.054 RSP),
a third closer than the DV sequence with the 5 iterations that suit the
real scan (0.062), and has less than half its error in air. Stronger total variation
starts to blur bone; 18 or 36 subsets (2 or 1 projections each) bias the
volume upwards (setting negative updates of a single angle to 0 adds
RSP). Relaxation 1.5 and more iterations converge further on the twin,
but on the real scan relaxation 1.5 is noisier (0.017 against 0.013 RSP)
and fits the held-out particles worse, so the defaults stay at relaxation
1 and 16 iterations.

On the real scan, full volume, central 30 cm:

| | noise in soft tissue, RSP | negative voxels | lung |
|---|---|---|---|
| 0.5.0: DV 5 x 7, 150³ grid, field 30 cm, axis 0 | 0.128 | 4.2 % | 0.25 |
| DV 5 x 5, 250 x 160 x 250 grid, field 32 cm, axis +0.28 cm | 0.029 | 4.8 % | 0.18 |
| OS-SART, TV 0.05, 16 iterations, the same grid and axis (`config/pct-recon.md`) | 0.012 | 0 | 0.16 |

The held-out check on the full scan is 7.7 mm for the DV sequence and
8.3 mm for OS-SART: on real data an unconstrained solution fits the
particles a little better by giving air and lung negative RSP, which makes
up for paths that are not where the MLP puts them (the slab of `hull = 0`).
That the held-out WEPL error stays at 7 - 8 mm, against 2.7 mm on the twin,
says that what limits the volume now is the path model, not the solver.

For the DV sequence of the macros, the best settings on this scan are the
grid, field and axis above with 5 steps and 5 iterations: the held-out
check does not improve after iteration 5, while the noise keeps growing.

### Checked against the source CT

The CT the lungs scan was simulated from - a chest CT of 512 x 512 pixels
of 0.82 mm and 2.5 mm slices, whose 42 cm field cuts off the sides of the
body - came after the settings above were chosen. Registered with the
volume (cross-correlation over the 48 ways of swapping and mirroring the
axes, then shifts and small rotations), it confirms
`patient_axes = ["L", "S", "P"]`, and its middle, which the simulation
turns about, lies on the rotation axis of `config/pct-recon.md` to 0.2 mm.

**The data.** The CT's RSP through the table of the default curve, summed
along straight lines, against the radiographs radiograph-mlp makes of the
scan (0 and 90 degrees, after a fit of scale and shift): the WEPL of the
ntuple is the CT's to 0.5 %, a median difference of +0.1 and -0.04 cm. So
the default `hu_to_rsp` is the conversion the scan was simulated with, and
the WEPL holds no WET of the tracker fibres.

**The geometry.** Two settings of the lungs configuration were wrong and
are corrected:

* `simulation = true` took 0.5 cm of fibre WET off every WEPL, which has
  none: 4 % of the WEPL through the lungs, 2 % through the body.
* `fiber_width_cm` was 0.101, the fibres of the real trackers; those of
  the simulation are 1.000 mm apart (`FiberPlane.cc` of the TOPAS model).
  With 0.101 the radiographs and the volume are 1 % larger than the CT and
  the RSP 1 % lower.

The tracker offsets of `Geometry.txt` belong to the data, although the
TOPAS model of the trackers has none: without them the held-out check is
17.6 mm instead of 8.3, and the volume lies 3.7 mm off the axis. With the
two corrections the held-out check is 8.2 mm; the settings above were
chosen before them.

**The volume.** Median RSP in uniform regions of the CT at least 1 cm
inside the skin and within 12 cm of the axis, iteration 16, as a fraction
of the CT's RSP, and the HU written with the default curve:

| | CT | before | corrected | digital twin |
|---|---|---|---|---|
| lung | -888 HU, RSP 0.118 | 0.70, -927 HU | 0.78, -917 HU | 0.73, -924 HU |
| adipose tissue | -106 HU, RSP 0.897 | 0.93, -170 HU | 0.95, -154 HU | 0.96, -140 HU |
| soft tissue | 61 HU, RSP 1.055 | 0.91, -40 HU | 0.93, -22 HU | 0.95, -1 HU |
| 120 - 500 HU (contrast, spongy bone) | 262 HU, RSP 1.156 | 0.94, 120 HU | 0.95, 152 HU | 0.97, 191 HU |

The digital twin is the reconstruction of WEPL projected through the CT
itself, plus noise: data with no error of geometry or physics. It is low
as well, and it puts as much WEPL into the air around the patient as the
real scan - about 5 700 cm³ of water, against 23 400 in the CT. Most of
the deficit is therefore what this scan does to the solver: a patient
wider than the 32 cm field, 36 angles, and 16 iterations of OS-SART that
have not converged. The 2 % between the corrected volume and the twin in
the body are in the real data - the held-out check is 8.2 mm on them and
3.5 mm on the twin - most likely the path model; in the lung the corrected
volume is above the twin. The HU of the volume are low by as much: soft
tissue at about -20 HU where the CT has 60.
