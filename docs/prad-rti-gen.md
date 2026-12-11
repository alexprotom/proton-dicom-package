# prad-rti-gen

Converts proton imaging data into DICOM:

| input | output |
|---|---|
| a WEPL map of a proton radiograph, `*.txt` ([below](#radiographs)) | one **RT Image** file (SOP class 1.2.840.10008.5.1.4.1.1.481.1) |
| a reconstructed proton CT volume, `*.root` ([below](#volumes)) | a series of **CT Image** files, one per slice, with the slice thickness you choose (SOP class 1.2.840.10008.5.1.4.1.1.2) |

What a file is, is decided by its extension: `.root` is a volume, everything
else is read as a radiograph.

## Running it

```text
prad-rti-gen RG_Output_0.txt                  # -> RG_Output_0.dcm next to the input
prad-rti-gen RG_Output_*.txt -o dicom         # several files -> folder "dicom"
prad-rti-gen RSP_7.root                       # -> RSP_7\RSP_7_0001.dcm, RSP_7_0002.dcm, ...
prad-rti-gen RSP_7.root --slice-thickness 3   # the same volume in 3 mm slices
prad-rti-gen RSP_7.root -t 5 --iteration 3 -o dicom   # iteration 3 in 5 mm slices -> dicom\RSP_7\
prad-rti-gen D:\runs\phantom -o dicom         # every *.txt and *.root in a folder
prad-rti-gen -c phantomA.toml RG_Output_0.txt # explicit configuration file
prad-rti-gen --init-config                    # write a commented prad-rti-gen.toml
```

| option | |
|---|---|
| `-o, --out-dir <DIR>` | output folder (default: next to each input file); a volume gets a folder of its own inside it, named after the input file |
| `-t, --slice-thickness <MM>` | slice thickness of the CT series written from a volume; overrides `volume.slice_thickness_mm`; `0` = the voxel size |
| `--iteration <N>` | iteration of a volume to convert; overrides `volume.iteration` (default: the last one in the file) |
| `-c, --config <FILE>` | configuration file |
| `-f, --force` | overwrite existing output files (otherwise they are skipped) |
| `--init-config [FILE]` | write the commented default configuration and exit |
| `-V, --version`, `-h, --help` | |

* Wildcards (`*`, `?`) work in `cmd.exe` too, which does not expand them
  itself.
* Files are processed in natural order - `RG_Output_2` before
  `RG_Output_10`. Everything written in one run shares one Study and Frame
  of Reference UID. The radiographs of a run are one series with
  consecutive Instance Numbers; every volume is a series of its own.
* The exit status is 0 when every file was converted, 1 otherwise.
* In the snap the command is `rust-dicom-station-pct-package.prad-rti-gen`
  ([snap.md](snap.md)).

## Radiographs

### Input

ROOT `TTree::Scan()` text output with the bin indices and the
water-equivalent path length per bin:

```text
************************************************
*    Row   *       x.x *       y.y * WEPL.WEPL *
************************************************
*        0 *         0 *         0 *         0 *
*        1 *         0 *         1 * 0.3162373 *
...
```

* The columns are found by name (`x.x`, `y.y`, `WEPL.WEPL` by default, see
  `[input]` below), so extra columns such as `Instance` do not matter.
* `x` and `y` are integer bin indices; the grid size comes from their range,
  so any rectangular grid works. Bins missing from the file, and `nan`
  values, become `input.missing_value` (0).
* A grid may be at most 65535 pixels a side, and a large grid (more than
  2048 x 2048) has to be reasonably filled - at least one entry per 64
  pixels. A file that is far emptier usually has a stray index in it, and
  is reported as failed instead of being turned into a huge empty image.
* The pager lines of an interactive scan (`Type <CR> to continue …`, repeated
  headers, `==> N selected entries`) are skipped.

### What is written

* Pixels: 16-bit unsigned, MONOCHROME2, Explicit VR Little Endian, with
  `WEPL [output_unit] = pixel × RescaleSlope + RescaleIntercept`
  (intercept 0). With the defaults that is WEPL in mm with 0.01 mm steps.
* RT Image module: RT Image Plane `NORMAL`, Image Plane Pixel Spacing, RT
  Image Position, SAD, SID, gantry / collimator / couch angles, RT Image
  Label (the input file name, at most 16 characters).
* Derivation Description names the source file, the grid and the input unit.
* Window Center / Width span the image, so a viewer shows it sensibly at
  once.

## Volumes

### Input

A ROOT file (`*.root`) with the relative stopping power (RSP) of a proton CT
reconstruction in a `TNtuple`, by default called `ntuple` with the columns
`It:X:Y:Z:RSP:dev`. The ntuple has one entry per voxel and iteration, and
before them one header entry that describes the grid:

```text
          It    X    Y    Z   RSP   dev
header     7  150  150  150   0.2   -15    150 x 150 x 150 voxels of 0.2 cm, grid from -15 cm
voxel      0    0    0    0     0     0    iteration 0, voxel (0, 0, 0)
voxel      0    0    0    1     0     0
...
voxel      7  149  149  149     0     0    iteration 7, voxel (149, 149, 149)
```

* In the header entry, `X`, `Y`, `Z` are the numbers of voxels, `RSP` is the
  voxel size and `dev` the lower edge of the grid - the same on all three
  axes - both in `volume.length_unit` (cm). Voxel `i` is centred at
  `edge + (i + 0.5) × voxel size`.
* One iteration is converted: the last one in the file, or the one given
  with `--iteration` / `volume.iteration`. The file is read directly - ROOT
  does not have to be installed.
* A volume is converted only when it is complete: every voxel of the grid
  exactly once, every index inside the grid, every value a finite number.
  Otherwise the file is reported as failed, with the entry that is wrong.
  Nothing is filled in.
* Supported are files as ROOT 6 writes them by default: a `TNtuple`
  (`Float_t` columns), compressed with zlib or not at all. A file
  compressed with LZ4, ZSTD or LZMA is refused with a message that says
  so; `hadd -f101 new.root old.root` rewrites it with zlib.

### Slices and slice thickness

The volume is cut into slices along `volume.slice_axis` (`y`, the rotation
axis of the scan). In the plane of a slice the pixels are the voxels.

* The slice thickness is the voxel size, or what `--slice-thickness` /
  `volume.slice_thickness_mm` says. **A slice is the average of the volume
  over its thickness**: every voxel layer counts by the part of it that
  lies in the slice. 2 mm voxels in 4 mm slices are the mean of two layers;
  in 3 mm slices, 2/3 of one layer and 1/3 of the next. Nothing is
  interpolated, so slices thinner than the voxels repeat values.
* Slices are counted from the lower edge of the grid. What is left at the
  far end and does not fill a whole slice is not written, and reported:
  300 mm in 7 mm slices are 42 slices and 6 mm left over.
* The files are `<name>\<name>_0001.dcm`, `_0002.dcm`, … in the order of the
  slice axis, with Instance Numbers from 1.
* When slices of that volume are already in the folder, the volume is
  skipped. With `--force` all of them are removed and written anew - also
  the ones a thinner earlier series had in addition - so that a folder
  never holds slices of two different series of the same volume. Other
  files in the folder are not touched.

### Orientation

`volume.patient_axes` says where the +X, +Y and +Z axes of the
reconstruction grid point in the patient, with the letters `L` (left), `R`
(right), `A` (anterior), `P` (posterior), `S` (superior, head) and `I`
(inferior, feet). The default, `["L", "S", "P"]`, is X to the patient's
left, Y to the head and Z to the back.

Image Orientation, Image Position and the layout of the pixels follow from
it, and each plane is laid out the way it is conventionally shown:

| slices along | view | on the right of the image | at the bottom |
|---|---|---|---|
| head - feet | transverse | patient's left | posterior |
| front - back | coronal | patient's left | feet |
| left - right | sagittal | posterior | feet |

**Check the orientation against a structure you know** - the heart on the
left, the sternum in front - whenever the set-up changes. A wrong letter
gives a mirrored or rotated patient that still looks like a patient, and
nothing in the data can tell.

### What is written

* Pixels: 16-bit **signed**, MONOCHROME2, Explicit VR Little Endian.
  Signed, because a reconstruction has negative values and clipping them
  would change the image. `volume.output` chooses what they are:

  | `output` | pixel | Rescale Slope | Rescale Intercept | Rescale Type |
  |---|---|---|---|---|
  | `"hu"` (default) | Hounsfield units: the HU that `volume.hu_to_rsp` turns into the RSP | 1 | 0 | `HU` |
  | `"rsp"` | `RSP / rescale_slope`: RSP in steps of 0.001 up to ±32.767 | 0.001 | 0 | `RSP` |

  If a volume does not fit, the slope is raised to the next power of ten,
  with a warning. `"hu"` is the default because a CT viewer takes every
  CT for Hounsfield units and would show the RSP as 0 to 2; `"rsp"` is for
  software that reads the Rescale Type.
* `volume.hu_to_rsp` is the HU-to-RSP calibration curve of a planning
  system, points `[HU, RSP]` that rise in both columns; the RSP is read
  backwards through it (linear between the points, along the first and
  the last segment beyond them), so that a planning system with the same
  curve gets the RSP back. Put your planning system's curve there. The
  default is the TOPAS Schneider conversion of the simulation workflow of
  the test data: water -4 HU, air -1010 HU, lung RSP 0.3 at -710 HU, bone RSP 1.53
  at 1000 HU - how it was made is in
  [pct-recon.md, Hounsfield units](pct-recon.md#hounsfield-units).
* Image Plane module: Pixel Spacing (the voxel size), Slice Thickness, Image
  Orientation and Image Position (Patient), Slice Location.
* Image Type `DERIVED\SECONDARY\AXIAL`; the tube voltage and the acquisition
  number, which a CT Image has to carry, are empty.
* Derivation Description names the source file, the iteration, the grid and
  the slice thickness.
* Window Center / Width show RSP 0 to 2 unless `volume.window` is set.

## Configuration

`prad-rti-gen.toml` is looked up in the current folder, then next to the
executable; without one the built-in defaults apply. `--init-config` writes
the commented template. Every key is optional - a file only needs the keys
it changes - and an unknown key is an error, so a typo does not pass
silently.

Radiographs:

| key | default | meaning |
|---|---|---|
| `input.wepl_unit` | `"cm"` | unit of the WEPL values in the text file (`cm` or `mm`) |
| `input.x_column`, `y_column`, `value_column` | `x.x`, `y.y`, `WEPL.WEPL` | column names in the scan header |
| `input.y_axis_up` | `true` | y increases upwards (ROOT / IEC): the highest y is the top row |
| `input.x_axis_right` | `true` | x increases to the right |
| `input.missing_value` | `0.0` | WEPL for absent or NaN bins; a finite number (a 16-bit pixel cannot hold NaN) |
| `image.output_unit` | `"mm"` | unit of the WEPL stored in DICOM |
| `image.rescale_slope` | `0.01` | WEPL per stored pixel value; raised (next power of ten, with a warning) if the maximum would not fit 16 bits |
| `image.rescale_type` | `""` → `WEPL_MM` | Rescale Type (0028,1054) |
| `image.pixel_spacing_mm` | `[1.0, 1.0]` | Image Plane Pixel Spacing [row, column] at the image plane |
| `image.rt_image_position_mm` | `[]` → centred | RT Image Position of the top-left pixel |
| `image.image_type` | `DERIVED\SECONDARY\RADIOGRAPH` | Image Type |
| `image.window` | `[]` → min…max | Window Center / Width |
| `geometry.radiation_machine_sad_mm`, `rt_image_sid_mm` | `1000`, `1000` | SAD and SID; SID = SAD for an image reconstructed at the isocentre plane |
| `geometry.gantry_angle_deg`, `patient_support_angle_deg`, … | `0` | angles |

Volumes:

| key | default | meaning |
|---|---|---|
| `volume.ntuple` | `"ntuple"` | name of the `TNtuple` in the ROOT file |
| `volume.iteration_column`, `x_column`, `y_column`, `z_column`, `value_column`, `edge_column` | `It`, `X`, `Y`, `Z`, `RSP`, `dev` | column names; `edge_column` is the one that holds the lower edge of the grid in the header entry |
| `volume.length_unit` | `"cm"` | unit of the voxel size and the grid edge in the header entry (`cm` or `mm`) |
| `volume.iteration` | `-1` | iteration to convert; `-1` = the last one in the file |
| `volume.slice_axis` | `"y"` | grid axis along which the slices are cut (`x`, `y` or `z`) |
| `volume.patient_axes` | `["L", "S", "P"]` | where +X, +Y, +Z of the grid point in the patient; one of `L`/`R`, one of `A`/`P`, one of `S`/`I` |
| `volume.slice_thickness_mm` | `0.0` | slice thickness; `0` = the voxel size |
| `volume.output` | `"hu"` | stored value: `hu` for Hounsfield units through `hu_to_rsp`, or `rsp` for the RSP itself |
| `volume.hu_to_rsp` | `[[-1000.0, 0.0101], [-120.0, 0.8836], [40.0, 1.0444], [2000.0, 2.0369], [2995.0, 2.5713]]` | HU-to-RSP calibration curve for `hu`: points `[HU, RSP]`, both rising |
| `volume.rescale_slope` | `0.001` | RSP per stored pixel value for `rsp` (`hu` stores 1 HU per value); raised (next power of ten, with a warning) if the volume would not fit 16 signed bits |
| `volume.rescale_type` | `""` → `RSP` / `HU` | Rescale Type (0028,1054) |
| `volume.window` | `[]` → RSP 0…2, HU −1000…1000 | Window Center / Width, in the stored unit |
| `volume.patient_position` | `"HFS"` | Patient Position (0018,5100); may be empty |
| `volume.series_number` | `2` | Series Number of the first volume of a run; the next ones count up |
| `volume.series_description` | `Proton CT (RSP)` | Series Description |

Both:

| key | default | meaning |
|---|---|---|
| `patient.name`, `id`, `birth_date`, `sex` | `PRAD^Phantom`, `PRAD0001` | patient module |
| `study.*` | | study description, series number and description of the radiographs, operator, institution; empty UIDs are generated |

To attach the output to an existing planning CT, set
`study.study_instance_uid` and `study.frame_of_reference_uid` to the CT's
UIDs and use the same patient name and ID. `study.series_instance_uid`
applies to the radiographs only; a volume always gets a new Series Instance
UID. Sharing a Frame of Reference UID claims that the coordinates agree -
for a volume, that the reconstruction grid sits in the planning CT's
coordinate system.
