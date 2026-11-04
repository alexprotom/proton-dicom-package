//! The object hull (`Hull.root`, `MakeHull.C`): for every voxel of the
//! reconstruction volume, 0 inside the object and otherwise the distance to
//! it in voxel layers (26-neighbourhood), -1 where unreachable. `EntryExit`
//! uses it to find where a track enters and leaves the object, `VoxelChord`
//! to restrict the solver to the object.
//!
//! Files: the native binary form (magic `PDPHULL1`, three u32 bin counts,
//! f64 voxel size, f64 y origin, then one i16 per voxel in x-major order), or
//! a table export of `Hull.root` (columns `X Y Z hull`; the first two rows
//! hold the bin counts with the voxel size and the y origin in `hull`).

use crate::table::Table;
use std::collections::VecDeque;
use std::io::{BufWriter, Read, Write};
use std::path::Path;

pub const HULL_MAGIC: &[u8; 8] = b"PDPHULL1";

#[derive(Debug, Clone, PartialEq)]
pub struct HullVolume {
    pub bins_x: usize,
    pub bins_y: usize,
    pub bins_z: usize,
    /// Voxel size (cm).
    pub pixel_size: f64,
    /// y of the lower edge of the volume (cm); x and z are centred on 0.
    pub ylow: f64,
    /// Layer per voxel, index `x * bins_y * bins_z + y * bins_z + z`.
    pub layer: Vec<i16>,
}

impl HullVolume {
    pub fn len(&self) -> usize {
        self.bins_x * self.bins_y * self.bins_z
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn xlow(&self) -> f64 {
        -0.5 * self.bins_x as f64 * self.pixel_size
    }

    pub fn zlow(&self) -> f64 {
        -0.5 * self.bins_z as f64 * self.pixel_size
    }

    #[inline]
    pub fn index(&self, x: usize, y: usize, z: usize) -> usize {
        (x * self.bins_y + y) * self.bins_z + z
    }

    #[inline]
    pub fn get(&self, x: usize, y: usize, z: usize) -> i16 {
        self.layer[self.index(x, y, z)]
    }

    /// Voxel indices of a point, or None outside the volume.
    #[inline]
    pub fn voxel_of(&self, x: f64, y: f64, z: f64) -> Option<(usize, usize, usize)> {
        let ix = ((x - self.xlow()) / self.pixel_size).floor();
        let iy = ((y - self.ylow) / self.pixel_size).floor();
        let iz = ((z - self.zlow()) / self.pixel_size).floor();
        if ix >= 0.0
            && ix < self.bins_x as f64
            && iy >= 0.0
            && iy < self.bins_y as f64
            && iz >= 0.0
            && iz < self.bins_z as f64
        {
            Some((ix as usize, iy as usize, iz as usize))
        } else {
            None
        }
    }

    pub fn read(path: &Path) -> Result<HullVolume, String> {
        let bytes =
            std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        if bytes.starts_with(HULL_MAGIC) {
            HullVolume::from_binary(&bytes[..]).map_err(|e| format!("{}: {e}", path.display()))
        } else {
            let t = Table::read(path)?;
            HullVolume::from_table(&t).map_err(|e| format!("{}: {e}", path.display()))
        }
    }

    fn from_binary(mut r: impl Read) -> Result<HullVolume, String> {
        let mut magic = [0u8; 8];
        r.read_exact(&mut magic).map_err(|e| e.to_string())?;
        let mut b4 = [0u8; 4];
        let mut u32_ = |r: &mut dyn Read| -> Result<u32, String> {
            r.read_exact(&mut b4).map_err(|e| e.to_string())?;
            Ok(u32::from_le_bytes(b4))
        };
        let bins_x = u32_(&mut r)? as usize;
        let bins_y = u32_(&mut r)? as usize;
        let bins_z = u32_(&mut r)? as usize;
        let mut b8 = [0u8; 8];
        r.read_exact(&mut b8).map_err(|e| e.to_string())?;
        let pixel_size = f64::from_le_bytes(b8);
        r.read_exact(&mut b8).map_err(|e| e.to_string())?;
        let ylow = f64::from_le_bytes(b8);
        let n = bins_x * bins_y * bins_z;
        let mut bytes = vec![0u8; n * 2];
        r.read_exact(&mut bytes).map_err(|e| {
            format!("truncated hull ({bins_x} x {bins_y} x {bins_z} voxels expected): {e}")
        })?;
        let layer = bytes
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect();
        Ok(HullVolume {
            bins_x,
            bins_y,
            bins_z,
            pixel_size,
            ylow,
            layer,
        })
    }

    pub fn write(&self, path: &Path) -> Result<(), String> {
        let f = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut w = BufWriter::with_capacity(1 << 20, f);
        let r = (|| -> std::io::Result<()> {
            w.write_all(HULL_MAGIC)?;
            for b in [self.bins_x, self.bins_y, self.bins_z] {
                w.write_all(&(b as u32).to_le_bytes())?;
            }
            w.write_all(&self.pixel_size.to_le_bytes())?;
            w.write_all(&self.ylow.to_le_bytes())?;
            for v in &self.layer {
                w.write_all(&v.to_le_bytes())?;
            }
            w.flush()
        })();
        r.map_err(|e| format!("writing {}: {e}", path.display()))
    }

    /// The layout of `Hull.root`: two header rows, then one row per voxel.
    pub fn from_table(t: &Table) -> Result<HullVolume, String> {
        let cx = t.column_index("X").ok_or("no column X")?;
        let cy = t.column_index("Y").ok_or("no column Y")?;
        let cz = t.column_index("Z").ok_or("no column Z")?;
        let ch = t.column_index("hull").ok_or("no column hull")?;
        if t.rows < 2 {
            return Err("a hull table needs the two header rows".into());
        }
        let bins_x = t.get(0, cx) as usize;
        let bins_y = t.get(0, cy) as usize;
        let bins_z = t.get(0, cz) as usize;
        let pixel_size = t.get(0, ch) as f64;
        let ylow = t.get(1, ch) as f64;
        let n = bins_x * bins_y * bins_z;
        if n == 0 || pixel_size <= 0.0 {
            return Err("invalid hull header rows".into());
        }
        let mut v = HullVolume {
            bins_x,
            bins_y,
            bins_z,
            pixel_size,
            ylow,
            layer: vec![-1; n],
        };
        for r in 2..t.rows {
            let (x, y, z) = (
                t.get(r, cx) as usize,
                t.get(r, cy) as usize,
                t.get(r, cz) as usize,
            );
            if x >= bins_x || y >= bins_y || z >= bins_z {
                return Err(format!("row {r}: voxel ({x}, {y}, {z}) outside the volume"));
            }
            let i = v.index(x, y, z);
            v.layer[i] = t.get(r, ch) as i16;
        }
        Ok(v)
    }

    pub fn to_table(&self) -> Table {
        let mut t = Table::new(&["X", "Y", "Z", "hull"]);
        let (bx, by, bz) = (self.bins_x as f32, self.bins_y as f32, self.bins_z as f32);
        t.push_row(&[bx, by, bz, self.pixel_size as f32]);
        t.push_row(&[bx, by, bz, self.ylow as f32]);
        for x in 0..self.bins_x {
            for y in 0..self.bins_y {
                for z in 0..self.bins_z {
                    t.push_row(&[x as f32, y as f32, z as f32, self.get(x, y, z) as f32]);
                }
            }
        }
        t
    }
}

/// `MakeHull`: the hull of an RSP volume. Voxels with RSP above `cut` form
/// the object; voxels of the object with fewer than three of their six face
/// neighbours in the object are pruned (repeatedly, until stable); then the
/// remaining voxels are layered by their distance to the object. The outer
/// shell of the volume is never part of the object.
pub fn make_hull(
    bins: [usize; 3],
    pixel_size: f64,
    ylow: f64,
    rsp: &[f32],
    cut: f32,
) -> HullVolume {
    let [bx, by, bz] = bins;
    assert_eq!(rsp.len(), bx * by * bz);
    let mut v = HullVolume {
        bins_x: bx,
        bins_y: by,
        bins_z: bz,
        pixel_size,
        ylow,
        layer: vec![-1; bx * by * bz],
    };
    if bx < 3 || by < 3 || bz < 3 {
        return v;
    }
    let idx = |x: usize, y: usize, z: usize| (x * by + y) * bz + z;
    let interior = |x: usize, y: usize, z: usize| {
        x >= 1 && x < bx - 1 && y >= 1 && y < by - 1 && z >= 1 && z < bz - 1
    };
    for x in 1..bx - 1 {
        for y in 1..by - 1 {
            for z in 1..bz - 1 {
                if rsp[idx(x, y, z)] > cut {
                    v.layer[idx(x, y, z)] = 0;
                }
            }
        }
    }

    // prune object voxels with fewer than three face neighbours in the object
    // (the result does not depend on the order of removal)
    let faces = |x: usize, y: usize, z: usize| {
        [
            (x - 1, y, z),
            (x + 1, y, z),
            (x, y - 1, z),
            (x, y + 1, z),
            (x, y, z - 1),
            (x, y, z + 1),
        ]
    };
    let sides = |layer: &[i16], x: usize, y: usize, z: usize| {
        faces(x, y, z)
            .iter()
            .filter(|&&(a, b, c)| layer[idx(a, b, c)] == 0)
            .count()
    };
    let mut queue: VecDeque<(usize, usize, usize)> = VecDeque::new();
    for x in 1..bx - 1 {
        for y in 1..by - 1 {
            for z in 1..bz - 1 {
                if v.layer[idx(x, y, z)] == 0 && sides(&v.layer, x, y, z) < 3 {
                    queue.push_back((x, y, z));
                }
            }
        }
    }
    while let Some((x, y, z)) = queue.pop_front() {
        if v.layer[idx(x, y, z)] != 0 || sides(&v.layer, x, y, z) >= 3 {
            continue;
        }
        v.layer[idx(x, y, z)] = -1;
        for (a, b, c) in faces(x, y, z) {
            if interior(a, b, c) && v.layer[idx(a, b, c)] == 0 && sides(&v.layer, a, b, c) < 3 {
                queue.push_back((a, b, c));
            }
        }
    }

    // layers: breadth-first over the 26-neighbourhood from the object; only
    // interior voxels propagate (as in the original loops over 1 .. bins-1)
    let mut frontier: Vec<(usize, usize, usize)> = Vec::new();
    for x in 1..bx - 1 {
        for y in 1..by - 1 {
            for z in 1..bz - 1 {
                if v.layer[idx(x, y, z)] == 0 {
                    frontier.push((x, y, z));
                }
            }
        }
    }
    let mut layer: i16 = 0;
    while !frontier.is_empty() {
        let mut next = Vec::new();
        for &(x, y, z) in &frontier {
            for a in x - 1..=x + 1 {
                for b in y - 1..=y + 1 {
                    for c in z - 1..=z + 1 {
                        let i = idx(a, b, c);
                        if v.layer[i] == -1 {
                            v.layer[i] = layer + 1;
                            if interior(a, b, c) {
                                next.push((a, b, c));
                            }
                        }
                    }
                }
            }
        }
        frontier = next;
        layer += 1;
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ball(n: usize, r: f64) -> Vec<f32> {
        let c = (n as f64 - 1.0) / 2.0;
        let mut v = vec![0.0f32; n * n * n];
        for x in 0..n {
            for y in 0..n {
                for z in 0..n {
                    let d =
                        ((x as f64 - c).powi(2) + (y as f64 - c).powi(2) + (z as f64 - c).powi(2))
                            .sqrt();
                    if d <= r {
                        v[(x * n + y) * n + z] = 1.0;
                    }
                }
            }
        }
        v
    }

    #[test]
    fn a_ball_gets_zero_inside_and_growing_layers_outside() {
        let n = 21;
        let h = make_hull([n, n, n], 0.1, -1.05, &ball(n, 5.0), 0.5);
        assert_eq!(h.get(10, 10, 10), 0);
        // the six poles of the discretised ball have a single face
        // neighbour and are pruned; the layers count from there
        assert_eq!(h.get(10, 10, 14), 0);
        assert_eq!(h.get(10, 10, 15), 1);
        assert_eq!(h.get(10, 10, 16), 2);
        assert_eq!(h.get(10, 10, 17), 3);
        // Chebyshev distance: diagonal neighbours are in layer 1 too
        assert_eq!(h.get(13, 13, 10), 0);
        assert_eq!(h.get(14, 14, 10), 1);
        assert_eq!(h.get(15, 15, 10), 2);
        // the far corner is reached, with the largest layer
        let corner = h.get(0, 0, 0);
        assert!(corner > 5, "{corner}");
        assert!(h.layer.iter().all(|&l| l >= 0));
        assert_eq!(h.layer.iter().max().copied().unwrap(), corner);
    }

    #[test]
    fn thin_protrusions_are_pruned() {
        let n = 15;
        let mut v = ball(n, 4.0);
        // a one-voxel spike sticking out along +z: two neighbours at most
        for z in 11..14 {
            v[(7 * n + 7) * n + z] = 1.0;
        }
        let h = make_hull([n, n, n], 0.1, 0.0, &v, 0.5);
        // the spike goes, and so does the ball's own tip voxel it hung on,
        // which has only one face neighbour left
        assert!(h.get(7, 7, 13) > 0);
        assert!(h.get(7, 7, 12) > 0);
        assert!(h.get(7, 7, 11) > 0);
        assert_eq!(h.get(7, 7, 10), 0);
    }

    #[test]
    fn round_trips_through_binary_and_table() {
        let n = 7;
        let h = make_hull([n, n, n], 0.2, -0.7, &ball(n, 2.0), 0.5);
        let dir = std::env::temp_dir().join(format!("pct-recon-hull-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("hull.bin");
        h.write(&p).unwrap();
        assert_eq!(HullVolume::read(&p).unwrap(), h);
        let p = dir.join("hull.txt");
        h.to_table().write_text(&p).unwrap();
        let back = HullVolume::read(&p).unwrap();
        assert_eq!(back.layer, h.layer);
        assert_eq!((back.bins_x, back.bins_y, back.bins_z), (7, 7, 7));
        assert!((back.pixel_size - 0.2).abs() < 1e-6 && (back.ylow + 0.7).abs() < 1e-6);
        assert_eq!(h.voxel_of(0.0, 0.0, 0.0), Some((3, 3, 3)));
        assert_eq!(h.voxel_of(-0.7, 0.0, 0.0), Some((0, 3, 3)));
        assert_eq!(h.voxel_of(-0.71, 0.0, 0.0), None);
        assert_eq!(h.voxel_of(0.0, 0.75, 0.0), None);
    }
}
