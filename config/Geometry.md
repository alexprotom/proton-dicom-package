# Geometry

Beam source and trackers for `radiograph-mlp`, from `Geometry.txt` (converted by radiograph-mlp).

One number differs from `Geometry.txt`: `fiber_width_cm` is 0.100, the
1.000 mm fibres of the TOPAS model the test scans were simulated with
(`FiberPlane.cc`), not the 1.01 mm of the real trackers. With 0.101 the
images of the lungs scan are 1 % larger than its source CT. The offsets
stay: without them the reconstruction of the lungs scan no longer fits its
particles (docs/pct-recon.md, "Checked against the source CT").

Lengths in cm. z runs along the beam, 0 at the isocentre. A hit is at
`(channel - (channels - 1) / 2) x fiber_width_cm / 2 + offset`.

Use it with `radiograph-mlp --geometry Geometry.md`, or name it in the
configuration: `geometry_file = "Geometry.md"` in its `[tracker]` table.
Only the `value` column is read; change the numbers there.

**These numbers decide where the particles land.** A wrong offset moves or
smears the image and it still looks like a radiograph.

## [tracker]

| Geometry.txt line | key | value | unit | meaning |
|---|---|---|---|---|
| 1 | `source_distance_x_cm` | 660.0 | cm | distance of the virtual source of the horizontal (x) scanning magnet from the isocentre |
| 2 | `source_distance_y_cm` | 730.0 | cm | distance of the virtual source of the vertical (y) scanning magnet from the isocentre |
| 3 | `upstream_z_cm` | -29.0 | cm | z of the tracker in front of the object |
| 4 | `downstream_z_cm` | 29.0 | cm | z of the tracker behind the object |
| 5 | `upstream_xy_gap_cm` | -0.8 | cm | z of the y layer minus z of the x layer, upstream tracker |
| 6 | `downstream_xy_gap_cm` | -0.2 | cm | z of the y layer minus z of the x layer, downstream tracker |
| 7, 8 | `upstream_offset_cm` | [-1.1, 0.5] | cm | position [x, y] of the centre of the upstream tracker |
| 9, 10 | `downstream_offset_cm` | [0.7, 0.3] | cm | position [x, y] of the centre of the downstream tracker |
| 11 | `fiber_width_cm` | 0.100 | cm | width of a fibre; a channel is half a fibre |
|  | `channels` | 768 |  | channels of a tracker layer (not in a Geometry.txt) |
