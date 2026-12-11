# radiograph-mlp

Reconstructs proton radiographs from the list of measured particles and
writes them as DICOM:

| input | output |
|---|---|
| the particles of a scan: a ROOT file (`*.root`) as WEPLator writes it, one entry per particle with its beam energy, its hits in the two trackers and its water-equivalent path length | one **RT Image** file (SOP class 1.2.840.10008.5.1.4.1.1.481.1) with the water-equivalent thickness (WET) per pixel - or, for an object that turns during the scan, **one per angle** ([projections](#projections)); on request **PNG** pictures and the images as ROOT scan text |

Every particle is put into the image where its **most likely path** (MLP)
between the trackers crosses the image plane; a pixel is the mean WEPL of
its particles. It is a port of the ROOT macros `Radiograph_MLP.C` (one
radiograph) and `RotatingMovie.C` (one per angle), with `EntryExit.C`,
`MLI.C`, `MLP_plane.C`, `SigmaMatrix.C`, `Statistical_Cuts.C` and
`EnergyLayers.C`: the same particles in, the same images out
([below](#compared-with-the-macros)). ROOT does not have to be installed,
and the work is spread over the processors.

`radiograph-mlp` does in one step what the macro and
[`prad-rti-gen`](prad-rti-gen.md) do in two (macro → `RG_Output.txt` →
RT Image); the RT Image is the same kind of object.

## Running it

```text
radiograph-mlp WEPLator.root                      # -> WEPLator.dcm next to the input
radiograph-mlp WEPLator.root --png                # ... and WEPLator.png
radiograph-mlp WEPLator.root --geometry Geometry.md    # beam and trackers from that file
radiograph-mlp scan.root --angle-step 10 --deg-per-time 10 --png
                                                  # 36 projections -> scan\scan_a000.dcm ... scan_a350.dcm
radiograph-mlp scans\*.root -o dicom              # one radiograph per file -> folder "dicom"
radiograph-mlp lungs_175mev.root lungs_190mev.root --merge lungs   # all particles in one image, lungs.dcm
radiograph-mlp WEPLator.root --time 3             # only time step 3 -> WEPLator_t3.dcm
radiograph-mlp WEPLator.root --png --no-dicom     # only the picture
radiograph-mlp -c lungs.md WEPLator.root          # explicit configuration file
radiograph-mlp --init-config                      # write the commented radiograph-mlp.md
radiograph-mlp --convert-geometry Geometry.txt    # the macros' Geometry.txt -> Geometry.md
```

| option | |
|---|---|
| `-o, --out-dir <DIR>` | output folder (default: next to each input file); projections go into a folder of their own inside it, named after the input |
| `--png` | also write PNG pictures: the image with axes in cm and a grey scale ([below](#the-picture)) |
| `--txt` | also write each image as ROOT scan text, the `RG_Output.txt` of the macro |
| `--no-dicom` | do not write the RT Images (with `--png` and/or `--txt`) |
| `--merge <NAME>` | put the particles of all input files into one image `NAME.dcm` (or one set of projections, folder `NAME`) - for a scan with several beam energies, each in a file of its own |
| `--geometry <FILE>` | take beam and trackers from a `Geometry.md`, or a `Geometry.txt` of the macros, instead of the `[tracker]` section |
| `--columns <N>`, `--rows <N>`, `--pixel-size <CM>` | the image; override `reconstruction.columns`, `rows`, `pixel_size_cm` |
| `--plane <CM>`, `--object-centre <CM>` | z of the image plane and of the middle of the object; override `reconstruction.plane_cm`, `object_centre_cm` |
| `--time <T>` | use only the particles with this value of the time column; may be given several times |
| `--angle-step <DEG>` | one radiograph per angle bin of `DEG` degrees; `0` = one radiograph of all particles; overrides `projections.step_deg` |
| `--deg-per-time <DEG>`, `--start-angle <DEG>` | angle = time × `deg-per-time` − `start-angle`; override `projections.deg_per_time`, `start_deg` |
| `--sigma-cut <SIGMA>`, `--cut-cell-size <CM>` | the statistical cuts; override `cuts.sigma` (0 = none) and `cuts.cell_size_cm` |
| `--energy-layers <true\|false>` | choose the beam energies per cell; overrides `cuts.energy_layers` |
| `--chi2-max <CHI2>` | largest chi2 of a particle that is used; overrides `cuts.chi2_max` |
| `--dither` | spread each hit over its tracker channel (`reconstruction.dither`) |
| `--threads <N>` | number of threads; `0` = all processors but two; overrides `reconstruction.threads` (default `0`) |
| `-c, --config <FILE>` | configuration file, Markdown (`.md`) or TOML ([below](#configuration)) |
| `-f, --force` | overwrite existing output files (otherwise the input is skipped) |
| `--init-config [FILE]` | write the commented default configuration (Markdown, default `radiograph-mlp.md`) and exit |
| `--convert-geometry <FILE>` | convert a `Geometry.txt` of the macros into a `Geometry.md` (next to it, or in `--out-dir`) and exit |
| `-V, --version`, `-h, --help` | |

* A folder as input means every `*.root` file in it. Wildcards (`*`, `?`)
  work in `cmd.exe` too. Files are processed in natural order.
* Each input file becomes one radiograph, named after the file; with
  selected time steps the name ends in `_t<T>`, so that the radiographs of
  several time steps of one file do not overwrite each other. `--merge`
  makes one radiograph of all files. With projections each file becomes a
  folder of radiographs, one per angle ([below](#projections)).
* Everything written in one run shares one Study and Frame of Reference
  UID. Single radiographs are one series with consecutive Instance Numbers;
  the projections of a file are a series of their own.
* A radiograph that would be empty - no particle left for the image - is
  reported as failed, with the reasons the particles were dropped for,
  instead of being written: the geometry, the time step or the cuts do not
  fit the file. Of projections, the empty angles are left out and named in
  the report; only when all are empty does the file fail.
* The exit status is 0 when every input was written, 1 otherwise.
* In the snap the command is `rust-dicom-station-pct-package.radiograph-mlp`
  ([snap.md](snap.md)).

## Input

A ROOT file with a `TNtuple`, by default called `ntuple`, with one entry per
particle:

| column | default name | |
|---|---|---|
| beam energy | `E0` | kinetic energy at the nozzle, MeV |
| upstream hit | `Xmu`, `Ymu` | channel numbers of the tracker in front of the object |
| downstream hit | `Xmd`, `Ymd` | channel numbers of the tracker behind it |
| WEPL | `wepl` | water-equivalent path length of the particle, cm (`wepl_e` is the other one WEPLator writes; choose with `input.wepl_column`) |
| chi2 | `chi2` | quality of the range measurement |
| time | `t` | time or angle step; only read when time steps are selected or projections made |

* The file is read directly, in blocks, by all threads at once; of each
  particle that lands in the image six numbers and its angle are kept -
  about 45 bytes per particle at the peak. A scan of 268 million particles
  (3.1 GB) needs about 12 GB of memory.
* Supported are files as ROOT 6 writes them by default: a `TNtuple`
  (`Float_t` columns), compressed with zlib or not at all. A file
  compressed with LZ4, ZSTD or LZMA is refused with a message that says
  so; `hadd -f101 new.root old.root` rewrites it with zlib.
* A beam energy outside the range table (above 0, up to 330 MeV) in a
  particle that is used fails the file: it is not the kind of file this
  configuration describes.

### Beam and trackers

The geometry is the `[tracker]` section of the configuration - or a
geometry file of its own: a `Geometry.md`, or the `Geometry.txt` of the
macros, given with `--geometry` or named in the configuration
(`tracker.geometry_file`, relative to the configuration file). Its numbers
replace those of the `[tracker]` section.

A `Geometry.md` is a Markdown table under the heading `## [tracker]`, one
row per number, like the rest of the configuration ([below](#configuration));
`--convert-geometry Geometry.txt` writes one from the eleven lines of
`value unit` of a `Geometry.txt`:

| line of Geometry.txt | key in `[tracker]` | |
|---|---|---|
| 1, 2 | `source_distance_x_cm`, `source_distance_y_cm` | distance of the virtual source of the horizontal and of the vertical scanning magnet from the isocentre |
| 3, 4 | `upstream_z_cm`, `downstream_z_cm` | z of the two trackers; z runs along the beam, 0 at the isocentre |
| 5, 6 | `upstream_xy_gap_cm`, `downstream_xy_gap_cm` | z of the y layer minus z of the x layer of each tracker |
| 7, 8 | `upstream_offset_cm` | position `[x, y]` of the centre of the upstream tracker |
| 9, 10 | `downstream_offset_cm` | the same for the downstream tracker |
| 11 | `fiber_width_cm` | width of a fibre; a channel is half a fibre |

A hit is at `(channel − (channels − 1) / 2) × fiber_width / 2 + offset`,
with `tracker.channels` = 768. All in cm; the unit factors of a
Geometry.txt are applied in the conversion.

**The geometry decides where the particles land.** A wrong offset moves or
smears the image and it still looks like a radiograph: check the numbers
against the set-up of the scan, and the result against something known.

## How the image is made

1. **Plain cuts.** Dropped are particles with a chi2 above `cuts.chi2_max`
   (or not a number), of another time step than the selected ones, at an
   angle no projection covers, and - if `cuts.wepl_range_cm` is set - with
   a WEPL outside it.
2. **Path.** The object is not known, so it is taken as a slab of water as
   thick as the particle's WEPL, centred on `reconstruction.object_centre_cm`.
   The particle enters the slab on the line from the beam source through
   its upstream hit, leaves it where the scattering in the slab and the
   downstream hit make it most likely, and in between follows the most
   likely path of multiple Coulomb scattering (Penfold's formalism, with
   the particle slowing down as the range table says). It is put where that
   path crosses the plane `reconstruction.plane_cm`. A particle with less
   than 0.1 cm of WEPL goes straight from hit to hit. Dropped are particles
   whose WEPL is not below their range, and those that end up outside the
   image.
3. **Statistical cuts** (`cuts.sigma`, 3). The image is divided into cells
   of `cuts.cell_size_cm`. In each cell, mean and standard deviation of the
   deflection (downstream minus upstream hit, x and y) and of the WEPL are
   estimated iteratively, and the particles more than `sigma` standard
   deviations off in any of the three are dropped: nuclear interactions and
   large-angle scatters.
4. **Energy layers** (`cuts.energy_layers`). For scans with several beam
   energies: in each cell only those energies are used whose particles stop
   in the range detector with a residual range between
   `cuts.min_residual_range_cm` and `cuts.max_residual_range_cm`; the lowest
   energy of the scan is also used with more. The WEPL of a cell is taken
   from the lowest energy that gets through it and has at least
   `cuts.min_events` particles there - a cell without such an energy is
   dropped. The statistical cuts are applied within each energy first and
   to the chosen particles of all energies afterwards. With a single energy
   this step drops the cells that are too thick for it or too sparsely hit.
5. **Image.** A pixel is the mean WEPL of the particles left in it. A pixel
   without particles gets `image.empty_value_cm` (0).

With projections, steps 3 to 5 are done for each angle on its own: a
projection is cut by its own particles only.

The report of a run counts what each step dropped.

### Dither

A hit is known to half a fibre. With `reconstruction.dither` each hit is
spread evenly over its channel instead of being put in the middle, which
takes the stripes out of an image whose pixels are not a multiple of the
channel pitch. The random numbers depend only on `dither_seed` and on the
position of the particle in the file: the same input gives the same image,
on any number of threads.

## Projections

For a scan in which the object turns - a proton CT, with the time column
counting the angle steps - `radiograph-mlp` makes one radiograph per angle,
as `RotatingMovie.C` does. It is switched on by a step:

```text
radiograph-mlp WEPLator_10deg_rotation.root --angle-step 10 --deg-per-time 10 --png
```

or by `[projections] step_deg` in the configuration.

* The angle of a particle is `time × deg_per_time − start_deg`, brought
  into 0 to 360 degrees; the particles are sorted into bins of `step_deg`
  degrees from 0. A step that does not divide 360 leaves the rest of the
  turn out (7 degrees: 51 bins up to 357; the particles above are dropped
  and counted). Time steps a whole turn apart are the same angle.
* Each bin with particles becomes a radiograph of its own, with the cuts
  done on its particles only. Bins without particles are not written; the
  report says how many there are.
* The radiographs of a file go into a folder named after the file, with the
  angle at the start of the bin in their names: `scan\scan_a000.dcm`,
  `scan_a010.dcm`, …, `scan_a002.5.dcm` for steps that are not whole
  degrees. `--force` removes the projections of an earlier run first, so
  that a set made with another step does not keep stray angles; other files
  in the folder stay.
* The RT Images of a file are one series (Series Number
  `study.series_number`, counting up for the next file), with the
  Instance Number counting the bins from 1 at 0 degrees. The angle goes
  into **Patient Support Angle** - added to `geometry.patient_support_angle_deg`
  - as `projections.dicom_angle` says: `"patient_support"` (a turn about the
  vertical axis, as of an upright patient on a turning seat, the default),
  `"gantry"`, or `"none"`. RT Image Label starts with the angle
  (`a090 scan…`), and Derivation Description says how it was computed.
  **The tool does not know which way the object turned**: check the sign
  against a known projection, and turn it round with a negative
  `deg_per_time` if needed.
* The pictures of all projections of a file share one grey scale (the
  smallest and largest WET of all of them, or `png.window_cm`), so that they
  can be compared and played as a film.
* The work is spread differently: the file is read and the paths traced on
  all threads, then the projections are cut and written in parallel, one
  per thread.

### The rotation axis

The report ends with where the rotation axis is, as `RotatingMovie.C`
estimates it: the radiographs of all projections are added; every part of
the object goes round the axis, so in each image row the x that halves the
summed WET is the axis. The estimate is the mean over the rows
`projections.axis_rows` (`[first, last]`, counted from the bottom; `[]` =
every row with particles), with the spread of the single rows:

```text
rotation axis at x = -0.4067 cm: mean over 201 rows, single rows -0.4644..-0.3204 cm
```

It is meaningful for a full turn in even steps. Unlike the macro, a row
without any WET is left out instead of counting as the left edge of the
image. [pct-recon](pct-recon.md) takes it as `[angles] axis_x_cm` for the
proton CT of the same scan.

## What is written

### The RT Image

* Pixels: 16-bit unsigned, MONOCHROME2, Explicit VR Little Endian, with
  `WET [output_unit] = pixel × RescaleSlope + RescaleIntercept`
  (intercept 0). With the defaults that is WET in mm with 0.01 mm steps.
* Image Plane Pixel Spacing is the pixel size of the reconstruction; the
  image is centred on the beam axis unless `image.rt_image_position_mm`
  says otherwise. Column = x, and the highest y is the top row (change
  with `image.x_axis_right`, `image.y_axis_up`).
* Rescale Type is `WEPL_MM` (or `WEPL_CM`), as in the RT Images of
  `prad-rti-gen`: the same quantity, whichever tool wrote it. Set
  `image.rescale_type` for another name.
* RT Image Label is the output name (at most 16 characters; for a
  projection the angle first); Derivation Description names the source
  file, how many of the particles in the image were used, the image plane,
  the pixel grid and, for a projection, its angle. Manufacturer's Model
  Name is `radiograph-mlp`, Software Versions the version of the package.
* SAD, SID and the angles come from `[geometry]` (for projections plus the
  projection angle, see above), patient and study from `[patient]` and
  `[study]`, exactly as in `prad-rti-gen`.

### The picture

`--png` writes an 8-bit greyscale PNG: the image with x and y axes in cm
(origin on the beam axis, y up), a title, and a grey scale labelled
`WET, cm`.

* Black and white are the smallest and the largest WET of the pixels that
  have particles (of all projections of a file), or `png.window_cm = [low,
  high]`. Pixels without particles are black.
* With `png.fill_holes` (the default) a pixel without particles that is
  surrounded by eight pixels with particles is shown as their mean. That is
  for the eye only: the RT Image and the scan text keep the empty value
  there, and the report says how many pixels were filled in.
* `png.title` is the title (default: the output name; for projections the
  angle is added to a title of your own), `png.scale` the number of screen
  pixels per image pixel (default: as many as make the image about 800
  wide).

The picture is for looking at. Measure on the RT Image.

### The scan text

`--txt` writes the image as `Radiograph_MLP.C` did (`RG_Output.txt`): a
ROOT `TTree::Scan` of `x:y:WEPL` with the pixel indices and the WEPL in cm,
which `prad-rti-gen` and the plotting scripts of the macros read - for
projections too (`RotatingMovie.C` wrote plain `x y WEPL` lines instead).

## Threads

Reading and unpacking the file, tracing the particles, the statistics of
the cut cells and - with projections - the projections themselves all run
in parallel. By default the tool uses all processors but two, so that the
computer stays usable during a long scan; `reconstruction.threads` or
`--threads` set the number. The images do not depend on the number of
threads - not in the last digit: the particles are always taken in the
order of the file.

For orientation, on a workstation with 32 threads:

| file | radiograph-mlp | the macro, compiled |
|---|---|---|
| 9.5 million particles (110 MB), one radiograph | 0.8 s (3.4 s on one thread) | about 20 s |
| 268 million particles (3.1 GB), 36 projections | 12.6 s, 12 GB of memory | 7 min 10 s (`RotatingMovie.C`) |

## Compared with the macros

`radiograph-mlp` was checked against `Radiograph_MLP.C` and
`RotatingMovie.C`, run in ROOT on the same files with the same
`Geometry.txt` and parameters. The same pixels are filled, and the values
agree to the digits the macros print, except where single particles sit
within a few millionths of a centimetre of a pixel edge or of a cut. Those
fall differently because the macros keep some numbers in single precision
(`RotatingMovie.C` more of them: the hit positions, the energy, the entry
and exit points, the pixel and cell grid) and read range and energy from
tables with steps of 0.001 cm and 0.01 MeV, where this tool calculates in
double precision and interpolates.

* One radiograph of 9.5 million particles: 359 of 128,635 pixels differ by
  more than 0.01 mm.
* 36 projections of 268 million particles: 4,030 of 3.66 million pixels
  differ by more than 0.01 cm (0.11 %). With the macro's single precision
  and tables imitated, 28 differ at all (20 by more than 0.01 cm) - what is
  left is particles a hair's breadth from a cell edge. The rotation axis is
  the same: −0.4067 cm.

Tests of the package repeat both comparisons on small files written by ROOT
(`crates/radiograph-mlp/tests/data`), where the results agree to the
printed digits.

The arguments of the macros and where they are here:

| `Radiograph_MLP(...)` / `RotatingMovie(...)` | here |
|---|---|
| `nVoxelsX`, `nVoxelsY`, `pixel_size` | `reconstruction.columns`, `rows`, `pixel_size_cm` |
| `plane`, `shift` / `zaxis` | `reconstruction.plane_cm`, `object_centre_cm` (`RotatingMovie` uses `zaxis` for both) |
| `sigma_cut`, `cut_pixel_size` | `cuts.sigma`, `cuts.cell_size_cm` |
| `EL` (and the 2 cm, 11 cm - 10.5 in `RotatingMovie` - and 10 particles written into the call of `EnergyLayers`) | `cuts.energy_layers`, `min_residual_range_cm`, `max_residual_range_cm`, `min_events` |
| `Time_number` | `reconstruction.time` / `--time`; empty = all particles |
| `A_step`, `aV`, `startAngle` | `projections.step_deg`, `deg_per_time` (the macro's `0`, "the angle itself", is `1` here), `start_deg` |
| `y_low_avrg_lim`, `y_high_avrg_lim` | `projections.axis_rows` |
| `dither` | `reconstruction.dither` |
| the `chi2 > 10` in the loop | `cuts.chi2_max` |
| the `0.5` cm taken off the range of the beam | `beam.upstream_range_loss_cm` |
| `Usr_Wepl`, `wlow`, `whigh`, `exp` | `png.window_cm` (they only set the colours of the plot) |
| `Geometry.txt` | `[tracker]`, a `Geometry.md`, or `--geometry Geometry.txt` |
| `WEPLator.root` in the working folder | the input files |

Deliberately different:

* **The edge of the image.** The macros convert positions to pixel indices
  by cutting off the decimals, which counts the strip one pixel wide left
  of and below the image as its first column and row. Here a particle
  outside the image is outside. `RotatingMovie.C` also passes particles
  outside the image on to the cuts (where `EnergyLayers.C` then reads
  outside its arrays); here they are dropped first, as in
  `Radiograph_MLP.C`.
* **The rim of the cut cells.** When the image is not a whole number of cut
  cells wide (40 cm in cells of 0.15 cm), the macros drop the particles of
  the leftover rim on two sides and add them to the outermost cell on the
  other two. Here the rim has cells of its own, with the same cell edges
  everywhere else.
* **The lowest energy.** The exception for the lowest beam energy goes to
  the lowest energy; in the macros it goes to the right one only when the
  energies come in ascending or descending order in the file.
* **Particles with next to no WEPL** are put where the straight line
  between their hits crosses the image plane; `Radiograph_MLP.C` takes that
  line at the object centre. The same point unless the two planes differ.
* **A WEPL at or beyond the range**, an energy outside the range table and
  values that are not numbers are refused instead of being read from
  beyond the ends of a table.
* **Hits above 229.9 MeV.** `RotatingMovie.C` takes the hits of particles
  with `E0 > 229.9` MeV for positions in cm instead of channel numbers - a
  rule for one particular set of files that would turn the channels of the
  300 MeV scans here into nonsense. Not ported: hits are channel numbers.
* **The rotation axis** leaves out rows without WET (see above).

Not ported: the hull of a previous reconstruction (`hull = 1`, which needs
`Hull.root`; with it `RotatingMovie.C` also uses `xaxis`) and the measured
fibre positions (`FP = 1` and `2`, which need `SF.root` and `TD.root`). The
tool does what the macros do with `hull = 0` and `FP = 0`.

## Configuration

The configuration is a **Markdown** file: a document to read, whose values
are in tables. `radiograph-mlp --init-config` writes the complete one, with
every key, its default and what it means; a file of your own only needs the
rows it changes.

```markdown
## [projections]

| key | value | meaning |
|---|---|---|
| `step_deg` | 10.0 | one radiograph per 10 degrees |
| `deg_per_time` | 10.0 | the time column counts 10-degree steps |
```

* A heading with a section name in brackets, such as `## [tracker]`,
  starts that section; the tables under it belong to it. Other headings
  do not change the section.
* Only tables with a `key` and a `value` column are read, and of them only
  these two columns: a `meaning` column, text between the tables and
  fenced code blocks are for the reader.
* Values are written as in TOML: numbers (`0.1`, `-29.0`), `true` /
  `false`, text in quotes (`"ntuple"`, `""` for none), lists in brackets
  (`[0.0, 0.5]`, `[]` for none). A key or a value may be written as code
  (`` `0.1` ``). A `|` inside a value is written `\|`.
* An unknown key or section is an error, and so is a key given twice, so a
  typo does not pass silently. Errors name the line.
* A TOML file (`.toml`, as written by version 0.3) is read as well; the
  extension decides.

Without `--config` the tool looks for `radiograph-mlp.md`,
`config/radiograph-mlp.md`, `radiograph-mlp.toml` and
`config/radiograph-mlp.toml` in the current folder, then next to the
executable; without any, the built-in defaults apply. A `config` folder
next to the data, with `radiograph-mlp.md` and the `Geometry.md` it names,
keeps the settings of a set of scans together. Options on the command line
override the file. All lengths are in cm and all energies in MeV, except
the DICOM keys that say `mm`.

| key | default | meaning |
|---|---|---|
| `input.ntuple` | `"ntuple"` | name of the `TNtuple` in the ROOT file |
| `input.energy_column`, `upstream_x_column`, `upstream_y_column`, `downstream_x_column`, `downstream_y_column`, `wepl_column`, `chi2_column`, `time_column` | `E0`, `Xmu`, `Ymu`, `Xmd`, `Ymd`, `wepl`, `chi2`, `t` | column names |
| `tracker.geometry_file` | `""` | a `Geometry.md` or `Geometry.txt` whose numbers replace those of `[tracker]`, relative to the configuration file |
| `tracker.source_distance_x_cm`, `source_distance_y_cm` | `660`, `730` | virtual source of the x and of the y scanning magnet |
| `tracker.upstream_z_cm`, `downstream_z_cm` | `-29`, `29` | z of the trackers |
| `tracker.upstream_xy_gap_cm`, `downstream_xy_gap_cm` | `-0.8`, `-0.2` | z of the y layer minus z of the x layer |
| `tracker.upstream_offset_cm`, `downstream_offset_cm` | `[0, 0]` | position `[x, y]` of the tracker centres |
| `tracker.fiber_width_cm`, `channels` | `0.101`, `768` | fibre width and number of channels (half fibres) |
| `beam.rest_energy_mev` | `938.272` | rest energy of the particle (protons) |
| `beam.upstream_range_loss_cm` | `0.5` | range lost between the nozzle and the object, cm of water |
| `reconstruction.columns`, `rows`, `pixel_size_cm` | `400`, `400`, `0.1` | the image, centred on the beam axis |
| `reconstruction.plane_cm` | `0.0` | z of the image plane |
| `reconstruction.object_centre_cm` | `0.0` | z of the middle of the object |
| `reconstruction.time` | `[]` | time steps to use; `[]` = all particles |
| `reconstruction.dither`, `dither_seed` | `false`, `1` | spread hits over their channel |
| `reconstruction.threads` | `0` | threads; `0` = all processors but two |
| `projections.step_deg` | `0.0` | width of an angle bin; `0` = one radiograph of all particles |
| `projections.deg_per_time`, `start_deg` | `1.0`, `0.0` | angle = time × `deg_per_time` − `start_deg`; `deg_per_time` is not 0, negative turns the other way |
| `projections.axis_rows` | `[]` | `[first, last]` row (from the bottom) of the rotation-axis estimate; `[]` = all rows with particles |
| `projections.dicom_angle` | `"patient_support"` | the DICOM angle that gets the projection angle: `"patient_support"`, `"gantry"` or `"none"` |
| `cuts.chi2_max` | `10.0` | largest chi2 that is used |
| `cuts.wepl_range_cm` | `[]` | `[low, high]`: only particles with a WEPL strictly inside; `[]` = no cut |
| `cuts.sigma` | `3.0` | statistical cut in standard deviations; `0` = none |
| `cuts.cell_size_cm` | `0.15` | size of the cells of the cuts |
| `cuts.energy_layers` | `true` | choose the beam energies per cell |
| `cuts.min_residual_range_cm`, `max_residual_range_cm` | `2.0`, `11.0` | residual range an energy has to have in a cell (`RotatingMovie.C` uses 10.5) |
| `cuts.min_events` | `10` | particles an energy needs in a cell to decide its WEPL |
| `image.output_unit` | `"mm"` | unit of the WET stored in DICOM |
| `image.rescale_slope` | `0.01` | WET per stored pixel value; raised (next power of ten, with a warning) if the maximum would not fit 16 bits |
| `image.rescale_type` | `""` → `WEPL_MM` | Rescale Type (0028,1054) |
| `image.empty_value_cm` | `0.0` | WET of the pixels without particles; a finite number (a 16-bit pixel cannot hold NaN) |
| `image.y_axis_up`, `x_axis_right` | `true`, `true` | orientation of the DICOM image |
| `image.rt_image_position_mm` | `[]` → centred | RT Image Position of the top-left pixel |
| `image.image_type`, `conversion_type`, `rt_image_label`, `rt_image_name`, `rt_image_description`, `window` | | as in `prad-rti-gen` |
| `png.title` | `""` → the output name | title of the picture |
| `png.colorbar_label` | `"WET, cm"` | text next to the grey scale |
| `png.window_cm` | `[]` → min…max | WET shown as black and as white |
| `png.scale` | `0` → automatic | screen pixels per image pixel |
| `png.fill_holes` | `true` | show single empty pixels as the mean of their neighbours (picture only) |
| `geometry.radiation_machine_sad_mm`, `rt_image_sid_mm`, angles | `1000`, `1000`, `0` | as in `prad-rti-gen`; with the image plane at the isocentre, SID = SAD |
| `patient.*`, `study.*` | | as in `prad-rti-gen` |

Numbers that cannot work are refused when the tool starts, by the name of
the key: `nan` and `inf`, an image without pixels, trackers that are not in
this order along the beam - source, upstream, downstream - an angle step
outside 0.01 to 360 degrees.

## Checking a result

* `--png` and a look: is the object where it should be, the right way up
  and the right way round? Left and right depend on the side the beam
  comes from and on `image.x_axis_right`.
* For projections: does the object turn the way the Patient Support Angle
  says? Compare the projection at 90 degrees with a known lateral view.
* `--txt` gives the numbers in the form the macro wrote them, for a
  comparison with an earlier reconstruction.
* The report: if most particles are dropped as "outside the image" or
  "beyond their range", the geometry or the beam energy do not fit the
  file; many angle bins without particles mean that `deg_per_time` or
  `step_deg` do not fit the time column.
