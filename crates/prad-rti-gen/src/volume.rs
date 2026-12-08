//! A reconstructed proton CT volume: read from the ROOT ntuple of the
//! reconstruction, then cut into the slices of a DICOM series.
//!
//! The ntuple has one entry per voxel and iteration - the iteration, the
//! voxel indices and the relative stopping power (RSP) - and before them
//! one header entry that describes the grid:
//!
//! ```text
//!         It    X    Y    Z   RSP    dev
//! header   7  150  150  150   0.2    -15     150^3 voxels of 0.2 cm from -15 cm
//! voxel    0    0    0    0     0      0
//! voxel    0    0    0    1     0      0
//! ...
//! ```
//!
//! A volume is only accepted when it is complete and unambiguous: every
//! voxel of the grid exactly once, every index inside the grid, every value
//! finite. Anything else is reported instead of being patched up - a filled
//! in or shifted voxel would be invisible in the images.

use crate::config::VolumeCfg;
use pdp_core::rootfile::{Column, RootFile};
use std::collections::BTreeMap;
use std::io::{Read, Seek};
use std::path::Path;

/// Largest volume that is read: 2^28 voxels, 1 GiB of values.
const MAX_VOXELS: u64 = 1 << 28;
/// More iterations than this are not a reconstruction but a wrong column.
const MAX_ITERATIONS: usize = 10_000;
/// More slices than this are a mistyped thickness, not a series.
const MAX_SLICES: usize = 10_000;
/// Entries read at a time.
const CHUNK: usize = 1 << 16;
/// A slice boundary this close (in voxels) to a voxel boundary is on it.
const SNAP: f64 = 1e-9;

pub struct Volume {
    /// Voxels along X, Y, Z.
    pub dims: [usize; 3],
    pub voxel_mm: f64,
    /// Lower edge of the grid, the same on all three axes.
    pub edge_mm: f64,
    /// RSP, indexed `(x * ny + y) * nz + z`.
    pub data: Vec<f32>,
    pub entries: u64,
    /// First and last iteration in the file.
    pub iterations: (i64, i64),
    /// The iteration in `data`.
    pub iteration: i64,
}

/// A header value as the decimal number that was written: the nearest
/// `f64` to the *shortest text* of the `f32`, not to its binary value.
/// 0.2 stored as a `Float_t` is 0.20000000298; taken literally, the voxel
/// size would be written to DICOM as 2.0000000298 mm.
fn decimal(v: f32) -> f64 {
    v.to_string().parse().unwrap_or(f64::from(v))
}

/// A value that has to be a whole number from 0 to `below - 1`.
fn index(v: f32, below: usize) -> Option<usize> {
    (v >= 0.0 && v.fract() == 0.0 && f64::from(v) < below as f64).then_some(v as usize)
}

pub fn read_volume(path: &Path, cfg: &VolumeCfg, iteration: Option<i64>) -> Result<Volume, String> {
    let mut file = RootFile::open(path)?;
    read_volume_from(&mut file, cfg, iteration)
}

pub fn read_volume_from<R: Read + Seek>(
    file: &mut RootFile<R>,
    cfg: &VolumeCfg,
    iteration: Option<i64>,
) -> Result<Volume, String> {
    let tree = file.tree(&cfg.ntuple)?;
    let mut it_col = Column::new(tree.branch(&cfg.iteration_column)?);
    let mut x_col = Column::new(tree.branch(&cfg.x_column)?);
    let mut y_col = Column::new(tree.branch(&cfg.y_column)?);
    let mut z_col = Column::new(tree.branch(&cfg.z_column)?);
    let mut v_col = Column::new(tree.branch(&cfg.value_column)?);
    let mut edge_col = Column::new(tree.branch(&cfg.edge_column)?);
    if tree.entries < 2 {
        return Err(format!(
            "the ntuple has {} entries: no header entry and voxels",
            tree.entries
        ));
    }

    // ---- header entry -------------------------------------------------------
    let mut first = |col: &mut Column| -> Result<f32, String> {
        let mut v = [0.0];
        col.read(file, 0, &mut v)?;
        Ok(v[0])
    };
    let header = [
        first(&mut x_col)?,
        first(&mut y_col)?,
        first(&mut z_col)?,
        first(&mut v_col)?,
        first(&mut edge_col)?,
    ];
    let mut dims = [0usize; 3];
    for (a, name) in [&cfg.x_column, &cfg.y_column, &cfg.z_column]
        .iter()
        .enumerate()
    {
        // 65535 is the largest side of a DICOM image.
        dims[a] = index(header[a], 65536).filter(|n| *n > 0).ok_or_else(|| {
            format!(
                "the header entry gives {} voxels along {name}; a whole number from 1 to 65535 \
                 is expected - does the ntuple start with a header entry?",
                header[a]
            )
        })?;
    }
    let voxels = dims.iter().map(|n| *n as u64).product::<u64>();
    if voxels > MAX_VOXELS {
        return Err(format!(
            "a grid of {} x {} x {} voxels is too large (at most {MAX_VOXELS} voxels)",
            dims[0], dims[1], dims[2]
        ));
    }
    let unit = cfg.length_unit;
    let voxel_mm = decimal(header[3]) * unit.to_mm();
    let edge_mm = decimal(header[4]) * unit.to_mm();
    if !(voxel_mm.is_finite() && voxel_mm > 0.0) {
        return Err(format!(
            "the header entry gives a voxel size of {} {} (column {})",
            header[3],
            unit.name(),
            cfg.value_column
        ));
    }
    if !edge_mm.is_finite() {
        return Err(format!(
            "the header entry gives a grid edge of {} {} (column {})",
            header[4],
            unit.name(),
            cfg.edge_column
        ));
    }

    // ---- which iterations are there, and where ------------------------------
    // iteration -> (first entry, last entry, number of entries)
    let mut found: BTreeMap<i64, (u64, u64, u64)> = BTreeMap::new();
    let mut buf = vec![0.0f32; CHUNK];
    let mut entry = 1;
    while entry < tree.entries {
        let n = ((tree.entries - entry) as usize).min(CHUNK);
        it_col.read(file, entry, &mut buf[..n])?;
        for (i, v) in buf[..n].iter().enumerate() {
            let e = entry + i as u64;
            let it = index(*v, 1 << 24).ok_or_else(|| {
                format!(
                    "entry {e}: {} = {v} is not an iteration number",
                    cfg.iteration_column
                )
            })? as i64;
            let range = found.entry(it).or_insert((e, e, 0));
            range.1 = e;
            range.2 += 1;
        }
        if found.len() > MAX_ITERATIONS {
            return Err(format!(
                "column {} has more than {MAX_ITERATIONS} different values - is it the iteration?",
                cfg.iteration_column
            ));
        }
        entry += n as u64;
    }
    let iterations = (
        *found.keys().next().expect("at least one voxel entry"),
        *found.keys().next_back().expect("at least one voxel entry"),
    );
    let iteration = iteration.unwrap_or(iterations.1);
    let Some(&(first_entry, last_entry, count)) = found.get(&iteration) else {
        return Err(format!(
            "there is no iteration {iteration} in the file (it has {} to {})",
            iterations.0, iterations.1
        ));
    };
    if count != voxels {
        return Err(format!(
            "iteration {iteration} has {count} entries, but the header entry announces \
             {} x {} x {} = {voxels} voxels",
            dims[0], dims[1], dims[2]
        ));
    }

    // ---- the voxels of that iteration ---------------------------------------
    let [nx, ny, nz] = dims;
    let mut data = vec![0.0f32; voxels as usize];
    let mut filled = vec![false; voxels as usize];
    let (mut its, mut xs, mut ys, mut zs) = (buf.clone(), buf.clone(), buf.clone(), buf.clone());
    let mut entry = first_entry;
    while entry <= last_entry {
        let n = ((last_entry - entry + 1) as usize).min(CHUNK);
        it_col.read(file, entry, &mut its[..n])?;
        x_col.read(file, entry, &mut xs[..n])?;
        y_col.read(file, entry, &mut ys[..n])?;
        z_col.read(file, entry, &mut zs[..n])?;
        v_col.read(file, entry, &mut buf[..n])?;
        for i in 0..n {
            if its[i] as i64 != iteration {
                continue;
            }
            let e = entry + i as u64;
            let (Some(x), Some(y), Some(z)) =
                (index(xs[i], nx), index(ys[i], ny), index(zs[i], nz))
            else {
                return Err(format!(
                    "entry {e}: voxel ({}, {}, {}) is not in the {nx} x {ny} x {nz} grid",
                    xs[i], ys[i], zs[i]
                ));
            };
            let k = (x * ny + y) * nz + z;
            if filled[k] {
                return Err(format!(
                    "entry {e}: voxel ({x}, {y}, {z}) of iteration {iteration} is in the file twice"
                ));
            }
            if !buf[i].is_finite() {
                return Err(format!(
                    "entry {e}: voxel ({x}, {y}, {z}) has the value {}, which no pixel can hold",
                    buf[i]
                ));
            }
            filled[k] = true;
            data[k] = buf[i];
        }
        entry += n as u64;
    }
    // `count` entries, none of them twice and all inside the grid: every
    // voxel is there.
    debug_assert!(filled.iter().all(|f| *f));

    Ok(Volume {
        dims,
        voxel_mm,
        edge_mm,
        data,
        entries: tree.entries,
        iterations,
        iteration,
    })
}

/// The volume as a stack of images, ready to be written.
pub struct Slices {
    pub rows: usize,
    pub cols: usize,
    pub count: usize,
    pub thickness_mm: f64,
    /// In-plane size of a pixel (the voxel size).
    pub pixel_mm: f64,
    /// Image Orientation (Patient): the direction along a row (increasing
    /// column), then along a column (increasing row).
    pub orientation: [f64; 6],
    /// Image Position (Patient) of each slice: centre of its first pixel.
    pub positions: Vec<[f64; 3]>,
    /// RSP, slice after slice, row after row.
    pub data: Vec<f32>,
    /// Length at the far end of the slice axis that did not fill a slice.
    pub leftover_mm: f64,
}

/// The native slices that one slice averages, each with its weight.
type Slab = Vec<(usize, f64)>;

/// For each slice, the native slices it averages and their weights (which
/// add up to 1), and the length that is left over at the far end.
///
/// A slice is the mean of the volume over its thickness: a native slice
/// counts by the part of it that lies inside. That is exact for any
/// thickness - 2 mm voxels cut into 3 mm slices take 2/3 of one voxel and
/// 1/3 of the next - and invents nothing: thinner slices than the voxels
/// repeat values, they do not interpolate.
fn slabs(n: usize, voxel_mm: f64, thickness_mm: f64) -> Result<(Vec<Slab>, f64), String> {
    // In units of one voxel.
    let t = thickness_mm / voxel_mm;
    let length = n as f64;
    if !(t.is_finite() && t > 0.0) {
        return Err(format!(
            "a slice thickness of {thickness_mm} mm is not usable"
        ));
    }
    let count = length / t + SNAP;
    if count < 1.0 {
        return Err(format!(
            "a slice thickness of {thickness_mm} mm is more than the volume has along the \
             slice axis ({} mm)",
            length * voxel_mm
        ));
    }
    if count > MAX_SLICES as f64 {
        return Err(format!(
            "a slice thickness of {thickness_mm} mm would give {} slices (at most {MAX_SLICES})",
            count.floor()
        ));
    }
    let count = count.floor() as usize;
    let snap = |b: f64| {
        let r = b.round();
        if (b - r).abs() < SNAP { r } else { b }
    };
    let mut weights = Vec::with_capacity(count);
    for k in 0..count {
        let lo = snap(k as f64 * t);
        let hi = snap((k + 1) as f64 * t).min(length);
        let mut w = Vec::new();
        let mut j = lo.floor() as usize;
        while (j as f64) < hi && j < n {
            let part = hi.min((j + 1) as f64) - lo.max(j as f64);
            if part > 0.0 {
                w.push((j, part));
            }
            j += 1;
        }
        let total: f64 = w.iter().map(|(_, p)| p).sum();
        for (_, p) in &mut w {
            *p /= total;
        }
        weights.push(w);
    }
    let leftover = snap(length - count as f64 * t).max(0.0) * voxel_mm;
    Ok((weights, leftover))
}

/// The grid axis that lies along `target` (a unit vector in the patient),
/// and whether it runs the other way.
fn axis_along(dirs: &[[f64; 3]; 3], target: [f64; 3]) -> (usize, bool) {
    for (a, d) in dirs.iter().enumerate() {
        let dot: f64 = (0..3).map(|i| d[i] * target[i]).sum();
        if dot.abs() > 0.5 {
            return (a, dot < 0.0);
        }
    }
    unreachable!("the three grid axes lie on the three patient axes")
}

/// Cut the volume into slices of `thickness_mm` along the configured axis
/// and lay each one out the way its plane is conventionally shown:
///
/// * transverse (slices along head-feet): patient's left on the right of
///   the image, posterior at the bottom;
/// * coronal (slices along front-back): left on the right, feet at the bottom;
/// * sagittal (slices along left-right): posterior on the right, feet at
///   the bottom.
pub fn slice(vol: &Volume, cfg: &VolumeCfg, thickness_mm: f64) -> Result<Slices, String> {
    let dirs = cfg.patient_axes.map(|d| d.vector());
    let normal_axis = cfg.slice_axis.index();
    let (across, down) = match cfg.patient_axes[normal_axis].patient_axis() {
        2 => ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        1 => ([1.0, 0.0, 0.0], [0.0, 0.0, -1.0]),
        _ => ([0.0, 1.0, 0.0], [0.0, 0.0, -1.0]),
    };
    let (col_axis, col_reversed) = axis_along(&dirs, across);
    let (row_axis, row_reversed) = axis_along(&dirs, down);
    let cols = vol.dims[col_axis];
    let rows = vol.dims[row_axis];

    let thickness_mm = if thickness_mm == 0.0 {
        vol.voxel_mm
    } else {
        thickness_mm
    };
    let (weights, leftover_mm) = slabs(vol.dims[normal_axis], vol.voxel_mm, thickness_mm)?;
    let count = weights.len();

    // Voxel index along an in-plane axis for a pixel index.
    let pick = |i: usize, n: usize, reversed: bool| if reversed { n - 1 - i } else { i };
    let [_, ny, nz] = vol.dims;
    let mut data = Vec::with_capacity(count * rows * cols);
    let mut voxel = [0usize; 3];
    for w in &weights {
        for r in 0..rows {
            voxel[row_axis] = pick(r, rows, row_reversed);
            for c in 0..cols {
                voxel[col_axis] = pick(c, cols, col_reversed);
                let mut sum = 0.0f64;
                for (j, part) in w {
                    voxel[normal_axis] = *j;
                    let k = (voxel[0] * ny + voxel[1]) * nz + voxel[2];
                    sum += part * f64::from(vol.data[k]);
                }
                data.push(sum as f32);
            }
        }
    }

    // Centre of the first pixel (row 0, column 0) of each slice: along the
    // in-plane axes the centre of a voxel, along the slice axis the middle
    // of the slice.
    let centre = |i: usize| vol.edge_mm + (i as f64 + 0.5) * vol.voxel_mm;
    let mut positions = Vec::with_capacity(count);
    for k in 0..count {
        let mut along = [0.0; 3];
        along[col_axis] = centre(pick(0, cols, col_reversed));
        along[row_axis] = centre(pick(0, rows, row_reversed));
        along[normal_axis] = vol.edge_mm + (k as f64 + 0.5) * thickness_mm;
        let mut p = [0.0; 3];
        for (a, d) in dirs.iter().enumerate() {
            for i in 0..3 {
                p[i] += d[i] * along[a];
            }
        }
        positions.push(p);
    }

    Ok(Slices {
        rows,
        cols,
        count,
        thickness_mm,
        pixel_mm: vol.voxel_mm,
        orientation: [across[0], across[1], across[2], down[0], down[1], down[2]],
        positions,
        data,
        leftover_mm,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Axis, Config, Direction, Unit};
    use std::io::Cursor;

    const FLUSHED: &[u8] = include_bytes!("../tests/data/rsp-4x3x5.root");

    fn fixture(cfg: &VolumeCfg, iteration: Option<i64>) -> Result<Volume, String> {
        let mut file = RootFile::new(Cursor::new(FLUSHED), FLUSHED.len() as u64)?;
        read_volume_from(&mut file, cfg, iteration)
    }

    /// A volume whose value tells the voxel: 100 x + 10 y + z.
    fn labelled(dims: [usize; 3]) -> Volume {
        let [nx, ny, nz] = dims;
        let mut data = Vec::new();
        for x in 0..nx {
            for y in 0..ny {
                for z in 0..nz {
                    data.push((100 * x + 10 * y + z) as f32);
                }
            }
        }
        Volume {
            dims,
            voxel_mm: 2.0,
            edge_mm: -4.0,
            data,
            entries: 0,
            iterations: (0, 0),
            iteration: 0,
        }
    }

    #[test]
    fn reads_the_last_iteration_and_the_grid_from_the_header_entry() {
        let cfg = Config::default_config().volume;
        let vol = fixture(&cfg, None).unwrap();
        assert_eq!(vol.dims, [4, 3, 5]);
        // 0.2 cm and -0.4 cm, as decimal numbers and not as the Float_t
        // nearest to them.
        assert_eq!(vol.voxel_mm, 2.0);
        assert_eq!(vol.edge_mm, -4.0);
        assert_eq!((vol.iterations, vol.iteration), ((0, 2), 2));
        assert_eq!(vol.entries, 181);
        for x in 0..4 {
            for y in 0..3 {
                for z in 0..5 {
                    let expected = (f64::from(100 * x + 10 * y + z) / 1000.0 - 0.2) as f32;
                    assert_eq!(vol.data[((x * 3 + y) * 5 + z) as usize], expected);
                }
            }
        }
    }

    #[test]
    fn another_iteration_can_be_chosen() {
        let cfg = Config::default_config().volume;
        let vol = fixture(&cfg, Some(1)).unwrap();
        assert_eq!(vol.iteration, 1);
        assert_eq!(vol.data[0], 2.0);
        assert_eq!(vol.data[59], 2.324);
        assert!(
            fixture(&cfg, Some(0))
                .unwrap()
                .data
                .iter()
                .all(|v| *v == 0.0)
        );
        let err = fixture(&cfg, Some(3)).err().unwrap();
        assert!(
            err.contains("no iteration 3") && err.contains("0 to 2"),
            "{err}"
        );
    }

    #[test]
    fn the_header_length_unit_is_configurable() {
        let mut cfg = Config::default_config().volume;
        cfg.length_unit = Unit::Mm;
        let vol = fixture(&cfg, None).unwrap();
        assert_eq!((vol.voxel_mm, vol.edge_mm), (0.2, -0.4));
    }

    #[test]
    fn a_wrong_column_is_reported_and_not_converted() {
        let base = Config::default_config().volume;

        let mut cfg = base.clone();
        cfg.value_column = "WEPL".into();
        let err = fixture(&cfg, None).err().unwrap();
        assert!(err.contains("no column 'WEPL'"), "{err}");

        // The iteration column as Y: the header then announces 2 voxels
        // along Y, and the entries of an iteration do not make that grid.
        let mut cfg = base.clone();
        cfg.y_column = "It".into();
        let err = fixture(&cfg, None).err().unwrap();
        assert!(err.contains("announces 4 x 2 x 5 = 40 voxels"), "{err}");

        // X and Y swapped is a consistent file - the header is swapped with
        // the indices - and reads as the transposed grid.
        let mut cfg = base.clone();
        cfg.x_column = "Y".into();
        cfg.y_column = "X".into();
        let vol = fixture(&cfg, None).unwrap();
        assert_eq!(vol.dims, [3, 4, 5]);

        // The RSP as an index: 0.2 voxels.
        let mut cfg = base.clone();
        cfg.z_column = "RSP".into();
        let err = fixture(&cfg, None).err().unwrap();
        assert!(err.contains("0.2 voxels along RSP"), "{err}");

        // A column that is not the iteration.
        let mut cfg = base;
        cfg.iteration_column = "RSP".into();
        let err = fixture(&cfg, None).err().unwrap();
        assert!(err.contains("is not an iteration number"), "{err}");
    }

    #[test]
    fn the_native_thickness_copies_the_voxels() {
        let (w, left) = slabs(150, 2.0, 2.0).unwrap();
        assert_eq!(w.len(), 150);
        assert!(w.iter().enumerate().all(|(k, w)| w == &[(k, 1.0)]));
        assert_eq!(left, 0.0);
        // Also when the voxel size is not a binary fraction.
        let (w, left) = slabs(7, 0.3, 0.3).unwrap();
        assert!(w.iter().enumerate().all(|(k, w)| w == &[(k, 1.0)]));
        assert_eq!(left, 0.0);
    }

    #[test]
    fn thicker_slices_average_by_overlap() {
        // Twice the voxel: two halves.
        let (w, left) = slabs(150, 2.0, 4.0).unwrap();
        assert_eq!(w.len(), 75);
        assert_eq!(w[3], [(6, 0.5), (7, 0.5)]);
        assert_eq!(left, 0.0);

        // 2 mm voxels in 3 mm slices: 2/3 + 1/3, then 1/3 + 2/3.
        let (w, left) = slabs(150, 2.0, 3.0).unwrap();
        assert_eq!(w.len(), 100);
        let close = |a: &[(usize, f64)], b: &[(usize, f64)]| {
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|(a, b)| a.0 == b.0 && (a.1 - b.1).abs() < 1e-12)
        };
        assert!(
            close(&w[0], &[(0, 2.0 / 3.0), (1, 1.0 / 3.0)]),
            "{:?}",
            w[0]
        );
        assert!(
            close(&w[1], &[(1, 1.0 / 3.0), (2, 2.0 / 3.0)]),
            "{:?}",
            w[1]
        );
        assert!(close(&w[99], &[(148, 1.0 / 3.0), (149, 2.0 / 3.0)]));
        assert_eq!(left, 0.0);
        for w in &w {
            assert!((w.iter().map(|(_, p)| p).sum::<f64>() - 1.0).abs() < 1e-12);
        }

        // What does not fill a slice is left over, not squeezed in.
        let (w, left) = slabs(3, 2.0, 4.0).unwrap();
        assert_eq!(w, [vec![(0, 0.5), (1, 0.5)]]);
        assert_eq!(left, 2.0);
        let (w, left) = slabs(150, 2.0, 7.0).unwrap();
        assert_eq!(w.len(), 42);
        assert!((left - 6.0).abs() < 1e-9, "{left}");
    }

    #[test]
    fn thinner_slices_repeat_voxels() {
        let (w, left) = slabs(3, 2.0, 1.0).unwrap();
        assert_eq!(
            w,
            [0, 0, 1, 1, 2, 2].map(|j| vec![(j, 1.0)]),
            "no interpolation"
        );
        assert_eq!(left, 0.0);
    }

    #[test]
    fn an_impossible_thickness_is_refused() {
        assert!(
            slabs(3, 2.0, 6.5)
                .unwrap_err()
                .contains("more than the volume")
        );
        assert!(slabs(150, 2.0, 0.01).unwrap_err().contains("30000 slices"));
        assert!(slabs(3, 2.0, f64::NAN).is_err());
        assert!(slabs(3, 2.0, -2.0).is_err());
        // All of the volume in one slice is fine.
        assert_eq!(slabs(3, 2.0, 6.0).unwrap().0.len(), 1);
    }

    #[test]
    fn the_default_layout_is_a_transverse_image_seen_from_the_feet() {
        // X to the left, Y to the head, Z to the back; slices along Y.
        let cfg = Config::default_config().volume;
        let s = slice(&labelled([4, 3, 5]), &cfg, 0.0).unwrap();
        assert_eq!((s.cols, s.rows, s.count), (4, 5, 3));
        assert_eq!(s.orientation, [1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        assert_eq!((s.thickness_mm, s.pixel_mm, s.leftover_mm), (2.0, 2.0, 0.0));
        for k in 0..3 {
            for r in 0..5 {
                for c in 0..4 {
                    // Columns are x, rows are z (the front, z = 0, on top),
                    // slices are y.
                    let expected = (100 * c + 10 * k + r) as f32;
                    assert_eq!(s.data[(k * 5 + r) * 4 + c], expected, "{k} {r} {c}");
                }
            }
        }
        // First pixel: x = 0 and z = 0, both 3 mm on the negative side;
        // slices from y = -3 mm upwards.
        assert_eq!(
            s.positions,
            [[-3.0, -3.0, -3.0], [-3.0, -3.0, -1.0], [-3.0, -3.0, 1.0]]
        );
    }

    #[test]
    fn a_grid_with_z_to_the_front_is_turned_to_the_same_view() {
        // The IEC patient system: the front is the highest z, and still on top.
        let mut cfg = Config::default_config().volume;
        cfg.patient_axes = [Direction::L, Direction::S, Direction::A];
        let s = slice(&labelled([4, 3, 5]), &cfg, 0.0).unwrap();
        assert_eq!(s.orientation, [1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        assert_eq!(s.data[0], 4.0);
        assert_eq!(s.data[4 * 4], 0.0);
        // z = 4 is 5 mm to the front, which is -5 in DICOM.
        assert_eq!(s.positions[0], [-3.0, -5.0, -3.0]);
    }

    #[test]
    fn every_pixel_is_where_its_voxel_is_for_every_orientation() {
        use Direction::*;
        let vol = labelled([4, 3, 5]);
        let mut cfg = Config::default_config().volume;
        let mut checked = 0;
        for lr in [L, R] {
            for ap in [A, P] {
                for si in [S, I] {
                    for order in [
                        [0, 1, 2],
                        [0, 2, 1],
                        [1, 0, 2],
                        [1, 2, 0],
                        [2, 0, 1],
                        [2, 1, 0],
                    ] {
                        let on = [lr, ap, si];
                        cfg.patient_axes = order.map(|i| on[i]);
                        for axis in [Axis::X, Axis::Y, Axis::Z] {
                            cfg.slice_axis = axis;
                            check_geometry(&vol, &cfg);
                            checked += 1;
                        }
                    }
                }
            }
        }
        assert_eq!(checked, 48 * 3);
    }

    /// The patient position DICOM gives a pixel - Image Position plus rows
    /// and columns along Image Orientation - has to be the position of the
    /// voxel the pixel value came from, computed from the grid alone.
    fn check_geometry(vol: &Volume, cfg: &VolumeCfg) {
        let what = format!("{:?} slices along {:?}", cfg.patient_axes, cfg.slice_axis);
        let s = slice(vol, cfg, 0.0).unwrap();
        let dirs = cfg.patient_axes.map(|d| d.vector());
        let (across, down) = (&s.orientation[..3], &s.orientation[3..]);

        // The conventional view of each plane.
        match cfg.patient_axes[cfg.slice_axis.index()].patient_axis() {
            2 => assert_eq!(s.orientation, [1.0, 0.0, 0.0, 0.0, 1.0, 0.0], "{what}"),
            1 => assert_eq!(s.orientation, [1.0, 0.0, 0.0, 0.0, 0.0, -1.0], "{what}"),
            _ => assert_eq!(s.orientation, [0.0, 1.0, 0.0, 0.0, 0.0, -1.0], "{what}"),
        }
        assert_eq!(s.count * s.rows * s.cols, vol.data.len(), "{what}");

        let mut seen = vec![false; vol.data.len()];
        for k in 0..s.count {
            for r in 0..s.rows {
                for c in 0..s.cols {
                    let label = s.data[(k * s.rows + r) * s.cols + c] as usize;
                    let voxel = [label / 100, label / 10 % 10, label % 10];
                    let n = (voxel[0] * vol.dims[1] + voxel[1]) * vol.dims[2] + voxel[2];
                    assert!(!seen[n], "{what}: voxel {voxel:?} twice");
                    seen[n] = true;
                    for i in 0..3 {
                        let dicom = s.positions[k][i]
                            + c as f64 * s.pixel_mm * across[i]
                            + r as f64 * s.pixel_mm * down[i];
                        let grid: f64 = (0..3)
                            .map(|a| {
                                dirs[a][i] * (vol.edge_mm + (voxel[a] as f64 + 0.5) * vol.voxel_mm)
                            })
                            .sum();
                        assert!(
                            (dicom - grid).abs() < 1e-9,
                            "{what}: voxel {voxel:?} at slice {k} row {r} column {c}: \
                             {dicom} != {grid} on patient axis {i}"
                        );
                    }
                }
            }
        }
        assert!(seen.iter().all(|s| *s), "{what}");
    }

    #[test]
    fn slices_can_be_cut_along_any_axis_and_averaged() {
        let mut cfg = Config::default_config().volume;
        cfg.slice_axis = Axis::Z;
        // Slices along Z (front-back): a coronal view, x across, y up.
        let s = slice(&labelled([4, 3, 5]), &cfg, 4.0).unwrap();
        assert_eq!((s.cols, s.rows, s.count), (4, 3, 2));
        assert_eq!(s.orientation, [1.0, 0.0, 0.0, 0.0, 0.0, -1.0]);
        assert_eq!(s.leftover_mm, 2.0);
        // z = 0 and 1 averaged: 0.5; the top row is the head, y = 2.
        assert_eq!(s.data[0], 20.5);
        assert_eq!(s.data[(3 + 2) * 4 + 3], 302.5);
        // Middle of the slice: -4 + 2 mm along Z, which points to the back.
        assert_eq!(s.positions[0], [-3.0, -2.0, 1.0]);
        assert_eq!(s.positions[1], [-3.0, 2.0, 1.0]);
    }
}
