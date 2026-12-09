# pct-recon configuration - patient-lungs_0003

Settings for the simulated scan `data-test/patient-lungs_0003/WEPLator_10deg_rotation.root`
(36 projections, 10 degrees apart, 268 million particles of 300 MeV). Differences
from the built-in defaults:

* `[tracker] geometry_file` = `Geometry.md` (next to this file), the same geometry
  as for radiograph-mlp, with the simulation's fibre width (0.100 cm);
* `[angles]` 10-degree bins, 10 degrees per time step, and the rotation axis at
  x = +0.28 cm: where the held-out check of the report is smallest (7.0 mm,
  against 8.9 mm at 0 and 15.7 mm at the -0.41 cm that radiograph-mlp and the
  macro run used);
* `[filter]` a field of 32 x 32 cm, all the trackers saw. The fibres' WET is
  not taken off (`simulation = false`): the WEPL of this ntuple has none in
  it - its radiographs match the WEPL through the source CT to 0.1 cm
  (docs/pct-recon.md, "Checked against the source CT");
* `[reconstruction]` 250 x 160 x 250 voxels of 2 mm: 50 cm across, because the
  patient is about 42 cm wide - wider than the field. The macro's 150^3 grid
  (`RSP_0.root` .. `RSP_7.root` next to the file) cuts the body off, and the
  WEPL of what is outside makes the bright rim and the streaks;
  OS-SART with 16 iterations on the GPU;
* `[volume]` / `[study]` the descriptions.

Run from the repository root (the tool finds `config/` there):

    pct-recon data-test/patient-lungs_0003/WEPLator_10deg_rotation.root -o out


Settings of `pct-recon`. Only the **value** column of the tables is read:
change the values there. Everything else - this text, the headings, the
*meaning* columns - is for the reader, and a table without a `key` and a
`value` column is not read at all.

* A heading with a name in brackets, such as `## [tracker]`, starts that
  section; the tables under it belong to it.
* Values are written as in TOML: numbers (`0.1`, `-29.0`), `true` / `false`,
  text in quotes (`"ntuple"`, `""` for none), lists in brackets
  (`[0.0, 0.5]`, `[]` for none). A `|` inside a value is written `\|`.
* Every key is optional: a file only needs the rows it changes, and anything
  left out has the value shown here. An unknown key is an error, so a typo
  does not pass silently.
* Lengths are in cm and energies in MeV, as in the ROOT file and in the
  reconstruction macros; only the DICOM keys that say `mm` are in mm.

Write a fresh copy with `pct-recon --init-config`. Without `--config` the
tool looks for `pct-recon.md` and then `config/pct-recon.md` in the current
folder, then next to the executable, and otherwise uses the values shown
here.

A run does the three steps of the macros one after the other:

1. **Filter** (`Filter.C`): the particles of the file, their entry and exit
   points, and the statistical cuts per projection;
2. **MLP steps** (`Save_MLP_steps.C`): the most likely path of every
   particle that passed, one point per `[mlp] step_cm`, turned into the
   frame of the object;
3. **Solver**: the relative stopping power (RSP) of every voxel, by
   default with OS-SART, RSP >= 0 and total-variation steps against the
   streaks of few projection angles (not in the macros); or with the
   macros' DV sequence (`DV_Sequence.C`, `DV_Optimize.C`).

and writes the RSP volume as DICOM CT series: one per iteration (with the
DV sequence one per step of every iteration, `[output] every_step`).

## [input]

The list of measured particles: a TNtuple with one entry per particle, as
WEPLator writes it.

| key | value | meaning |
|---|---|---|
| `ntuple` | "ntuple" | name of the TNtuple in the ROOT file |
| `energy_column` | "E0" | kinetic energy of the particle at the nozzle, MeV |
| `upstream_x_column` | "Xmu" | tracker channel hit in front of the object, x |
| `upstream_y_column` | "Ymu" | tracker channel hit in front of the object, y |
| `downstream_x_column` | "Xmd" | tracker channel hit behind the object, x |
| `downstream_y_column` | "Ymd" | tracker channel hit behind the object, y |
| `wepl_column` | "wepl" | water-equivalent path length of the particle, cm (`"wepl"` or `"wepl_e"`) |
| `chi2_column` | "chi2" | quality of the range measurement; see `[cuts] chi2_max` |
| `time_column` | "t" | projection the particle belongs to (time or angle step), turned into the angle of the object by `[angles]` |

## [tracker]

Beam source and trackers: the eleven numbers of the macros' `Geometry.txt`.
z runs along the beam, 0 at the isocentre. The same section as in
radiograph-mlp, and the same Geometry.md serves both.

To keep them in a file of their own, name a Geometry.md (or the macros'
Geometry.txt) in `geometry_file`; its numbers then replace the ones below.
`--geometry FILE` on the command line does the same for one run.

**These numbers decide where the particles go.** A wrong offset blurs the
volume and it still looks like a patient.

| key | value | meaning |
|---|---|---|
| `geometry_file` | "Geometry.md" | a Geometry.md or Geometry.txt whose numbers replace the ones below, relative to the folder of this file; `""` = none |
| `source_distance_x_cm` | 660.0 | distance of the virtual source of the horizontal (x) scanning magnet from the isocentre |
| `source_distance_y_cm` | 730.0 | distance of the virtual source of the vertical (y) scanning magnet from the isocentre |
| `upstream_z_cm` | -29.0 | z of the tracker in front of the object |
| `downstream_z_cm` | 29.0 | z of the tracker behind the object |
| `upstream_xy_gap_cm` | -0.8 | z of the y layer minus z of the x layer, upstream tracker |
| `downstream_xy_gap_cm` | -0.2 | z of the y layer minus z of the x layer, downstream tracker |
| `upstream_offset_cm` | [0.0, 0.0] | position [x, y] of the centre of the upstream tracker |
| `downstream_offset_cm` | [0.0, 0.0] | position [x, y] of the centre of the downstream tracker |
| `fiber_width_cm` | 0.101 | width of a fibre; a channel is half a fibre: position = (channel - (channels - 1) / 2) x fiber_width_cm / 2 + offset |
| `channels` | 768 | channels of a tracker layer |

## [beam]

| key | value | meaning |
|---|---|---|
| `rest_energy_mev` | 938.272 | rest energy of the particle: 938.272 for protons |
| `upstream_range_loss_cm` | 0.5 | range the particle loses between the nozzle and the object, cm of water |

## [angles]

How the object turned. The angle of a particle is

    angle = time x deg_per_time - start_deg, within 0 to 360 degrees

and every particle is put into the frame of the object with its own angle.
The angle bins of `step_deg` are the projections the cuts work on: each is
cut by its own particles only.

| key | value | meaning |
|---|---|---|
| `step_deg` | 10.0 | width of an angle bin, degrees (the macro's `A_step`); a step that does not divide 360 leaves the rest of the turn out |
| `deg_per_time` | 10.0 | degrees per unit of the time column (the macro's `aV`; its `0` is `1` here); `1` = the time column is the angle. Negative turns the other way |
| `start_deg` | 0.0 | angle subtracted before the binning (`startAngle`) |
| `axis_x_cm` | 0.28 | x of the rotation axis (`xaxis`). Check it with the held-out check of the report (it is smallest at the right axis); the estimate radiograph-mlp prints from the projections can be off when the object is wider than the field |
| `axis_z_cm` | 0.0 | z of the rotation axis (`zaxis`): also the middle of the slab a particle is taken to cross, and the plane the cuts look at |

## [filter]

The first step, `Filter.C`.

| key | value | meaning |
|---|---|---|
| `field_size_cm` | [32.0, 32.0] | [x, y] of the field: the cut cells cover it, centred on the beam axis, and a particle whose most likely position at the rotation axis is outside is dropped. So is one whose hits in both trackers are further from the middle than half the field in y |
| `simulation` | false | simulated data: the WET of the tracker fibres is taken off the WEPL (the macro's `sim`) |
| `fiber_wet_cm` | 0.5 | the WET taken off with `simulation` |
| `dither` | false | spread each hit evenly over its channel instead of putting it in the middle |
| `dither_seed` | 1 | seed of the dither; the random numbers depend only on it and on the particle's number in the file |

## [cuts]

Which particles are used. The same section as in radiograph-mlp; here the
cells cover `[filter] field_size_cm` and every projection is cut on its own.

| key | value | meaning |
|---|---|---|
| `chi2_max` | 10.0 | particles with a larger chi2 are dropped |
| `wepl_range_cm` | [] | `[low, high]`: only particles whose WEPL is strictly inside; `[]` = no cut |
| `sigma` | 3.0 | statistical cut: in each cell, particles further than this many standard deviations from the mean deflection or the mean WEPL are dropped; `0` = no such cut |
| `cell_size_cm` | 0.15 | size of the cells of the cuts |
| `energy_layers` | false | for scans with several beam energies: per cell, use the energies that stop in the range detector with a residual range between the two values below (the lowest energy also with more) |
| `min_residual_range_cm` | 0.0 | smallest residual range an energy must have in a cell |
| `max_residual_range_cm` | 14.5 | largest residual range |
| `min_events` | 10 | particles an energy needs in a cell to decide its WEPL; a cell without such an energy is dropped |

## [mlp]

The second step, `Save_MLP_steps.C`.

| key | value | meaning |
|---|---|---|
| `step_cm` | 1.0 | distance along the beam between two points of a most likely path |
| `blocks` | 8 | the particles are dealt out in turn into this many blocks, and each block is reconstructed on its own; the volume is the mean of the blocks (as `Read_RSP.C` takes it). More blocks need less memory |

## [reconstruction]

The third step. The voxel grid is centred on the rotation axis in x and z,
and it has to hold all of the object that any particle crosses - also
what is outside the field at some angles: WEPL from outside the grid
cannot be explained and comes back as a bright rim, streaks and grain.

Two solvers: `"sart"` (the default) - ordered-subsets SART, the volume
updated after each subset of projections, then RSP >= 0 and steps against
the total variation (ASD-POCS); `"dv"` - the DV sequence of
`DV_Sequence.C` / `DV_Optimize.C`, as the macros run it with
`non_negative = false` and `tv_steps = 0`. On the lungs test scan
OS-SART needs about 16 iterations, the DV sequence 5.

| key | value | meaning |
|---|---|---|
| `voxels` | [250, 160, 250] | voxels along x (across the beam at angle 0), y (vertical) and z (along the beam at angle 0) |
| `voxel_size_cm` | 0.2 | size of a (cubic) voxel |
| `centre_y_cm` | 0.0 | y of the middle of the grid |
| `algorithm` | "sart" | `"dv"`: the DV sequence of the macros (`DV_Sequence.C`, `DV_Optimize.C`); `"sart"`: OS-SART with RSP >= 0 and total-variation superiorization. On the command line: `--algorithm` |
| `iterations` | 16 | iterations (`nIt`): about 16 for `"sart"`, 5 to 7 for `"dv"` |
| `steps` | 5 | `"dv"`: directions per iteration (`nSteps`) |
| `weight_along_track` | false | `"dv"`: weight the update of a voxel by 1 - j / n, j the voxel's place among the n voxels of the track (`jWeight`) |
| `subsets` | 12 | `"sart"`: the projections are dealt into this many subsets, every n-th into the same; an iteration updates the volume once per subset |
| `relaxation` | 1.0 | `"sart"`: fraction of each update that is applied, above 0 and at most 2 |
| `non_negative` | true | RSP below 0 is set to 0: after every subset (`"sart"`), after every iteration (`"dv"`; the macros do not) |
| `tv_steps` | 10 | steps against the gradient of the total variation after every iteration; `0` = none (as the macros) |
| `tv_weight` | 0.05 | length of a total-variation step, as a fraction of the change the measurements made in that iteration |
| `region` | "cylinder" | voxels that are solved: `"cylinder"` = inside the cylinder about the y axis that fits into the grid (`hull = -1`), `"all"` = every voxel (`hull = -2`) |
| `report_slices` | [] | `[first, last]` y slice (from 0) of the statistics printed after every iteration; `[]` = all |
| `device` | "gpu" | `"gpu"`: the graphics card (Direct3D 12, Vulkan or Metal), and the processors when there is none; `"cpu"`: the processors. On the command line: `--device` |
| `threads` | 0 | threads on the processors; `0` = all processors but two |

## [output]

| key | value | meaning |
|---|---|---|
| `every_step` | true | `"dv"`: `true` = one CT series per step of every iteration - after step n, the volume the iteration gives with its first n directions; `false` = one per iteration. OS-SART writes one per iteration |

## [volume]

The DICOM CT series of the RSP. The same keys as the `[volume]` section of
prad-rti-gen.

| key | value | meaning |
|---|---|---|
| `slice_axis` | "y" | axis of the grid along which the volume is cut into slices: `"x"`, `"y"` or `"z"` |
| `patient_axes` | ["L", "S", "P"] | where the +x, +y and +z axes of the grid point in the patient: L left, R right, A anterior, P posterior, S superior (head), I inferior (feet). Check against a known structure: a wrong entry gives a mirrored patient that still looks like a patient |
| `slice_thickness_mm` | 0.0 | slice thickness, mm; `0` = the voxel size. A slice is the mean of the volume over its thickness |
| `output` | "hu" | `"hu"`: Hounsfield units, 1 HU per pixel value, Rescale Type HU - the HU that `hu_to_rsp` turns into the reconstructed RSP, so a planning system with that curve reads the RSP back. `"rsp"`: the RSP itself (water 1), Rescale Type RSP, for software that reads the Rescale Type - a CT viewer takes it for HU and shows 0 to 2 |
| `hu_to_rsp` | [[-1000.0, 0.0101], [-120.0, 0.8836], [40.0, 1.0444], [2000.0, 2.0369], [2995.0, 2.5713]] | HU-to-RSP calibration curve for `"hu"`: points [HU, RSP], both rising; read backwards, linear between the points and along the first and last segment beyond them. Put the curve of your planning system here. Default: the TOPAS Schneider conversion of the simulation workflow of the test data (ts_HUtoMaterialSchneider.topas, to 0.002 RSP) - water -4 HU, air -1010 HU, lung RSP 0.3 at -710 HU, bone RSP 1.53 at 1000 HU (docs/pct-recon.md, "Hounsfield units") |
| `rescale_slope` | 0.001 | RSP per stored 16-bit pixel value for `"rsp"` (`"hu"` stores 1 HU per value); raised (next power of ten, with a warning) if the volume would not fit |
| `rescale_type` | "" | Rescale Type (0028,1054); `""` = `"RSP"` / `"HU"` |
| `window` | [] | display window [centre, width] in the stored unit; `[]` = RSP 0 to 2, HU -1000 to 1000 |
| `patient_position` | "HFS" | Patient Position (0018,5100), e.g. HFS (head first supine); may be empty |
| `series_number` | 2 | Series Number of the first series; the next ones count up |
| `series_description` | "Proton CT (RSP), lungs 0003" | Series Description; the iteration and step are added |

## [patient]

| key | value | meaning |
|---|---|---|
| `name` | "PCT^Phantom" | Patient's Name, DICOM format Family^Given |
| `id` | "PCT0001" | Patient ID |
| `birth_date` | "" | YYYYMMDD or empty |
| `sex` | "" | M, F, O or empty |

## [study]

Leave the UIDs empty to generate new ones. Set the study and
frame-of-reference UIDs to those of a planning CT to link the volumes to
that study.

| key | value | meaning |
|---|---|---|
| `study_instance_uid` | "" | Study Instance UID |
| `series_instance_uid` | "" | not used: every series gets a new one |
| `frame_of_reference_uid` | "" | Frame of Reference UID: all series of a run share one |
| `study_id` | "1" | Study ID |
| `study_description` | "Proton CT, lungs 0003" | Study Description |
| `accession_number` | "" | Accession Number |
| `referring_physician` | "" | Referring Physician's Name |
| `series_number` | 1 | not used: see `[volume] series_number` |
| `series_description` | "" | not used: see `[volume] series_description` |
| `operator` | "" | Operators' Name |
| `institution_name` | "" | Institution Name |
| `manufacturer` | "" | Manufacturer |
| `specific_character_set` | "ISO_IR 100" | Specific Character Set: "ISO_IR 100" = Latin-1, "ISO_IR 192" = UTF-8 |
