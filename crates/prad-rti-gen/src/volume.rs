//! A reconstructed proton CT volume, read from the ROOT ntuple of the
//! reconstruction. `rds_pct_core::ctimage` cuts it into the slices of a DICOM
//! series.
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
use rds_pct_core::ctimage;
use rds_pct_core::rootfile::{Column, RootFile};
use std::collections::BTreeMap;
use std::io::{Read, Seek};
use std::path::Path;

/// Largest volume that is read: 2^28 voxels, 1 GiB of values.
const MAX_VOXELS: u64 = 1 << 28;
/// More iterations than this are not a reconstruction but a wrong column.
const MAX_ITERATIONS: usize = 10_000;
/// Entries read at a time.
const CHUNK: usize = 1 << 16;

pub struct Volume {
    /// The grid and the RSP of the chosen iteration. The macros' grid has
    /// one lower edge for all three axes.
    pub grid: ctimage::Volume,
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
        grid: ctimage::Volume {
            dims,
            voxel_mm,
            edge_mm: [edge_mm; 3],
            data,
        },
        entries: tree.entries,
        iterations,
        iteration,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, Unit};
    use std::io::Cursor;

    const FLUSHED: &[u8] = include_bytes!("../tests/data/rsp-4x3x5.root");

    fn fixture(cfg: &VolumeCfg, iteration: Option<i64>) -> Result<Volume, String> {
        let mut file = RootFile::new(Cursor::new(FLUSHED), FLUSHED.len() as u64)?;
        read_volume_from(&mut file, cfg, iteration)
    }

    #[test]
    fn reads_the_last_iteration_and_the_grid_from_the_header_entry() {
        let cfg = Config::default_config().volume;
        let vol = fixture(&cfg, None).unwrap();
        assert_eq!(vol.grid.dims, [4, 3, 5]);
        // 0.2 cm and -0.4 cm, as decimal numbers and not as the Float_t
        // nearest to them.
        assert_eq!(vol.grid.voxel_mm, 2.0);
        assert_eq!(vol.grid.edge_mm, [-4.0; 3]);
        assert_eq!((vol.iterations, vol.iteration), ((0, 2), 2));
        assert_eq!(vol.entries, 181);
        for x in 0..4 {
            for y in 0..3 {
                for z in 0..5 {
                    let expected = (f64::from(100 * x + 10 * y + z) / 1000.0 - 0.2) as f32;
                    assert_eq!(vol.grid.data[((x * 3 + y) * 5 + z) as usize], expected);
                }
            }
        }
    }

    #[test]
    fn another_iteration_can_be_chosen() {
        let cfg = Config::default_config().volume;
        let vol = fixture(&cfg, Some(1)).unwrap();
        assert_eq!(vol.iteration, 1);
        assert_eq!(vol.grid.data[0], 2.0);
        assert_eq!(vol.grid.data[59], 2.324);
        assert!(
            fixture(&cfg, Some(0))
                .unwrap()
                .grid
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
        assert_eq!((vol.grid.voxel_mm, vol.grid.edge_mm), (0.2, [-0.4; 3]));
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
        assert_eq!(vol.grid.dims, [3, 4, 5]);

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
}
