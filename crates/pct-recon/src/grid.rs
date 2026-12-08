//! The voxel grid of the reconstruction and the walk of a track through it:
//! `VoxelChord.C`, the voxels a polyline crosses and the length of the line
//! in each of them (its chord).
//!
//! The walk is done in single precision, as in the macro, and with exactly
//! the same operations as the GPU shader (`project.wgsl`), so that both see
//! the same voxels. A voxel is `x * ny * nz + y * nz + z`, the index of the
//! macros.

use crate::config::{Config, Region};

/// Points closer than this (cm) to a voxel boundary are moved off it, as in
/// `VoxelChord.C`: a walk that starts on a boundary would not know which
/// voxel it is in.
const NUDGE_ZONE_CM: f32 = 0.00001;
const NUDGE_CM: f32 = 0.0001;
/// "No boundary along this axis": farther than any track can go.
const FAR_CM: f32 = 1_000_000.0;

/// The voxel grid: its size, where it lies, and which voxels are solved.
#[derive(Debug, Clone)]
pub struct Grid {
    pub nx: i32,
    pub ny: i32,
    pub nz: i32,
    /// Size of a voxel, cm.
    pub pixel: f32,
    /// Lower corner, cm.
    pub xlow: f32,
    pub ylow: f32,
    pub zlow: f32,
    /// For each column (x, z), whether its voxels are solved: index
    /// `x * nz + z`. The same for every y.
    pub inside: Vec<bool>,
}

/// Why a walk gives no voxels to a track.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Dropped {
    /// The track leaves the grid at the top or the bottom (`VoxelChord.C`
    /// drops such a track: the part of it above or below is unknown).
    LeavesInY,
    /// The numbers do not make a walk (a step that moves along no axis).
    Degenerate,
}

impl Grid {
    pub fn new(cfg: &Config) -> Grid {
        let r = &cfg.reconstruction;
        let [nx, ny, nz] = r.voxels.map(|n| n as i32);
        let pixel = r.voxel_size_cm as f32;
        let (low, _) = cfg.box_cm();
        let xlow = -0.5 * nx as f32 * pixel;
        let zlow = -0.5 * nz as f32 * pixel;
        // The largest cylinder about the y axis that fits into the grid;
        // a voxel is in it when its centre is.
        let radius = (-xlow).min(-zlow);
        let mut inside = vec![false; (nx * nz) as usize];
        for x in 0..nx {
            let cx = xlow + (x as f32 + 0.5) * pixel;
            for z in 0..nz {
                let cz = zlow + (z as f32 + 0.5) * pixel;
                inside[(x * nz + z) as usize] =
                    r.region == Region::All || (cx * cx + cz * cz).sqrt() < radius;
            }
        }
        Grid {
            nx,
            ny,
            nz,
            pixel,
            xlow,
            ylow: low[1] as f32,
            zlow,
            inside,
        }
    }

    pub fn voxels(&self) -> usize {
        (self.nx * self.ny * self.nz) as usize
    }

    /// Whether voxel (`x`, `y`, `z`) exists and is solved.
    fn solved(&self, x: i32, y: i32, z: i32) -> bool {
        x >= 0
            && x < self.nx
            && y >= 0
            && y < self.ny
            && z >= 0
            && z < self.nz
            && self.inside[(x * self.nz + z) as usize]
    }

    /// The voxel a coordinate lies in, along one axis, and the coordinate
    /// moved off a boundary it sits on.
    fn cell(&self, p: f32, low: f32) -> (f32, i32) {
        let mut p = p;
        let mut k = ((p - low) / self.pixel).floor() as i32;
        let from_edge = p - (low + k as f32 * self.pixel);
        if from_edge > self.pixel - NUDGE_ZONE_CM {
            p += NUDGE_CM;
            k += 1;
        } else if from_edge < NUDGE_ZONE_CM {
            p += NUDGE_CM;
        }
        (p, k)
    }

    /// Walk the polyline `points` through the grid and call `visit(voxel,
    /// chord)` for every solved voxel it crosses, in order. Returns the
    /// number of such voxels, or why the track has none. When the track is
    /// dropped, `visit` may already have been called for some voxels: a
    /// caller that cannot take them back walks the track once first.
    pub fn walk(
        &self,
        points: &[[f32; 3]],
        mut visit: impl FnMut(u32, f32),
    ) -> Result<u32, Dropped> {
        let n = points.len();
        if n < 2 {
            return Ok(0);
        }
        if n == 2 && (0..3).all(|c| (points[1][c] - points[0][c]).abs() < 0.000001) {
            return Ok(0);
        }
        let (mut x1, mut ix) = self.cell(points[0][0], self.xlow);
        let (mut y1, mut iy) = self.cell(points[0][1], self.ylow);
        let (mut z1, mut iz) = self.cell(points[0][2], self.zlow);
        let col = self.ny * self.nz;
        let mut inside = self.solved(ix, iy, iz);
        let mut current = ix * col + iy * self.nz + iz;
        let mut count = 0u32;
        let mut chord = 0.0f32;

        for p in &points[1..] {
            let (x2, jx) = self.cell(p[0], self.xlow);
            let (y2, jy) = self.cell(p[1], self.ylow);
            let (z2, jz) = self.cell(p[2], self.zlow);
            let (mut dx, mut dy, mut dz) = (jx - ix, jy - iy, jz - iz);
            let (ex, ey, ez) = (x2 - x1, y2 - y1, z2 - z1);
            let mut dist = (ex * ex + ey * ey + ez * ez).sqrt();

            while dx != 0 || dy != 0 || dz != 0 {
                // Distance along the segment to the next boundary on each
                // axis.
                let to = |d: i32, a: f32, b: f32, k: i32, low: f32| {
                    if d < 0 {
                        dist * (a - (low + self.pixel * k as f32)) / (a - b)
                    } else if d > 0 {
                        dist * (low + self.pixel * (k + 1) as f32 - a) / (b - a)
                    } else {
                        FAR_CM
                    }
                };
                let tx = to(dx, x1, x2, ix, self.xlow);
                let ty = to(dy, y1, y2, iy, self.ylow);
                let tz = to(dz, z1, z2, iz, self.zlow);

                let fac;
                if tx <= ty && tx <= tz {
                    chord += tx;
                    fac = tx / dist;
                    if dx > 0 {
                        ix += 1;
                        dx -= 1;
                    } else if dx < 0 {
                        ix -= 1;
                        dx += 1;
                    } else {
                        return Err(Dropped::Degenerate);
                    }
                } else if ty <= tx && ty <= tz {
                    chord += ty;
                    fac = ty / dist;
                    if dy > 0 {
                        iy += 1;
                        dy -= 1;
                    } else if dy < 0 {
                        iy -= 1;
                        dy += 1;
                    } else {
                        return Err(Dropped::Degenerate);
                    }
                } else {
                    chord += tz;
                    fac = tz / dist;
                    if dz > 0 {
                        iz += 1;
                        dz -= 1;
                    } else if dz < 0 {
                        iz -= 1;
                        dz += 1;
                    } else {
                        return Err(Dropped::Degenerate);
                    }
                }
                x1 += fac * (x2 - x1);
                y1 += fac * (y2 - y1);
                z1 += fac * (z2 - z1);
                dist *= 1.0 - fac;

                if inside {
                    visit(current as u32, chord);
                    count += 1;
                }
                if iy < 0 || iy >= self.ny {
                    return Err(Dropped::LeavesInY);
                }
                inside = self.solved(ix, iy, iz);
                current = ix * col + iy * self.nz + iz;
                chord = 0.0;
            }
            chord += dist;
            x1 = x2;
            y1 = y2;
            z1 = z2;
        }
        if inside {
            visit(current as u32, chord);
            count += 1;
        }
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grid of 10 x 4 x 10 voxels of 1 cm, every voxel solved.
    fn grid() -> Grid {
        let mut cfg = Config::default_config();
        cfg.reconstruction.voxels = [10, 4, 10];
        cfg.reconstruction.voxel_size_cm = 1.0;
        cfg.reconstruction.region = Region::All;
        Grid::new(&cfg)
    }

    fn walk(g: &Grid, points: &[[f32; 3]]) -> (Result<u32, Dropped>, Vec<(u32, f32)>) {
        let mut seen = Vec::new();
        let r = g.walk(points, |v, c| seen.push((v, c)));
        (r, seen)
    }

    fn voxel(g: &Grid, x: i32, y: i32, z: i32) -> u32 {
        (x * g.ny * g.nz + y * g.nz + z) as u32
    }

    #[test]
    fn a_track_along_z_crosses_one_voxel_per_centimetre() {
        let g = grid();
        let (r, seen) = walk(&g, &[[0.5, 0.5, -7.0], [0.5, 0.5, 7.0]]);
        assert_eq!(r, Ok(10));
        let z: Vec<u32> = (0..10).map(|z| voxel(&g, 5, 2, z)).collect();
        assert_eq!(seen.iter().map(|s| s.0).collect::<Vec<_>>(), z);
        for (_, c) in &seen {
            assert!((c - 1.0).abs() < 1e-3, "{c}");
        }
    }

    #[test]
    fn the_chords_add_up_to_the_length_inside_the_grid() {
        let g = grid();
        // A slanted line, entering and leaving through the sides.
        let (a, b) = ([-8.0f32, -1.3, -3.1], [7.5f32, 1.6, 4.4]);
        let (r, seen) = walk(&g, &[a, [0.1, 0.05, 0.2], b]);
        let n = r.unwrap() as usize;
        assert_eq!(n, seen.len());
        let total: f32 = seen.iter().map(|s| s.1).sum();
        // The polyline from the point where it enters x = -5 to where it
        // leaves x = 5, both segments inside in y and z.
        let length = |p: [f32; 3], q: [f32; 3]| {
            ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)).sqrt()
        };
        let at_x = |p: [f32; 3], q: [f32; 3], x: f32| {
            let t = (x - p[0]) / (q[0] - p[0]);
            [x, p[1] + t * (q[1] - p[1]), p[2] + t * (q[2] - p[2])]
        };
        let mid = [0.1, 0.05, 0.2];
        let expected = length(at_x(a, mid, -5.0), mid) + length(mid, at_x(mid, b, 5.0));
        assert!((total - expected).abs() < 1e-3, "{total} != {expected}");
        // Each voxel is a neighbour of the one before.
        for w in seen.windows(2) {
            let d = (w[1].0 as i64 - w[0].0 as i64).abs();
            assert!(d == 1 || d == 10 || d == 40, "{w:?}");
        }
    }

    #[test]
    fn a_track_that_leaves_through_the_top_is_dropped() {
        let g = grid();
        let (r, _) = walk(&g, &[[0.5, 0.5, -7.0], [0.5, 3.0, 7.0]]);
        assert_eq!(r, Err(Dropped::LeavesInY));
    }

    #[test]
    fn only_the_cylinder_is_solved_by_default() {
        let mut cfg = Config::default_config();
        cfg.reconstruction.voxels = [10, 4, 10];
        cfg.reconstruction.voxel_size_cm = 1.0;
        let g = Grid::new(&cfg);
        // Along the diagonal of the x-z square, the corners are outside
        // the cylinder of radius 5.
        let (r, seen) = walk(&g, &[[-6.0, 0.5, -6.0], [6.0, 0.5, 6.0]]);
        let n = r.unwrap();
        assert!(n > 0 && n < 19, "{n}");
        for (v, _) in &seen {
            let x = *v as i32 / 40;
            let z = *v as i32 % 10;
            let (cx, cz) = (x as f32 - 4.5, z as f32 - 4.5);
            assert!((cx * cx + cz * cz).sqrt() < 5.0, "{x} {z}");
        }
    }

    #[test]
    fn points_on_a_boundary_are_moved_off_it() {
        let g = grid();
        // Starts exactly on the plane x = 0 between two voxels.
        let (r, seen) = walk(&g, &[[0.0, 0.5, -7.0], [0.0, 0.5, 7.0]]);
        assert_eq!(r, Ok(10));
        assert!(seen.iter().all(|s| s.0 / 40 == 5), "{seen:?}");
    }

    #[test]
    fn a_track_outside_the_grid_has_no_voxels() {
        let g = grid();
        assert_eq!(walk(&g, &[[6.5, 0.5, -7.0], [6.5, 0.5, 7.0]]).0, Ok(0));
        assert_eq!(walk(&g, &[[0.5, 0.5, 0.5]]).0, Ok(0));
        assert_eq!(walk(&g, &[[0.5, 0.5, 0.5], [0.5, 0.5, 0.5]]).0, Ok(0));
    }
}
