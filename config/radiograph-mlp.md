# radiograph-mlp configuration - patient-lungs_0003

Settings for the simulated scans in this folder. Differences from the
built-in defaults:

* `[tracker] geometry_file` = `Geometry.md` (next to this file), converted
  from the `Geometry.txt` of `pCT_sim/reconstruction`, with the fibre width
  of the simulation (0.100 cm instead of 0.101);
* `[projections]` 10-degree projections, 10 degrees per time step: the
  36 angles of `WEPLator_10deg_rotation.root`. The frontal and lateral
  files have a single time (t = 0) and give one projection, `_a000`; for a
  plain radiograph of them use `--angle-step 0`;
* `[projections] axis_rows` = rows 100 to 300 for the rotation axis, as in
  the `RotatingMovie` call this data was checked with;
* `[study] study_description`.

Run from `data-test/patient-lungs_0003` (the tool finds `config/` there):

    radiograph-mlp WEPLator_10deg_rotation.root --png -o out


Settings of `radiograph-mlp`. Only the **value** column of the tables is read:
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

Write a fresh copy with `radiograph-mlp --init-config`. Without `--config` the
tool looks for, in this order, `radiograph-mlp.md`, `config/radiograph-mlp.md`,
`radiograph-mlp.toml` and `config/radiograph-mlp.toml` in the current folder,
then next to the executable, and otherwise uses the values shown here.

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
| `time_column` | "t" | projection the particle belongs to (time or angle step); read for `[reconstruction] time` and for `[projections]` |

## [tracker]

Beam source and trackers: the eleven numbers of the macros' `Geometry.txt`.
z runs along the beam, 0 at the isocentre.

To keep them in a file of their own, convert a Geometry.txt with
`radiograph-mlp --convert-geometry Geometry.txt` and name the Geometry.md here
in `geometry_file`; its numbers then replace the ones below.
`--geometry FILE` on the command line does the same for one run.

**These numbers decide where the particles land.** A wrong offset moves or
smears the image and it still looks like a radiograph.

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

## [reconstruction]

The image and how it is made.

| key | value | meaning |
|---|---|---|
| `columns` | 400 | pixels across (x); the image is centred on the beam axis |
| `rows` | 400 | pixels down (y) |
| `pixel_size_cm` | 0.1 | size of a (square) pixel |
| `plane_cm` | 0.0 | z of the image plane: every particle is put where its most likely path crosses it |
| `object_centre_cm` | 0.0 | z of the middle of the object, which is taken as a slab of water as thick as the particle's WEPL |
| `time` | [] | projections to use: values of the time column; `[]` = all particles of the file. With `[0]` the output is named `<input>_t0` |
| `dither` | false | spread each hit evenly over its channel instead of putting it in the middle |
| `dither_seed` | 1 | seed of the dither; the random numbers depend only on it and on the particle's number in the file |
| `threads` | 0 | threads to work with; `0` = all processors but two, which keeps the computer usable |

## [projections]

One radiograph per angle of the object, as the macro `RotatingMovie.C` makes
them: for a scan in which the object turns, with the time column counting the
angle steps. The particles are sorted into bins of `step_deg` by their angle

    angle = time x deg_per_time - start_deg, within 0 to 360 degrees

and every bin becomes a radiograph of its own, written into a folder named
after the input, with the angle in the file name (`<input>_a090.dcm`). Each
radiograph gets the statistical and energy cuts on its own particles. The sum
of all of them gives an estimate of where the rotation axis is.

| key | value | meaning |
|---|---|---|
| `step_deg` | 10.0 | width of an angle bin, degrees; `0` = no projections, all particles in one radiograph. On the command line: `--angle-step` |
| `deg_per_time` | 10.0 | degrees per unit of the time column (the macro's `aV`; its `0` is `1` here); `1` = the time column is the angle. Negative turns the other way |
| `start_deg` | 0.0 | angle subtracted before the binning |
| `axis_rows` | [100, 300] | `[first, last]` image row (counted from the bottom, 0 = first) whose particles estimate the rotation axis; `[]` = every row with particles |
| `dicom_angle` | "patient_support" | the DICOM angle that gets the projection angle (added to its value in `[geometry]`): `"patient_support"` (rotation about the vertical axis), `"gantry"`, or `"none"` |

## [cuts]

Which particles make the image.

| key | value | meaning |
|---|---|---|
| `chi2_max` | 10.0 | particles with a larger chi2 are dropped |
| `wepl_range_cm` | [] | `[low, high]`: only particles whose WEPL is strictly inside; `[]` = no cut |
| `sigma` | 3.0 | statistical cut: in each cell, particles further than this many standard deviations from the mean deflection or the mean WEPL are dropped; `0` = no such cut |
| `cell_size_cm` | 0.15 | size of the cells of the cuts |
| `energy_layers` | true | for scans with several beam energies: per cell, use the energies that stop in the range detector with a residual range between the two values below (the lowest energy also with more) |
| `min_residual_range_cm` | 2.0 | smallest residual range an energy must have in a cell |
| `max_residual_range_cm` | 11.0 | largest residual range (`RotatingMovie.C` uses 10.5, `Radiograph_MLP.C` 11) |
| `min_events` | 10 | particles an energy needs in a cell to decide its WEPL; a cell without such an energy is dropped |

## [image]

The DICOM RT Image. The pixel spacing is `[reconstruction] pixel_size_cm`.

| key | value | meaning |
|---|---|---|
| `output_unit` | "mm" | unit of the WET stored in DICOM: `"mm"` or `"cm"` |
| `rescale_slope` | 0.01 | WET per stored 16-bit pixel value, in `output_unit`; raised (next power of ten, with a warning) if the image maximum would not fit |
| `rescale_type` | "" | Rescale Type (0028,1054); `""` = `"WEPL_MM"` / `"WEPL_CM"`, as prad-rti-gen writes for the same quantity |
| `empty_value_cm` | 0.0 | WET of the pixels no particle fell into; a finite number (a DICOM pixel cannot hold NaN) |
| `y_axis_up` | true | the highest y is the top row |
| `x_axis_right` | true | the lowest x is the left column |
| `rt_image_position_mm` | [] | RT Image Position (3002,0012) [x, y] of the centre of the top-left pixel; `[]` = image centred on the beam axis |
| `image_type` | ["DERIVED", "SECONDARY", "RADIOGRAPH"] | Image Type (0008,0008); value 3 must be one of DRR, PORTAL, SIMULATOR, RADIOGRAPH, BLANK, FLUENCE |
| `conversion_type` | "WSD" | Conversion Type (0008,0064): DV, DI, DF, WSD |
| `rt_image_label` | "" | RT Image Label (3002,0002), 16 characters at most; `""` = the output name |
| `rt_image_name` | "Proton radiograph" | RT Image Name (3002,0003) |
| `rt_image_description` | "Water-equivalent thickness (WET) map from proton radiography, most likely path" | RT Image Description (3002,0004) |
| `window` | [] | display window [centre, width] in `output_unit`; `[]` = min..max of the image |

## [png]

The picture written with `--png`: the image with axes in cm and a grey scale.

| key | value | meaning |
|---|---|---|
| `title` | "" | title above the image; `""` = the output name |
| `colorbar_label` | "WET, cm" | text next to the grey scale |
| `window_cm` | [] | WET shown as black and as white, [low, high] in cm; `[]` = the smallest and largest WET with particles (for projections: of all of them, so that they can be compared) |
| `scale` | 0 | screen pixels per image pixel; `0` = as many as make the image about 800 wide |
| `fill_holes` | true | show a pixel without particles as the mean of its eight neighbours when all of them have particles - in the picture only |

## [geometry]

The treatment machine in the RT Image.

| key | value | meaning |
|---|---|---|
| `radiation_machine_name` | "" | Radiation Machine Name (3002,0020) |
| `primary_dosimeter_unit` | "" | Primary Dosimeter Unit (300A,00B3): MU, MINUTE, NP or empty |
| `radiation_machine_sad_mm` | 1000.0 | source-axis distance, mm |
| `rt_image_sid_mm` | 1000.0 | source to image plane, mm; with the image plane at the isocentre, SID = SAD |
| `gantry_angle_deg` | 0.0 | Gantry Angle |
| `beam_limiting_device_angle_deg` | 0.0 | Beam Limiting Device Angle |
| `patient_support_angle_deg` | 0.0 | Patient Support Angle |
| `x_ray_image_receptor_angle_deg` | 0.0 | X-Ray Image Receptor Angle |
| `x_ray_image_receptor_translation_mm` | [] | X-Ray Image Receptor Translation [x, y, z], mm; `[]` = not written |

## [patient]

| key | value | meaning |
|---|---|---|
| `name` | "PRAD^Phantom" | Patient's Name, DICOM format Family^Given |
| `id` | "PRAD0001" | Patient ID |
| `birth_date` | "" | YYYYMMDD or empty |
| `sex` | "" | M, F, O or empty |

## [study]

Leave the UIDs empty to generate new ones. Set the study and
frame-of-reference UIDs to those of a planning CT to link the radiographs to
that study.

| key | value | meaning |
|---|---|---|
| `study_instance_uid` | "" | Study Instance UID |
| `series_instance_uid` | "" | Series Instance UID (with projections: of the first input file; the others get new ones) |
| `frame_of_reference_uid` | "" | Frame of Reference UID |
| `study_id` | "1" | Study ID |
| `study_description` | "Proton radiography, lungs 0003" | Study Description |
| `accession_number` | "" | Accession Number |
| `referring_physician` | "" | Referring Physician's Name |
| `series_number` | 1 | Series Number (with projections: of the first input file; the next ones count up) |
| `series_description` | "Proton radiographs (WET)" | Series Description |
| `operator` | "" | Operators' Name |
| `institution_name` | "" | Institution Name |
| `manufacturer` | "" | Manufacturer |
| `specific_character_set` | "ISO_IR 100" | Specific Character Set: "ISO_IR 100" = Latin-1, "ISO_IR 192" = UTF-8 |
