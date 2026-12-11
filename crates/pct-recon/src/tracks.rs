//! The second step, `Save_MLP_steps.C`, and what `Read_MLP_steps.C` does
//! with its result: the most likely path of every particle of a block as a
//! polyline in the frame of the object, cut to the voxel grid and kept as
//! 16-bit numbers.
//!
//! A path runs from a point 1 cm downstream of the upstream tracker along
//! the line from the source, through the entry point, the MLP points every
//! `[mlp] step_cm` and the exit point, to a point 1 cm upstream of the
//! downstream tracker. Turned by the angle of the particle about the
//! rotation axis, it is cut where it enters and leaves the grid (with a
//! margin of 1 mm all round), and its points are rounded to a fixed unit:
//! a few hundred million particles have to fit into memory, and into the
//! GPU's (`Read_MLP_steps.C` keeps the points the same way with its option
//! 2, from which the margin also comes).

use crate::config::Config;
use crate::filter::Filtered;
use rds_pct_core::parallel;
use rds_pct_core::physics::{self, Hits, Path, Slab};
use std::ops::Range;

/// How far the grid may reach from the rotation axis, cm: what 16-bit
/// points in units of [`UNIT_CM`] can hold, less the margin.
pub const MAX_REACH_CM: f64 = 32.6;
/// The unit of the stored points: 10 micrometres, as `Read_MLP_steps.C`.
pub const UNIT_CM: f64 = 0.001;
/// The grid is widened by this on every side before a path is cut to it,
/// so that the walk starts outside the first voxel.
const MARGIN_CM: f64 = 0.1;
/// The ends of a path: this far inside the trackers.
const END_OFFSET_CM: f64 = 1.0;
/// A path whose entry point is this close to the upstream tracker went
/// straight (no object to speak of, see `Filter.C`).
const STRAIGHT_Z_CM: f64 = 0.001;
/// Particles a job traces.
const JOB: usize = 1 << 14;

/// The tracks of a block, in the order of the block.
#[derive(Debug, Default)]
pub struct Tracks {
    /// The points of track `k` are `points[start[k]..start[k + 1]]`.
    pub start: Vec<u32>,
    pub points: Vec<[i16; 3]>,
    /// WEPL of each track, cm.
    pub wepl: Vec<f32>,
}

impl Tracks {
    pub fn len(&self) -> usize {
        self.wepl.len()
    }

    /// No tracks: the start of the first one, at 0.
    pub fn new() -> Tracks {
        Tracks {
            start: vec![0],
            ..Tracks::default()
        }
    }

    /// Put the tracks of `other` after these.
    pub fn append(&mut self, other: &Tracks) -> Result<(), String> {
        let points = self.points.len() + other.points.len();
        if points > u32::MAX as usize {
            return Err(format!(
                "a block has {points} points, more than one block can hold: use more \
                 [mlp] blocks"
            ));
        }
        if self.start.is_empty() {
            self.start.push(0);
        }
        let base = self.points.len() as u32;
        self.start
            .extend(other.start.iter().skip(1).map(|s| base + s));
        self.points.extend_from_slice(&other.points);
        self.wepl.extend_from_slice(&other.wepl);
        Ok(())
    }

    /// The points of track `k`, in cm.
    pub fn points_of(&self, k: usize, out: &mut Vec<[f32; 3]>) {
        out.clear();
        let unit = UNIT_CM as f32;
        out.extend(
            self.points[self.start[k] as usize..self.start[k + 1] as usize]
                .iter()
                .map(|p| p.map(|v| f32::from(v) * unit)),
        );
    }
}

/// What became of the particles of a block.
#[derive(Debug, Default, Clone, Copy)]
pub struct Counts {
    pub tracks: u64,
    /// The path does not come near the grid.
    pub misses: u64,
    /// The path could not be computed (the particle would stop in the
    /// object, or the numbers do not make a path).
    pub no_path: u64,
}

impl Counts {
    pub fn add(&mut self, c: Counts) {
        self.tracks += c.tracks;
        self.misses += c.misses;
        self.no_path += c.no_path;
    }
}

/// The particles of block `block` of `blocks`: every `blocks`-th of the
/// filtered list, starting at `block` (the `i * nBlocks + block` of
/// `Save_MLP_steps.C`).
pub fn block_of(filtered: &Filtered, blocks: usize, block: usize) -> Vec<u32> {
    filtered
        .order
        .iter()
        .skip(block)
        .step_by(blocks)
        .copied()
        .collect()
}

/// Trace the particles `members` (indices into `filtered`) of a block.
pub fn trace(
    filtered: &Filtered,
    members: &[u32],
    cfg: &Config,
    threads: usize,
) -> Result<(Tracks, Counts), String> {
    let tracer = Tracer::new(cfg);
    let jobs = members.len().div_ceil(JOB);
    let parts = parallel::run(
        jobs,
        threads,
        || (Vec::new(), Vec::new()),
        |(path, clipped): &mut (Vec<[f64; 3]>, Vec<[f64; 3]>), job| {
            let mut part = Tracks::default();
            let mut counts = Counts::default();
            part.start.push(0);
            for &i in &members[job * JOB..((job + 1) * JOB).min(members.len())] {
                match tracer.path(filtered, i as usize, path) {
                    Ok(()) => {}
                    Err(_) => {
                        counts.no_path += 1;
                        continue;
                    }
                }
                tracer.clip(path, clipped);
                if clipped.len() < 2 {
                    counts.misses += 1;
                    continue;
                }
                for p in clipped.iter() {
                    part.points.push(p.map(|v| (v / UNIT_CM).round() as i16));
                }
                part.start.push(part.points.len() as u32);
                part.wepl.push(filtered.wepl[i as usize]);
                counts.tracks += 1;
            }
            Ok::<_, String>((part, counts))
        },
    )?;

    let points: usize = parts.iter().map(|(p, _)| p.points.len()).sum();
    let mut tracks = Tracks {
        start: Vec::with_capacity(members.len() + 1),
        points: Vec::with_capacity(points.min(u32::MAX as usize)),
        wepl: Vec::with_capacity(members.len()),
    };
    tracks.start.push(0);
    let mut counts = Counts::default();
    for (part, c) in parts {
        tracks.append(&part)?;
        counts.add(c);
    }
    Ok((tracks, counts))
}

/// Trace the particles `members` of a block subset by subset for OS-SART:
/// the particles of projection p (counted from 0 in the turn) go into
/// subset `p % subsets`. The tracks come out subset after subset; with
/// them the range of tracks of every subset.
pub fn trace_subsets(
    filtered: &Filtered,
    members: &[u32],
    cfg: &Config,
    subsets: usize,
    threads: usize,
) -> Result<(Tracks, Counts, Vec<Range<usize>>), String> {
    let turn = cfg.angles.turn();
    let mut groups = vec![Vec::new(); subsets];
    for &i in members {
        let bin = turn.bin(f64::from(filtered.angle[i as usize])).unwrap_or(0);
        groups[usize::from(bin) % subsets].push(i);
    }
    let mut tracks = Tracks::new();
    let mut counts = Counts::default();
    let mut parts = Vec::with_capacity(subsets);
    for group in groups {
        let first = tracks.len();
        let (t, c) = trace(filtered, &group, cfg, threads)?;
        tracks.append(&t)?;
        counts.add(c);
        parts.push(first..tracks.len());
    }
    Ok((tracks, counts, parts))
}

/// Everything a path needs that is the same for all particles.
struct Tracer {
    setup: physics::Setup,
    /// z of the upstream tracker (its middle, as `Filter.C` writes it for a
    /// straight track) and of the two tracker layers.
    upstream_z: f64,
    downstream_z: f64,
    range_loss: f64,
    step: f64,
    axis_x: f64,
    axis_z: f64,
    /// The grid with its margin.
    low: [f64; 3],
    high: [f64; 3],
}

impl Tracer {
    fn new(cfg: &Config) -> Tracer {
        let (low, high) = cfg.box_cm();
        Tracer {
            setup: cfg.setup(),
            upstream_z: cfg.tracker.upstream_z_cm,
            downstream_z: cfg.tracker.downstream_z_cm,
            range_loss: cfg.beam.upstream_range_loss_cm,
            step: cfg.mlp.step_cm,
            axis_x: cfg.angles.axis_x_cm,
            axis_z: cfg.angles.axis_z_cm,
            low: low.map(|v| v - MARGIN_CM),
            high: high.map(|v| v + MARGIN_CM),
        }
    }

    /// The path of particle `i` in the frame of the object.
    fn path(&self, f: &Filtered, i: usize, out: &mut Vec<[f64; 3]>) -> Result<(), Path> {
        out.clear();
        let s = &self.setup;
        let v = |c: &Vec<f32>| f64::from(c[i]);
        let (x0, y0, z0) = (v(&f.x0), v(&f.y0), v(&f.z0));
        let (xd, yd) = (v(&f.xd), v(&f.yd));
        let first_z = self.upstream_z + END_OFFSET_CM;
        let last_z = self.downstream_z - END_OFFSET_CM;

        if (z0 - self.upstream_z).abs() < STRAIGHT_Z_CM {
            // No object: the line from the upstream hit (stored as the
            // entry point) to the downstream hit.
            let tan_x = (xd - x0) / (s.downstream_zx - s.upstream_zx);
            let tan_y = (yd - y0) / (s.downstream_zy - s.upstream_zy);
            let (x, y) = (
                x0 + tan_x * (first_z - s.upstream_zx),
                y0 + tan_y * (first_z - s.upstream_zy),
            );
            out.push([x, y, first_z]);
            out.push([
                x + tan_x * (last_z - first_z),
                y + tan_y * (last_z - first_z),
                last_z,
            ]);
        } else {
            let slab = Slab {
                x0,
                y0,
                z0,
                x2: v(&f.x2),
                y2: v(&f.y2),
                z2: v(&f.z2),
            };
            let Some(range) = physics::range_of(v(&f.energy)) else {
                return Err(Path::BeyondRange);
            };
            let range_in = range - self.range_loss;
            // Only the downstream hit enters the MLP: the direction of
            // entry comes from the source and the entry point.
            let hits = Hits {
                xu: x0,
                yu: y0,
                xd,
                yd,
            };
            out.push([
                x0 * (s.source_x + first_z) / (s.source_x + z0),
                y0 * (s.source_y + first_z) / (s.source_y + z0),
                first_z,
            ]);
            out.push([x0, y0, z0]);
            physics::mlp_steps(s, &hits, &slab, range_in, v(&f.wepl), self.step, out)?;
            out.push([slab.x2, slab.y2, slab.z2]);
            let tan_x = (xd - slab.x2) / (s.downstream_zx - slab.z2);
            let tan_y = (yd - slab.y2) / (s.downstream_zy - slab.z2);
            out.push([
                slab.x2 + tan_x * (last_z - slab.z2),
                slab.y2 + tan_y * (last_z - slab.z2),
                last_z,
            ]);
        }

        // Into the frame of the object: turned by the angle of the
        // particle about the rotation axis.
        let angle = v(&f.angle).to_radians();
        let (sin, cos) = angle.sin_cos();
        for p in out.iter_mut() {
            let (x, z) = (p[0] - self.axis_x, p[2] - self.axis_z);
            *p = [x * cos - z * sin, p[1], x * sin + z * cos];
        }
        if out.iter().flatten().all(|v| v.is_finite()) {
            Ok(())
        } else {
            Err(Path::NotFinite)
        }
    }

    /// The part of `path` inside the grid with its margin: from where it
    /// enters to where it first leaves. Empty when it never enters.
    fn clip(&self, path: &[[f64; 3]], out: &mut Vec<[f64; 3]>) {
        out.clear();
        for w in path.windows(2) {
            let Some((t0, t1)) = self.clip_segment(w[0], w[1]) else {
                if out.is_empty() {
                    continue;
                }
                break;
            };
            let at = |t: f64| std::array::from_fn(|c| w[0][c] + t * (w[1][c] - w[0][c]));
            if out.is_empty() {
                out.push(at(t0));
            }
            out.push(at(t1));
            if t1 < 1.0 {
                // Left the grid: a convex box is not entered again by a
                // path that keeps its direction, and if it were, the line
                // to the point of re-entry would cut through the grid.
                break;
            }
        }
    }

    /// Liang-Barsky: the part `t0..t1` of the segment `a`-`b` (`t` from 0
    /// at `a` to 1 at `b`) inside the box; `None` outside.
    fn clip_segment(&self, a: [f64; 3], b: [f64; 3]) -> Option<(f64, f64)> {
        let (mut t0, mut t1) = (0.0f64, 1.0f64);
        for c in 0..3 {
            let d = b[c] - a[c];
            if d == 0.0 {
                if a[c] < self.low[c] || a[c] > self.high[c] {
                    return None;
                }
                continue;
            }
            let (mut ta, mut tb) = ((self.low[c] - a[c]) / d, (self.high[c] - a[c]) / d);
            if ta > tb {
                std::mem::swap(&mut ta, &mut tb);
            }
            t0 = t0.max(ta);
            t1 = t1.min(tb);
            if t0 > t1 {
                return None;
            }
        }
        (t1 > t0).then_some((t0, t1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tracer(cfg: &Config) -> Tracer {
        Tracer::new(cfg)
    }

    /// A filtered particle of 200 MeV: through the middle, the slab of a
    /// WEPL of 10 cm around the axis, at `angle`.
    fn particle(cfg: &Config, wepl: f32, angle: f32) -> Filtered {
        let s = cfg.setup();
        let hits = Hits {
            xu: 0.0,
            yu: 0.0,
            xd: 0.0,
            yd: 0.0,
        };
        let range_in = physics::range_of(200.0).unwrap() - 0.5;
        let physics::Crossing::Slab(slab) =
            physics::crossing(&s, &hits, range_in, f64::from(wepl)).unwrap()
        else {
            panic!("no slab");
        };
        let one = |v: f64| vec![v as f32];
        Filtered {
            energy: vec![200.0],
            wepl: vec![wepl],
            angle: vec![angle],
            x0: one(slab.x0),
            y0: one(slab.y0),
            z0: one(slab.z0),
            x2: one(slab.x2),
            y2: one(slab.y2),
            z2: one(slab.z2),
            xd: vec![0.0],
            yd: vec![0.0],
            order: vec![0],
        }
    }

    #[test]
    fn a_straight_particle_has_a_straight_path_turned_by_its_angle() {
        let cfg = Config::default_config();
        let t = tracer(&cfg);
        let f = particle(&cfg, 10.0, 0.0);
        let mut path = Vec::new();
        t.path(&f, 0, &mut path).unwrap();
        // First and last near the trackers, entry and exit, 9 MLP points.
        assert_eq!(path.len(), 2 + 2 + 9);
        assert!(path.iter().all(|p| p[0].abs() < 1e-9 && p[1].abs() < 1e-9));
        assert_eq!(path[0][2], -28.0);
        assert!((path[1][2] + 5.0).abs() < 1e-6 && (path[11][2] - 5.0).abs() < 1e-6);
        assert!((path[2][2] - path[1][2] - 1.0).abs() < 1e-9);

        // At 90 degrees the beam runs along -x in the frame of the object.
        let f = particle(&cfg, 10.0, 90.0);
        t.path(&f, 0, &mut path).unwrap();
        assert!(
            (path[0][0] - 28.0).abs() < 1e-9 && path[0][2].abs() < 1e-9,
            "{:?}",
            path[0]
        );
    }

    #[test]
    fn a_path_is_cut_to_the_grid_with_its_margin() {
        let cfg = Config::default_config(); // 12 cm grid
        let t = tracer(&cfg);
        let f = particle(&cfg, 10.0, 0.0);
        let (mut path, mut clipped) = (Vec::new(), Vec::new());
        t.path(&f, 0, &mut path).unwrap();
        t.clip(&path, &mut clipped);
        assert!((clipped[0][2] + 6.1).abs() < 1e-9, "{:?}", clipped[0]);
        assert!((clipped.last().unwrap()[2] - 6.1).abs() < 1e-9);
        // Entry, 9 points and exit are inside; the two ends are cut.
        assert_eq!(clipped.len(), path.len());

        // A path that passes beside the grid has nothing left.
        let mut beside = path.clone();
        for p in &mut beside {
            p[0] += 20.0;
        }
        t.clip(&beside, &mut clipped);
        assert!(clipped.is_empty());
    }

    #[test]
    fn the_points_are_kept_to_ten_micrometres() {
        let cfg = Config::default_config();
        let f = particle(&cfg, 10.0, 30.0);
        let (tracks, counts) = trace(&f, &[0], &cfg, 1).unwrap();
        assert_eq!((counts.tracks, counts.misses, counts.no_path), (1, 0, 0));
        assert_eq!(tracks.start, [0, tracks.points.len() as u32]);
        let mut pts = Vec::new();
        tracks.points_of(0, &mut pts);
        // The middle of the path is the rotation axis.
        let mid = pts[pts.len() / 2];
        assert!(mid[0].abs() < 0.002 && mid[2].abs() < 1.0, "{mid:?}");
        assert_eq!(tracks.wepl, [10.0]);
    }

    #[test]
    fn blocks_take_every_nth_particle() {
        let f = Filtered {
            order: (0..10).collect(),
            ..Filtered::default()
        };
        assert_eq!(block_of(&f, 3, 0), [0, 3, 6, 9]);
        assert_eq!(block_of(&f, 3, 2), [2, 5, 8]);
        assert_eq!(block_of(&f, 1, 0).len(), 10);
    }
}
