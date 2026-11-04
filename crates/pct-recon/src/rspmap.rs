//! The reconstructed volume: RSP and the last update (dV) per voxel for
//! every iteration (`RSP_<block>.root`, `Read_RSP.C`).
//!
//! File format (magic `PDPRSP01`): three u32 bin counts, f64 voxel size, f64
//! y origin, u32 iteration count, then per iteration the RSP and the dV of
//! every voxel as f32 (x-major order). The original ntuple layout
//! (`It:X:Y:Z:RSP:dev` with a header row) is available as a table.

use crate::config::Projection;
use crate::image::Map2;
use crate::table::Table;
use crate::voxel::Grid;
use std::io::{BufWriter, Read, Write};
use std::path::Path;

pub const RSP_MAGIC: &[u8; 8] = b"PDPRSP01";

#[derive(Debug, Clone, PartialEq)]
pub struct RspVolume {
    pub grid: Grid,
    /// `rsp[iteration][voxel]`.
    pub rsp: Vec<Vec<f32>>,
    /// `dev[iteration][voxel]`.
    pub dev: Vec<Vec<f32>>,
}

impl RspVolume {
    pub fn n_iterations(&self) -> usize {
        self.rsp.len()
    }

    /// Resolve an iteration request (-1 = last).
    pub fn iteration(&self, it: i64) -> Result<usize, String> {
        let n = self.n_iterations();
        if n == 0 {
            return Err("the RSP volume holds no iteration".into());
        }
        if it < 0 {
            return Ok(n - 1);
        }
        if it as usize >= n {
            return Err(format!(
                "iteration {it} requested, the file holds 0 .. {}",
                n - 1
            ));
        }
        Ok(it as usize)
    }

    pub fn write(&self, path: &Path) -> Result<(), String> {
        let f = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut w = BufWriter::with_capacity(1 << 20, f);
        let r = (|| -> std::io::Result<()> {
            w.write_all(RSP_MAGIC)?;
            for b in [self.grid.bins_x, self.grid.bins_y, self.grid.bins_z] {
                w.write_all(&(b as u32).to_le_bytes())?;
            }
            w.write_all(&self.grid.pixel_size.to_le_bytes())?;
            w.write_all(&self.grid.ylow.to_le_bytes())?;
            w.write_all(&(self.rsp.len() as u32).to_le_bytes())?;
            for it in 0..self.rsp.len() {
                for v in &self.rsp[it] {
                    w.write_all(&v.to_le_bytes())?;
                }
                for v in &self.dev[it] {
                    w.write_all(&v.to_le_bytes())?;
                }
            }
            w.flush()
        })();
        r.map_err(|e| format!("writing {}: {e}", path.display()))
    }

    pub fn read(path: &Path) -> Result<RspVolume, String> {
        let bytes =
            std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        if bytes.starts_with(RSP_MAGIC) {
            RspVolume::from_binary(&bytes[..]).map_err(|e| format!("{}: {e}", path.display()))
        } else {
            RspVolume::from_table(&Table::read(path)?)
                .map_err(|e| format!("{}: {e}", path.display()))
        }
    }

    fn from_binary(mut r: impl Read) -> Result<RspVolume, String> {
        let mut magic = [0u8; 8];
        r.read_exact(&mut magic).map_err(|e| e.to_string())?;
        let mut b4 = [0u8; 4];
        let mut b8 = [0u8; 8];
        let mut u32_ = |r: &mut dyn Read| -> Result<u32, String> {
            r.read_exact(&mut b4).map_err(|e| e.to_string())?;
            Ok(u32::from_le_bytes(b4))
        };
        let bins_x = u32_(&mut r)? as usize;
        let bins_y = u32_(&mut r)? as usize;
        let bins_z = u32_(&mut r)? as usize;
        r.read_exact(&mut b8).map_err(|e| e.to_string())?;
        let pixel_size = f64::from_le_bytes(b8);
        r.read_exact(&mut b8).map_err(|e| e.to_string())?;
        let ylow = f64::from_le_bytes(b8);
        let n_it = u32_(&mut r)? as usize;
        let grid = Grid {
            bins_x,
            bins_y,
            bins_z,
            pixel_size,
            ylow,
        };
        let n = grid.n_voxels();
        let mut rsp = Vec::with_capacity(n_it);
        let mut dev = Vec::with_capacity(n_it);
        let mut buf = vec![0u8; n * 4];
        for _ in 0..n_it {
            for target in [&mut rsp, &mut dev] {
                r.read_exact(&mut buf).map_err(|e| {
                    format!("truncated RSP file ({n_it} iterations of {n} voxels expected): {e}")
                })?;
                target.push(
                    buf.chunks_exact(4)
                        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                        .collect(),
                );
            }
        }
        Ok(RspVolume { grid, rsp, dev })
    }

    /// The layout of `RSP_<block>.root`: a header row (iteration count, bin
    /// counts, voxel size in `RSP`, y origin in `dev`), then one row per
    /// voxel and iteration.
    pub fn to_table(&self) -> Table {
        let mut t = Table::new(&["It", "X", "Y", "Z", "RSP", "dev"]);
        let g = &self.grid;
        t.push_row(&[
            self.n_iterations().saturating_sub(1) as f32,
            g.bins_x as f32,
            g.bins_y as f32,
            g.bins_z as f32,
            g.pixel_size as f32,
            g.ylow as f32,
        ]);
        for it in 0..self.n_iterations() {
            for vox in 0..g.n_voxels() {
                let (x, y, z) = g.coords(vox);
                t.push_row(&[
                    it as f32,
                    x as f32,
                    y as f32,
                    z as f32,
                    self.rsp[it][vox],
                    self.dev[it][vox],
                ]);
            }
        }
        t
    }

    pub fn from_table(t: &Table) -> Result<RspVolume, String> {
        let col = |n: &str| t.column_index(n).ok_or_else(|| format!("no column {n}"));
        let (ci, cx, cy, cz, cr, cd) = (
            col("It")?,
            col("X")?,
            col("Y")?,
            col("Z")?,
            col("RSP")?,
            col("dev")?,
        );
        if t.rows < 1 {
            return Err("empty RSP table".into());
        }
        let grid = Grid {
            bins_x: t.get(0, cx) as usize,
            bins_y: t.get(0, cy) as usize,
            bins_z: t.get(0, cz) as usize,
            pixel_size: t.get(0, cr) as f64,
            ylow: t.get(0, cd) as f64,
        };
        let n_it = t.get(0, ci) as usize + 1;
        let n = grid.n_voxels();
        if n == 0 || grid.pixel_size <= 0.0 {
            return Err("invalid RSP header row".into());
        }
        let mut rsp = vec![vec![0.0f32; n]; n_it];
        let mut dev = vec![vec![0.0f32; n]; n_it];
        for r in 1..t.rows {
            let x = t.get(r, cx) as usize;
            if x == grid.bins_x {
                continue; // another header row (concatenated blocks)
            }
            let it = t.get(r, ci) as usize;
            let (y, z) = (t.get(r, cy) as usize, t.get(r, cz) as usize);
            if it >= n_it || x > grid.bins_x || y >= grid.bins_y || z >= grid.bins_z {
                return Err(format!(
                    "row {r}: voxel ({x}, {y}, {z}) / iteration {it} outside the volume"
                ));
            }
            let v = grid.index(x, y, z);
            rsp[it][v] = t.get(r, cr);
            dev[it][v] = t.get(r, cd);
        }
        Ok(RspVolume { grid, rsp, dev })
    }

    /// Mean of several blocks (same grid and iteration count).
    pub fn average(blocks: &[RspVolume]) -> Result<RspVolume, String> {
        let first = blocks.first().ok_or("no RSP volume to average")?;
        for b in &blocks[1..] {
            if b.grid != first.grid || b.n_iterations() != first.n_iterations() {
                return Err("the RSP blocks differ in grid or iteration count".into());
            }
        }
        let n = first.grid.n_voxels();
        let k = blocks.len() as f32;
        let mut out = RspVolume {
            grid: first.grid,
            rsp: vec![vec![0.0; n]; first.n_iterations()],
            dev: vec![vec![0.0; n]; first.n_iterations()],
        };
        for b in blocks {
            for it in 0..b.n_iterations() {
                for v in 0..n {
                    out.rsp[it][v] += b.rsp[it][v] / k;
                    out.dev[it][v] += b.dev[it][v] / k;
                }
            }
        }
        Ok(out)
    }

    /// `Read_RSP`: the water-equivalent thickness (cm) map of one iteration,
    /// summed over slices `lo ..= hi` of the third axis; for a single slice
    /// (lo == hi) the RSP itself. With `dev` the dV map (plain sum).
    pub fn projection(&self, it: usize, proj: Projection, lo: usize, hi: usize, dev: bool) -> Map2 {
        let g = &self.grid;
        let (nt, nv) = match proj {
            Projection::Xy => (g.bins_x, g.bins_y),
            Projection::Zy => (g.bins_z, g.bins_y),
            Projection::Xz => (g.bins_x, g.bins_z),
        };
        let data = if dev { &self.dev[it] } else { &self.rsp[it] };
        let mut m = Map2::zeros(nt, nv);
        let scale = if dev || lo == hi { 1.0 } else { g.pixel_size };
        for i in 0..nt {
            for j in 0..nv {
                let mut s = 0.0;
                for k in lo..=hi {
                    let vox = match proj {
                        Projection::Xy => g.index(i, j, k),
                        Projection::Zy => g.index(k, j, i),
                        Projection::Xz => g.index(i, k, j),
                    };
                    s += data[vox] as f64;
                }
                m.set(i, j, s * scale);
            }
        }
        m
    }

    /// Number of slices of the summed axis of a projection.
    pub fn slices(&self, proj: Projection) -> usize {
        match proj {
            Projection::Xy => self.grid.bins_z,
            Projection::Zy => self.grid.bins_x,
            Projection::Xz => self.grid.bins_y,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn volume() -> RspVolume {
        let grid = Grid {
            bins_x: 3,
            bins_y: 2,
            bins_z: 4,
            pixel_size: 0.5,
            ylow: -0.5,
        };
        let n = grid.n_voxels();
        let rsp: Vec<Vec<f32>> = (0..2)
            .map(|it| (0..n).map(|v| (v as f32) * 0.01 + it as f32).collect())
            .collect();
        let dev: Vec<Vec<f32>> = (0..2)
            .map(|it| (0..n).map(|v| -(v as f32) * 0.001 - it as f32).collect())
            .collect();
        RspVolume { grid, rsp, dev }
    }

    #[test]
    fn round_trips_and_averages() {
        let v = volume();
        let dir = std::env::temp_dir().join(format!("pct-recon-rsp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("rsp.bin");
        v.write(&p).unwrap();
        assert_eq!(RspVolume::read(&p).unwrap(), v);
        let p = dir.join("rsp.txt");
        v.to_table().write_text(&p).unwrap();
        let back = RspVolume::read(&p).unwrap();
        assert_eq!(back.rsp, v.rsp);
        assert_eq!(back.dev, v.dev);
        assert_eq!(back.grid.bins_z, 4);
        let mut w = v.clone();
        w.rsp[0].iter_mut().for_each(|x| *x += 1.0);
        let a = RspVolume::average(&[v.clone(), w]).unwrap();
        assert!((a.rsp[0][5] - (v.rsp[0][5] + 0.5)).abs() < 1e-6);
        assert_eq!(a.rsp[1], v.rsp[1]);
        assert_eq!(v.iteration(-1).unwrap(), 1);
        assert!(v.iteration(2).is_err());
    }

    #[test]
    fn projections_sum_the_right_axis() {
        let v = volume();
        let g = v.grid;
        // xy: sum over z of RSP * pixel size
        let m = v.projection(0, Projection::Xy, 0, 3, false);
        assert_eq!((m.nx, m.ny), (3, 2));
        let want: f64 = (0..4)
            .map(|k| v.rsp[0][g.index(1, 1, k)] as f64)
            .sum::<f64>()
            * 0.5;
        assert!((m.get(1, 1) - want).abs() < 1e-6);
        // a single slice: the RSP
        let m = v.projection(1, Projection::Xz, 1, 1, false);
        assert_eq!((m.nx, m.ny), (3, 4));
        assert!((m.get(2, 3) - v.rsp[1][g.index(2, 1, 3)] as f64).abs() < 1e-6);
        // zy with dev: plain sum over x
        let m = v.projection(0, Projection::Zy, 0, 2, true);
        assert_eq!((m.nx, m.ny), (4, 2));
        let want: f64 = (0..3).map(|k| v.dev[0][g.index(k, 0, 2)] as f64).sum();
        assert!((m.get(2, 0) - want).abs() < 1e-6);
        assert_eq!(v.slices(Projection::Xz), 2);
    }
}
