//! `Save_MLP_steps`: the most likely path of every filtered event as a
//! polyline in the reconstruction (object) frame, one point per step inside
//! the object plus the entry and exit points and one point near each
//! tracker. Events can be split into interleaved blocks that are
//! reconstructed independently.
//!
//! File format (magic `PDPMLP01`): u64 track count, then per track f32 WEPL,
//! f32 angle, u32 point count and the points as f32 x, y, z. The original
//! `MLP_steps_<block>.root` layout (x:y:z with a `-99, wepl, angle` row
//! before each track) is available as a table through [`MlpSteps::to_table`].

use crate::config::Context;
use crate::filter::FilteredEvents;
use crate::rng::Rng;
use crate::scatter::mlp_calc;
use crate::table::Table;
use rayon::prelude::*;
use std::io::{BufWriter, Read, Write};
use std::path::Path;

pub const MLP_MAGIC: &[u8; 8] = b"PDPMLP01";

#[derive(Debug, Clone, PartialEq)]
pub struct MlpTrack {
    pub wepl: f32,
    pub angle: f32,
    pub points: Vec<[f32; 3]>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MlpSteps {
    pub tracks: Vec<MlpTrack>,
}

/// Indices of the events of block `block` of `n_blocks` (interleaved, as
/// `entry = i * nBlocks + block`).
pub fn block_members(n_events: usize, block: usize, n_blocks: usize) -> Vec<usize> {
    (block..n_events).step_by(n_blocks).collect()
}

/// The MLP polylines of one block, in random order.
pub fn save_mlp_steps(
    ctx: &Context,
    fd: &FilteredEvents,
    block: usize,
    n_blocks: usize,
) -> MlpSteps {
    let g = &ctx.geometry;
    let rt = &ctx.range;
    let step = ctx.cfg.mlp.step_length_cm;
    let (xaxis, zaxis) = (ctx.cfg.angles.axis_x_cm, ctx.cfg.angles.axis_z_cm);
    let (sx, sy) = (g.source_distance_x_cm, g.source_distance_y_cm);
    let (zu, zd) = (g.upstream_tracker_z_cm, g.downstream_tracker_z_cm);
    let (z_ux, z_uy, z_dx, z_dy) = (g.z_ux(), g.z_uy(), g.z_dx(), g.z_dy());

    let mut order = block_members(fd.len(), block, n_blocks);
    let mut rng =
        Rng::new(ctx.cfg.tracker.seed ^ (block as u64 + 1).wrapping_mul(0xA076_1D64_78BD_642F));
    rng.shuffle(&mut order);

    let tracks: Vec<MlpTrack> = order
        .par_iter()
        .filter_map(|&i| {
            let en = ctx.entry_energy(fd.e0[i] as f64);
            if en == 0.0 {
                return None;
            }
            let (x0, y0, z0) = (fd.x0[i] as f64, fd.y0[i] as f64, fd.z0[i] as f64);
            let (x2, y2, z2) = (fd.x2[i] as f64, fd.y2[i] as f64, fd.z2[i] as f64);
            let (xd, yd) = (fd.xd[i] as f64, fd.yd[i] as f64);
            let wepl = fd.wepl[i] as f64;
            let angle = fd.angle[i] as f64;
            let (sinth, costh) = angle.to_radians().sin_cos();

            let mut pts: Vec<[f64; 3]> = Vec::new();
            let z_first = zu + 1.0;
            let z_last = zd - 1.0;
            if (z0 - zu).abs() < 0.001 {
                // no entry: a straight line through the trackers
                let tan_x = (xd - x0) / (z_dx - z_ux);
                let tan_y = (yd - y0) / (z_dy - z_uy);
                let xa = x0 + tan_x * (z_first - z_ux);
                let ya = y0 + tan_y * (z_first - z_uy);
                pts.push([xa, ya, z_first]);
                pts.push([
                    xa + tan_x * (z_last - z_first),
                    ya + tan_y * (z_last - z_first),
                    z_last,
                ]);
            } else {
                // entry direction from the virtual source (as the original,
                // with the upstream plane distance), exit direction towards
                // the downstream hit
                let tan_x0 = x0 / (sx + z_ux);
                let tan_y0 = y0 / (sy + z_uy);
                let tan_x2 = (xd - x2) / (z_dx - z2);
                let tan_y2 = (yd - y2) / (z_dy - z2);
                let mlp = mlp_calc(
                    rt,
                    x0,
                    y0,
                    z0,
                    tan_x0.atan(),
                    tan_y0.atan(),
                    x2,
                    y2,
                    z2,
                    tan_x2.atan(),
                    tan_y2.atan(),
                    en,
                    wepl,
                    step,
                );
                pts.push([
                    x0 * (sx + z_first) / (sx + z0),
                    y0 * (sy + z_first) / (sy + z0),
                    z_first,
                ]);
                pts.push([x0, y0, z0]);
                pts.extend(mlp);
                pts.push([x2, y2, z2]);
                pts.push([
                    x2 + tan_x2 * (z_last - z2),
                    y2 + tan_y2 * (z_last - z2),
                    z_last,
                ]);
            }
            let points = pts
                .iter()
                .map(|&[x, y, z]| {
                    let (xo, zo) =
                        crate::entry_exit::to_object_frame(x, z, xaxis, zaxis, sinth, costh);
                    [xo as f32, y as f32, zo as f32]
                })
                .collect();
            Some(MlpTrack {
                wepl: wepl as f32,
                angle: angle as f32,
                points,
            })
        })
        .collect();
    MlpSteps { tracks }
}

impl MlpSteps {
    pub fn write(&self, path: &Path) -> Result<(), String> {
        let f = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut w = BufWriter::with_capacity(1 << 20, f);
        let r = (|| -> std::io::Result<()> {
            w.write_all(MLP_MAGIC)?;
            w.write_all(&(self.tracks.len() as u64).to_le_bytes())?;
            for t in &self.tracks {
                w.write_all(&t.wepl.to_le_bytes())?;
                w.write_all(&t.angle.to_le_bytes())?;
                w.write_all(&(t.points.len() as u32).to_le_bytes())?;
                for p in &t.points {
                    for v in p {
                        w.write_all(&v.to_le_bytes())?;
                    }
                }
            }
            w.flush()
        })();
        r.map_err(|e| format!("writing {}: {e}", path.display()))
    }

    pub fn read(path: &Path) -> Result<MlpSteps, String> {
        let bytes =
            std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        if bytes.starts_with(MLP_MAGIC) {
            MlpSteps::from_binary(&bytes[..]).map_err(|e| format!("{}: {e}", path.display()))
        } else {
            MlpSteps::from_table(&Table::read(path)?)
                .map_err(|e| format!("{}: {e}", path.display()))
        }
    }

    fn from_binary(mut r: impl Read) -> Result<MlpSteps, String> {
        let mut magic = [0u8; 8];
        r.read_exact(&mut magic).map_err(|e| e.to_string())?;
        let mut b8 = [0u8; 8];
        r.read_exact(&mut b8).map_err(|e| e.to_string())?;
        let n = u64::from_le_bytes(b8) as usize;
        let mut b4 = [0u8; 4];
        let mut f32_ = |r: &mut dyn Read| -> Result<f32, String> {
            r.read_exact(&mut b4).map_err(|e| e.to_string())?;
            Ok(f32::from_le_bytes(b4))
        };
        let mut tracks = Vec::with_capacity(n.min(1 << 24));
        for _ in 0..n {
            let wepl = f32_(&mut r)?;
            let angle = f32_(&mut r)?;
            let np = f32_(&mut r)?.to_bits() as usize;
            let mut points = Vec::with_capacity(np);
            for _ in 0..np {
                points.push([f32_(&mut r)?, f32_(&mut r)?, f32_(&mut r)?]);
            }
            tracks.push(MlpTrack {
                wepl,
                angle,
                points,
            });
        }
        Ok(MlpSteps { tracks })
    }

    /// The original ntuple layout: columns x, y, z; before each track a row
    /// `-99, wepl, angle`.
    pub fn to_table(&self) -> Table {
        let mut t = Table::new(&["x", "y", "z"]);
        for tr in &self.tracks {
            t.push_row(&[-99.0, tr.wepl, tr.angle]);
            for p in &tr.points {
                t.push_row(p);
            }
        }
        t
    }

    pub fn from_table(t: &Table) -> Result<MlpSteps, String> {
        let (cx, cy, cz) = (
            t.column_index("x").ok_or("no column x")?,
            t.column_index("y").ok_or("no column y")?,
            t.column_index("z").ok_or("no column z")?,
        );
        let mut tracks: Vec<MlpTrack> = Vec::new();
        for r in 0..t.rows {
            let (x, y, z) = (t.get(r, cx), t.get(r, cy), t.get(r, cz));
            if x == -99.0 {
                tracks.push(MlpTrack {
                    wepl: y,
                    angle: z,
                    points: Vec::new(),
                });
            } else if let Some(last) = tracks.last_mut() {
                last.points.push([x, y, z]);
            } else {
                return Err(format!(
                    "row {r}: points before the first `-99` separator row"
                ));
            }
        }
        Ok(MlpSteps { tracks })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, Context};

    #[test]
    fn blocks_interleave() {
        assert_eq!(block_members(10, 0, 3), vec![0, 3, 6, 9]);
        assert_eq!(block_members(10, 2, 3), vec![2, 5, 8]);
        assert_eq!(block_members(2, 0, 1), vec![0, 1]);
    }

    fn context() -> Context {
        let cfg = Config::parse("[geometry]\nupstream_offset_x_cm = 0\nupstream_offset_y_cm = 0\ndownstream_offset_x_cm = 0\ndownstream_offset_y_cm = 0\n").unwrap();
        Context::new(cfg, Path::new(".")).unwrap()
    }

    #[test]
    fn a_central_track_becomes_points_on_the_axis_and_round_trips() {
        let ctx = context();
        let mut fd = FilteredEvents::default();
        // entered at z0 = -5, left at z2 = 5, straight along the axis, angle 90
        fd.e0.push(200.0);
        fd.x0.push(0.0);
        fd.y0.push(0.0);
        fd.z0.push(-5.0);
        fd.x2.push(0.0);
        fd.y2.push(0.0);
        fd.z2.push(5.0);
        fd.xd.push(0.0);
        fd.yd.push(0.0);
        fd.wepl.push(10.0);
        fd.angle.push(90.0);
        // and one that missed the object, at angle 0
        fd.e0.push(200.0);
        fd.x0.push(1.0);
        fd.y0.push(0.0);
        fd.z0.push(-26.0);
        fd.x2.push(0.0);
        fd.y2.push(0.0);
        fd.z2.push(0.0);
        fd.xd.push(1.0);
        fd.yd.push(0.0);
        fd.wepl.push(0.0);
        fd.angle.push(0.0);
        let m = save_mlp_steps(&ctx, &fd, 0, 1);
        assert_eq!(m.tracks.len(), 2);
        let central = m.tracks.iter().find(|t| t.wepl == 10.0).unwrap();
        // first point at z = Zu + 1, last at Zd - 1, 9 MLP steps in between
        assert_eq!(central.points.len(), 2 + 9 + 2);
        // the object frame is rotated by 90 degrees: z -> x
        let p = central.points[0];
        assert!((p[0] - 25.0).abs() < 1e-4 && p[2].abs() < 1e-4, "{p:?}");
        let p = central.points[12];
        assert!((p[0] + 25.0).abs() < 1e-4, "{p:?}");
        let miss = m.tracks.iter().find(|t| t.wepl == 0.0).unwrap();
        assert_eq!(miss.points.len(), 2);
        assert!((miss.points[0][0] - 1.0).abs() < 1e-6 && (miss.points[0][2] + 25.0).abs() < 1e-6);

        let dir = std::env::temp_dir().join(format!("pct-recon-mlp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("mlp.bin");
        m.write(&p).unwrap();
        assert_eq!(MlpSteps::read(&p).unwrap(), m);
        let p = dir.join("mlp.txt");
        m.to_table().write_text(&p).unwrap();
        assert_eq!(MlpSteps::read(&p).unwrap(), m);
    }
}
