# pct-recon

Reconstructs a proton CT volume from the list of measured particles and
writes it as DICOM:

| input | output |
|---|---|
| the particles of a scan of a turning object: a ROOT file (`*.root`) as WEPLator writes it, one entry per particle with its beam energy, its hits in the two trackers, its water-equivalent path length (WEPL) and its time (the angle step) | the **relative stopping power** (RSP, water = 1) of every voxel as **DICOM CT Image series** (SOP class 1.2.840.10008.5.1.4.1.1.2), one series per step of every iteration of the solver |

It runs the three steps of the ROOT macros of the reconstruction one after
the other, in one command:

| step | macro | what it does |
|---|---|---|
| 1. Filter | `Filter.C` | the entry and exit point of every particle on the slab of water it is taken to cross, its most likely position at the rotation axis, and the statistical cuts - every projection (angle bin) on its own |
| 2. MLP steps | `Save_MLP_steps.C` | the most likely path (MLP) of every particle through the object, one point per `[mlp] step_cm`, turned into the frame of the object |
| 3. DV sequence | `DV_Sequence.C`, `DV_Optimize.C` (with `VoxelChord.C`, `Read_MLP_steps.C`, `GetVoxels.C`) | the voxels each path crosses and its length in them, and the iterative least-squares solution for the RSP that explains the WEPL of all particles |

The projections of step 3 - hundreds of millions of paths walked through
the grid, forward and back, tens of times - run on the **graphics card**
by default, through wgpu (Direct3D 12 or Vulkan on Windows, Vulkan on
Linux, Metal on macOS: no CUDA or other vendor SDK, only the graphics
driver), or on **all processors**. ROOT does not have to be installed.

## Running it

```text
pct-recon scan.root                       # -> scan\RSP_it01_step1\ ... next to the input
pct-recon scan.root -o out                # -> out\scan\RSP_it01_step1\ ...
pct-recon scan.root --device cpu          # on the processors instead of the graphics card
pct-recon scan.root --steps 5 --iterations 7
pct-recon scan.root --last-step-only      # one series per iteration
pct-recon -c lungs.md scan.root           # explicit configuration file
pct-recon --init-config                   # write the commented pct-recon.md
```

| option | |
|---|---|
| `-o, --out-dir <DIR>` | output folder (default: next to the first input); the series go into a folder inside it named after the first input |
| `--device <gpu\|cpu>` | where the projections run; overrides `reconstruction.device` (default `gpu`) |
| `--geometry <FILE>` | beam and trackers from a `Geometry.md`, or a `Geometry.txt` of the macros, instead of the `[tracker]` section |
| `--steps <N>` | directions per iteration (`nSteps`); overrides `reconstruction.steps` |
| `--iterations <N>` | iterations (`nIt`); overrides `reconstruction.iterations` |
| `--blocks <N>` | blocks the particles are dealt into; overrides `mlp.blocks` |
| `--last-step-only` | one series per iteration instead of one per step (`output.every_step = false`) |
| `--threads <N>` | threads on the processors; `0` = all but two; overrides `reconstruction.threads` |
| `-c, --config <FILE>` | configuration file ([below](#configuration)) |
| `-f, --force` | replace the series of an earlier run (otherwise the run stops before it starts) |
| `--init-config [FILE]` | write the commented default configuration (default `pct-recon.md`) and exit |

Several input files are one scan: their particles make one volume, named
after the first file. The exit status is 0 when the series were written, 1
otherwise. In the snap the command is `proton-dicom-package.pct-recon`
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

### 3. DV sequence

The voxel grid, `[reconstruction] voxels` of `voxel_size_cm`, is centred on
the rotation axis in x and z and on `centre_y_cm` in y; x runs across the
beam at angle 0, y up, z along the beam at angle 0. The voxels that are
solved are those of the largest cylinder about the y axis that fits into
the grid (`region = "cylinder"`, the macros' `hull = -1`), or all of them
(`"all"`, `hull = -2`).

Every path is walked through the grid as in `VoxelChord.C`: the voxels it
crosses and the length of the path in each (the chord). A path that leaves
the grid at the top or the bottom is dropped: the WEPL it collected there
is not in the volume.

With `uni` = 1 / width of the grid, the residual of a particle is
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
  system of every iteration, the volume itself - stays on the processors.
* A back projection adds the contributions of many paths in the same voxel
  in whatever order they arrive. Both on the card and on the processors
  every contribution is rounded to a fixed-point number first (a 64-bit
  integer of a power-of-two scale), and integers add up to the same sum in
  any order: **the volume does not change with the number of threads or
  with the card's scheduling, not in the last bit**.
* The card walks the paths in single precision, with the same operations
  as the processors, and sums a path's projection in single precision; the
  processors sum in double precision. A projection agrees to about 1e-5;
  the volumes of the test scan below, after 7 iterations, to 0.002 RSP at
  most (RMS 0.0002) - two stored pixel values.

On the test scan below (268 million particles, 8 blocks of 30 million, 150³
voxels, 5 steps x 7 iterations, an NVIDIA GeForce RTX 4070 through Vulkan
and 32 processors) the run takes:

| | GPU | CPU (30 threads) |
|---|---|---|
| Filter | 14 s | 14 s |
| MLP steps, per block | 6 - 11 s | 6 - 11 s |
| DV sequence, per block (80 walks of 30 million paths through the grid) | 35 s | 4 - 6 min |
| the whole run, with 35 DICOM series | 6.1 min | 42 min |

Memory: the particles that the Filter step traced are kept at 44 bytes
each until the last block (11 GB for the test scan; 62 bytes, 15 GB, while
the cuts run); a
block adds its paths (140 bytes each) and the solver's directions (8 bytes
per path and direction). The test scan needs about 19 GB in all.

## What is written

The series go into a folder named after the first input, inside `-o` or
next to the input; each series into a folder of its own:

```text
out\WEPLator_10deg_rotation\
    RSP_it01_step1\RSP_it01_step1_0001.dcm ... RSP_it01_step1_0150.dcm
    RSP_it01_step2\...
    ...
    RSP_it07_step5\...                 the result: iteration 7, all 5 steps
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
* signed 16-bit pixels, `RSP = pixel x rescale_slope` (`output = "rsp"`), or
  `1000 x (RSP - 1)` with the Rescale tags of Hounsfield units
  (`output = "hu"`); the slope is raised when the volume would not fit.

A run that would replace series of an earlier run stops before it starts,
unless `--force`; then the old slice files of each series go when the new
one is written.

The report ends with the list of series written: iteration, step, folder,
series number and the range of the RSP.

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
| `[reconstruction]` | voxel grid, steps, iterations, weighting, solved region, report slices, device, threads |
| `[output]` | one series per step, or per iteration |
| `[volume]` | the CT series: slicing, orientation, RSP or HU, rescale, window, patient position, series number and description (as prad-rti-gen's `[volume]`) |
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
150³ voxels of 2 mm, 7 iterations. With `config/pct-recon.md` (the same
grid, 5 steps and 7 iterations):

* the same anatomy, the same orientation and the same artefacts at the edge
  of the solved cylinder (the body is wider than the grid);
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

* Open `RSP_it07_step5` (the last iteration) in a DICOM viewer: is the
  patient the right way up and round? Heart on the left, spine at the back
  - if not, `[volume] patient_axes`.
* Water should come out at RSP 1.0, air near 0, lung around 0.2 - 0.3,
  bone 1.5 - 1.8.
* The report: `sigma_P` should fall over the first iterations and then
  level off; `RMS dV` should fall. Many particles "outside the field at the
  axis" mean that the field (or the grid) is smaller than the object;
  their WEPL then cannot be explained inside the grid and the residuals
  stay large.
* A run on `--device cpu` gives the same volume to about 0.002 RSP.
