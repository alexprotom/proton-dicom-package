//! Tracks through the voxel grid: the voxels a polyline crosses and the
//! chord length in each (`VoxelChord.C`), the three in-memory
//! representations of the original (`Read_MLP_steps.C`, `GetVoxels.C`) and
//! the mask of voxels the solver may change.

use crate::config::{SolveRegion, Storage};
use crate::hull::HullVolume;
use crate::mlp_steps::MlpSteps;
use rayon::prelude::*;

/// The reconstruction grid. x and z are centred on 0, y starts at `ylow`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Grid {
    pub bins_x: usize,
    pub bins_y: usize,
    pub bins_z: usize,
    pub pixel_size: f64,
    pub ylow: f64,
}

impl Grid {
    pub fn xlow(&self) -> f64 {
        -0.5 * self.bins_x as f64 * self.pixel_size
    }
    pub fn zlow(&self) -> f64 {
        -0.5 * self.bins_z as f64 * self.pixel_size
    }
    pub fn n_voxels(&self) -> usize {
        self.bins_x * self.bins_y * self.bins_z
    }
    /// Voxels per x index.
    pub fn col(&self) -> usize {
        self.bins_y * self.bins_z
    }
    #[inline]
    pub fn index(&self, x: usize, y: usize, z: usize) -> usize {
        (x * self.bins_y + y) * self.bins_z + z
    }
    #[inline]
    pub fn coords(&self, vox: usize) -> (usize, usize, usize) {
        let col = self.col();
        (vox / col, (vox % col) / self.bins_z, vox % self.bins_z)
    }
    /// Centre of a voxel (cm).
    pub fn centre(&self, x: usize, y: usize, z: usize) -> (f64, f64, f64) {
        (
            self.xlow() + (x as f64 + 0.5) * self.pixel_size,
            self.ylow + (y as f64 + 0.5) * self.pixel_size,
            self.zlow() + (z as f64 + 0.5) * self.pixel_size,
        )
    }
    /// The chord unit of the stored tracks: 0.1 µm (`short(10000 * chord)`).
    pub const CHORD_UNIT: f64 = 1e-4;
}

/// Voxels the solver may change (the `Inside` array of `VoxelChord`).
#[derive(Debug, Clone, PartialEq)]
pub struct Inside {
    pub mask: Vec<bool>,
}

impl Inside {
    pub fn new(
        grid: &Grid,
        region: SolveRegion,
        hull: Option<&HullVolume>,
    ) -> Result<Inside, String> {
        let n = grid.n_voxels();
        let mask = match region {
            SolveRegion::All => vec![true; n],
            SolveRegion::Cylinder => {
                let radius = (-grid.xlow()).max(-grid.zlow());
                let mut m = vec![false; n];
                for x in 0..grid.bins_x {
                    for z in 0..grid.bins_z {
                        let (cx, _, cz) = grid.centre(x, 0, z);
                        let inside = (cx * cx + cz * cz).sqrt() < radius;
                        for y in 0..grid.bins_y {
                            m[grid.index(x, y, z)] = inside;
                        }
                    }
                }
                m
            }
            SolveRegion::HullLayer(l) => {
                let h = hull.ok_or("solve_region = <layer> needs a hull")?;
                if h.bins_x != grid.bins_x
                    || h.bins_y != grid.bins_y
                    || h.bins_z != grid.bins_z
                    || (h.pixel_size - grid.pixel_size).abs() > 1e-6
                {
                    return Err(format!(
                        "the hull ({} x {} x {} voxels of {} cm) does not match the reconstruction grid ({} x {} x {} of {} cm)",
                        h.bins_x,
                        h.bins_y,
                        h.bins_z,
                        h.pixel_size,
                        grid.bins_x,
                        grid.bins_y,
                        grid.bins_z,
                        grid.pixel_size
                    ));
                }
                h.layer.iter().map(|&v| v as i32 <= l).collect()
            }
        };
        Ok(Inside { mask })
    }

    #[inline]
    pub fn get(&self, vox: usize) -> bool {
        self.mask[vox]
    }
}

/// `VoxelChord`: the voxels crossed by the polyline `points` (x, y, z in cm)
/// that are inside the mask, with the chord length (cm) in each. A track
/// leaving the volume in y is dropped entirely (empty result).
pub fn voxel_chord(grid: &Grid, inside: &Inside, points: &[[f32; 3]]) -> (Vec<u32>, Vec<f32>) {
    let mut voxels: Vec<u32> = Vec::new();
    let mut chords: Vec<f32> = Vec::new();
    let n = points.len();
    if n < 2 {
        return (voxels, chords);
    }
    if n == 2
        && (points[1][0] - points[0][0]).abs() < 1e-6
        && (points[1][1] - points[0][1]).abs() < 1e-6
        && (points[1][2] - points[0][2]).abs() < 1e-6
    {
        return (voxels, chords);
    }
    let ps = grid.pixel_size;
    let (xlow, ylow, zlow) = (grid.xlow(), grid.ylow, grid.zlow());
    let (bx, by, bz) = (grid.bins_x as i64, grid.bins_y as i64, grid.bins_z as i64);
    let col = grid.col() as i64;

    // cell of a coordinate, nudged off the voxel faces
    let locate = |v: f64, low: f64| -> (f64, i64) {
        let mut i = ((v - low) / ps).floor() as i64;
        let d = v - (low + i as f64 * ps);
        let mut v = v;
        if d > ps - 0.00001 {
            v += 0.0001;
            i += 1;
        } else if d < 0.00001 {
            v += 0.0001;
        }
        (v, i)
    };
    let in_volume =
        |x: i64, y: i64, z: i64| x >= 0 && x < bx && y >= 0 && y < by && z >= 0 && z < bz;

    let (mut x1, mut ix) = locate(points[0][0] as f64, xlow);
    let (mut y1, mut iy) = locate(points[0][1] as f64, ylow);
    let (mut z1, mut iz) = locate(points[0][2] as f64, zlow);
    let mut inside_now = in_volume(ix, iy, iz) && inside.get(((ix * by + iy) * bz + iz) as usize);
    let mut vox = ix * col + iy * bz + iz;
    if inside_now {
        voxels.push(vox as u32);
    }
    let mut chord = 0.0f64;

    for p in &points[1..] {
        let (x2, jx) = locate(p[0] as f64, xlow);
        let (y2, jy) = locate(p[1] as f64, ylow);
        let (z2, jz) = locate(p[2] as f64, zlow);
        let (mut dx, mut dy, mut dz) = (jx - ix, jy - iy, jz - iz);
        let mut dist = ((x2 - x1).powi(2) + (y2 - y1).powi(2) + (z2 - z1).powi(2)).sqrt();

        while dx != 0 || dy != 0 || dz != 0 {
            let xdist = if dx < 0 {
                dist * (x1 - (xlow + ps * ix as f64)) / (x1 - x2)
            } else if dx > 0 {
                dist * (xlow + ps * (ix + 1) as f64 - x1) / (x2 - x1)
            } else {
                1e6
            };
            let ydist = if dy < 0 {
                dist * (y1 - (ylow + ps * iy as f64)) / (y1 - y2)
            } else if dy > 0 {
                dist * (ylow + ps * (iy + 1) as f64 - y1) / (y2 - y1)
            } else {
                1e6
            };
            let zdist = if dz < 0 {
                dist * (z1 - (zlow + ps * iz as f64)) / (z1 - z2)
            } else if dz > 0 {
                dist * (zlow + ps * (iz + 1) as f64 - z1) / (z2 - z1)
            } else {
                1e6
            };
            let fac;
            if xdist <= ydist && xdist <= zdist {
                chord += xdist;
                fac = xdist / dist;
                if dx > 0 {
                    ix += 1;
                    dx -= 1;
                    vox += col;
                } else {
                    ix -= 1;
                    dx += 1;
                    vox -= col;
                }
            } else if ydist <= xdist && ydist <= zdist {
                chord += ydist;
                fac = ydist / dist;
                if dy > 0 {
                    iy += 1;
                    dy -= 1;
                    vox += bz;
                } else {
                    iy -= 1;
                    dy += 1;
                    vox -= bz;
                }
            } else {
                chord += zdist;
                fac = zdist / dist;
                if dz > 0 {
                    iz += 1;
                    dz -= 1;
                    vox += 1;
                } else {
                    iz -= 1;
                    dz += 1;
                    vox -= 1;
                }
            }
            x1 += fac * (x2 - x1);
            y1 += fac * (y2 - y1);
            z1 += fac * (z2 - z1);
            dist *= 1.0 - fac;

            if inside_now {
                chords.push(chord as f32);
            }
            if iy < 0 || iy >= by {
                return (Vec::new(), Vec::new());
            }
            inside_now = in_volume(ix, iy, iz) && inside.get(vox as usize);
            if inside_now {
                voxels.push(vox as u32);
            }
            chord = 0.0;
        }
        chord += dist;
        x1 = x2;
        y1 = y2;
        z1 = z2;
    }
    if inside_now {
        chords.push(chord as f32);
    }
    (voxels, chords)
}

/// Chord in stored units (0.1 µm), saturating.
fn chord_units(c: f32) -> u16 {
    (c as f64 / Grid::CHORD_UNIT)
        .round()
        .clamp(0.0, u16::MAX as f64) as u16
}

/// Tracks in memory, in one of three representations (`opt` of the
/// original):
///
/// * `Voxels`: the voxel indices and chords of every track (fast, largest);
/// * `Codes`: the first voxel, then the moves between voxels packed in
///   base 6, twelve per u32 (smaller, decoded on every use);
/// * `Points`: the MLP points, quantised to 10 µm; voxels and chords are
///   recomputed on every use (smallest, slowest).
#[derive(Debug, Clone, PartialEq)]
pub enum TrackStore {
    Voxels {
        voxels: Vec<Vec<u32>>,
        chords: Vec<Vec<u16>>,
    },
    Codes {
        codes: Vec<Vec<u32>>,
        chords: Vec<Vec<u16>>,
    },
    Points {
        points: Vec<Vec<[i16; 3]>>,
    },
}

/// Reusable buffers for decoding a track.
#[derive(Default)]
pub struct Scratch {
    pub voxels: Vec<u32>,
    pub chords: Vec<u16>,
    points: Vec<[f32; 3]>,
}

const POW6: [u32; 13] = {
    let mut p = [1u32; 13];
    let mut i = 1;
    while i < 13 {
        p[i] = p[i - 1] * 6;
        i += 1;
    }
    p
};

fn encode_codes(grid: &Grid, voxels: &[u32], chords: &[u16]) -> (Vec<u32>, Vec<u16>) {
    let n = voxels.len();
    let mut vv: Vec<u32> = Vec::new();
    let mut cv: Vec<u16> = Vec::new();
    if n == 0 {
        return (vv, cv);
    }
    vv.push(voxels[0]);
    cv.push(chords[0]);
    if n == 1 {
        return (vv, cv);
    }
    let col = grid.col() as i64;
    let bz = grid.bins_z as i64;
    let mut code: Vec<u8> = Vec::new();
    for j in 1..n {
        let (a, b) = (voxels[j] as i64, voxels[j - 1] as i64);
        let d = a - b;
        if d == col {
            code.push(0);
        } else if d == -col {
            code.push(1);
        } else if d == bz {
            code.push(2);
        } else if d == -bz {
            code.push(3);
        } else if d == 1 {
            code.push(4);
        } else if d == -1 {
            code.push(5);
        } else {
            let dx = a / col - b / col;
            let dy = (a % col) / bz - (b % col) / bz;
            let dz = a % bz - b % bz;
            code.extend(std::iter::repeat_n(
                if dx > 0 { 0 } else { 1 },
                dx.unsigned_abs() as usize,
            ));
            code.extend(std::iter::repeat_n(
                if dy > 0 { 2 } else { 3 },
                dy.unsigned_abs() as usize,
            ));
            code.extend(std::iter::repeat_n(
                if dz > 0 { 4 } else { 5 },
                dz.unsigned_abs() as usize,
            ));
            let gap = (dx.abs() + dy.abs() + dz.abs() - 1) as usize;
            cv.extend(std::iter::repeat_n(0, gap));
        }
        cv.push(chords[j]);
    }
    let mut mask = 0u32;
    let mut k = 0;
    for (j, &c) in code.iter().enumerate() {
        mask += c as u32 * POW6[k];
        k += 1;
        if k == 12 || j == code.len() - 1 {
            vv.push(mask);
            mask = 0;
            k = 0;
        }
    }
    (vv, cv)
}

fn decode_codes(
    grid: &Grid,
    codes: &[u32],
    chords: &[u16],
    out_v: &mut Vec<u32>,
    out_c: &mut Vec<u16>,
) {
    out_v.clear();
    out_c.clear();
    let n = chords.len();
    if n == 0 {
        return;
    }
    let shift: [i64; 6] = [
        grid.col() as i64,
        -(grid.col() as i64),
        grid.bins_z as i64,
        -(grid.bins_z as i64),
        1,
        -1,
    ];
    let mut vox = codes[0] as i64;
    out_v.push(vox as u32);
    out_c.push(chords[0]);
    if n == 1 {
        return;
    }
    let mut m = 1;
    let mut mask = codes[1];
    let mut k = 0;
    for (j, &c) in chords.iter().enumerate().skip(1) {
        let code = ((mask % POW6[k + 1]) / POW6[k]) as usize;
        vox += shift[code];
        k += 1;
        if k == 12 && j < n - 1 {
            m += 1;
            mask = codes[m];
            k = 0;
        }
        if c > 0 {
            out_v.push(vox as u32);
            out_c.push(c);
        }
    }
}

impl TrackStore {
    pub fn n_tracks(&self) -> usize {
        match self {
            TrackStore::Voxels { voxels, .. } => voxels.len(),
            TrackStore::Codes { chords, .. } => chords.len(),
            TrackStore::Points { points } => points.len(),
        }
    }

    /// Drop a track (used when its residual exceeds `dp_cut`).
    pub fn clear_track(&mut self, i: usize) {
        match self {
            TrackStore::Voxels { voxels, chords } => {
                voxels[i] = Vec::new();
                chords[i] = Vec::new();
            }
            TrackStore::Codes { codes, chords } => {
                codes[i] = Vec::new();
                chords[i] = Vec::new();
            }
            TrackStore::Points { points } => points[i] = Vec::new(),
        }
    }

    /// `GetVoxels`: call `f` with the voxels and chords (in units of
    /// [`Grid::CHORD_UNIT`]) of track `i`.
    pub fn with_track<R>(
        &self,
        i: usize,
        grid: &Grid,
        inside: &Inside,
        scratch: &mut Scratch,
        f: impl FnOnce(&[u32], &[u16]) -> R,
    ) -> R {
        match self {
            TrackStore::Voxels { voxels, chords } => f(&voxels[i], &chords[i]),
            TrackStore::Codes { codes, chords } => {
                decode_codes(
                    grid,
                    &codes[i],
                    &chords[i],
                    &mut scratch.voxels,
                    &mut scratch.chords,
                );
                f(&scratch.voxels, &scratch.chords)
            }
            TrackStore::Points { points } => {
                scratch.points.clear();
                scratch
                    .points
                    .extend(points[i].iter().map(|p| p.map(|v| 0.001 * v as f32)));
                let (v, c) = voxel_chord(grid, inside, &scratch.points);
                scratch.voxels = v;
                scratch.chords = c.iter().map(|&c| chord_units(c)).collect();
                f(&scratch.voxels, &scratch.chords)
            }
        }
    }
}

/// The tracks of an MLP file in memory and their WEPL (`Read_MLP_steps`).
/// Only the first `fraction` of the tracks are used.
pub fn load_tracks(
    grid: &Grid,
    inside: &Inside,
    mlp: &MlpSteps,
    storage: Storage,
    fraction: f64,
) -> Result<(TrackStore, Vec<f64>), String> {
    let n = ((mlp.tracks.len() as f64 * fraction).ceil() as usize).min(mlp.tracks.len());
    let tracks = &mlp.tracks[..n];
    let wepl: Vec<f64> = tracks.iter().map(|t| t.wepl as f64).collect();
    let store = match storage {
        Storage::Voxels => {
            let vc: Vec<(Vec<u32>, Vec<u16>)> = tracks
                .par_iter()
                .map(|t| {
                    let (v, c) = voxel_chord(grid, inside, &t.points);
                    (v, c.iter().map(|&c| chord_units(c)).collect())
                })
                .collect();
            let (voxels, chords) = vc.into_iter().unzip();
            TrackStore::Voxels { voxels, chords }
        }
        Storage::Codes => {
            let vc: Vec<(Vec<u32>, Vec<u16>)> = tracks
                .par_iter()
                .map(|t| {
                    let (v, c) = voxel_chord(grid, inside, &t.points);
                    let c: Vec<u16> = c.iter().map(|&c| chord_units(c)).collect();
                    encode_codes(grid, &v, &c)
                })
                .collect();
            let (codes, chords) = vc.into_iter().unzip();
            TrackStore::Codes { codes, chords }
        }
        Storage::Points => {
            let limit = i16::MAX as f32 * 0.001;
            let mut points: Vec<Vec<[i16; 3]>> = Vec::with_capacity(n);
            for t in tracks {
                if t.points.iter().any(|p| p.iter().any(|v| v.abs() > limit)) {
                    return Err(format!(
                        "storage = \"points\" holds coordinates up to ±{limit:.1} cm only; use \"voxels\" or \"codes\""
                    ));
                }
                points.push(
                    t.points
                        .iter()
                        .map(|p| p.map(|v| (1000.0 * v).round() as i16))
                        .collect(),
                );
            }
            clip_to_volume(grid, &mut points);
            TrackStore::Points { points }
        }
    };
    Ok((store, wepl))
}

/// The pre-processing of `Read_MLP_steps` for the point representation:
/// a first (last) point outside the volume, enlarged by 1 mm, is moved to
/// where the first (last) segment crosses the volume boundary, or 90 % of
/// the way along the segment when it does not cross it.
fn clip_to_volume(grid: &Grid, tracks: &mut [Vec<[i16; 3]>]) {
    let ps = grid.pixel_size as f32;
    let xlow = -0.5 * ps * grid.bins_x as f32 - 0.1;
    let ylow = grid.ylow as f32 - 0.1;
    let zlow = -0.5 * ps * grid.bins_z as f32 - 0.1;
    let xhigh = 0.5 * ps * grid.bins_x as f32 + 0.1;
    let yhigh = ylow + ps * grid.bins_y as f32 + 0.1;
    let zhigh = 0.5 * ps * grid.bins_z as f32 + 0.1;
    let lows = [xlow, ylow, zlow];
    let highs = [xhigh, yhigh, zhigh];
    let inside = |p: [f32; 3]| (0..3).all(|a| p[a] >= lows[a] && p[a] <= highs[a]);

    // move `p0` (with `p1` the next point along the track) onto the boundary
    let clip = |p0: [f32; 3], p1: [f32; 3]| -> [f32; 3] {
        let mut best_fac = 1e4f32;
        let mut best = None;
        for a in 0..3 {
            let target = if p0[a] < lows[a] && p1[a] > lows[a] {
                lows[a]
            } else if p0[a] > highs[a] && p1[a] < highs[a] {
                highs[a]
            } else {
                continue;
            };
            let fac = (target - p0[a]) / (p1[a] - p0[a]);
            let mut q = [0.0f32; 3];
            for b in 0..3 {
                q[b] = if b == a {
                    target
                } else {
                    p0[b] + fac * (p1[b] - p0[b])
                };
            }
            let others_ok = (0..3)
                .filter(|&b| b != a)
                .all(|b| q[b] > lows[b] && q[b] < highs[b]);
            if others_ok && fac <= best_fac {
                best_fac = fac;
                best = Some(q);
            }
        }
        best.unwrap_or_else(|| {
            let mut q = p0;
            for a in 0..3 {
                q[a] += 0.9 * (p1[a] - p0[a]);
            }
            q
        })
    };

    for t in tracks.iter_mut() {
        if t.len() < 2 {
            continue;
        }
        let n = t.len();
        let f = |p: [i16; 3]| p.map(|v| 0.001 * v as f32);
        let q = |p: [f32; 3]| p.map(|v| (1000.0 * v).round() as i16);
        let (p0, p1) = (f(t[0]), f(t[1]));
        if !inside(p0) {
            t[0] = q(clip(p0, p1));
        }
        let (pn, pm) = (f(t[n - 1]), f(t[n - 2]));
        if !inside(pn) {
            t[n - 1] = q(clip(pn, pm));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid() -> Grid {
        Grid {
            bins_x: 10,
            bins_y: 4,
            bins_z: 10,
            pixel_size: 0.1,
            ylow: -0.2,
        }
    }

    #[test]
    fn an_axis_parallel_line_crosses_whole_voxels() {
        let g = grid();
        let all = Inside::new(&g, SolveRegion::All, None).unwrap();
        // along z through the middle of the x = 0.05, y = 0.05 column
        let pts = [[0.05, 0.05, -1.0], [0.05, 0.05, 1.0]];
        let (v, c) = voxel_chord(&g, &all, &pts);
        assert_eq!(v.len(), 10);
        assert_eq!(c.len(), 10);
        let (x, y, z) = g.coords(v[0] as usize);
        assert_eq!((x, y, z), (5, 2, 0));
        assert_eq!(g.coords(v[9] as usize), (5, 2, 9));
        for ch in &c {
            assert!((ch - 0.1).abs() < 1e-4, "{ch}");
        }
        // leaving the volume in y drops the track
        let pts = [[0.05, 0.05, -1.0], [0.05, 0.6, 1.0]];
        assert!(voxel_chord(&g, &all, &pts).0.is_empty());
        // a diagonal in x-z: 10 voxels along the diagonal, chords 0.1 * sqrt 2
        let pts = [[-0.5, 0.05, -0.5], [0.5, 0.05, 0.5]];
        let (v, c) = voxel_chord(&g, &all, &pts);
        let total: f32 = c.iter().sum();
        assert!((total - 2f32.sqrt()).abs() < 1e-3, "{total}");
        assert!(v.len() >= 10 && v.len() <= 19, "{}", v.len());
    }

    #[test]
    fn the_cylinder_mask_excludes_the_corners() {
        let g = grid();
        let m = Inside::new(&g, SolveRegion::Cylinder, None).unwrap();
        assert!(m.get(g.index(5, 0, 5)));
        assert!(!m.get(g.index(0, 0, 0)));
        assert!(m.get(g.index(0, 0, 5)));
        // only the voxels inside the mask are reported, chords still add up
        let pts = [[-0.45, 0.05, -0.45], [0.45, 0.05, 0.45]];
        let (v, _) = voxel_chord(&g, &m, &pts);
        assert!(v.iter().all(|&x| m.get(x as usize)));
        assert!(v.len() < 19);
    }

    #[test]
    fn codes_round_trip_and_points_recompute() {
        let g = grid();
        let all = Inside::new(&g, SolveRegion::All, None).unwrap();
        let mlp = MlpSteps {
            tracks: vec![
                crate::mlp_steps::MlpTrack {
                    wepl: 1.0,
                    angle: 0.0,
                    points: vec![
                        [-0.3, 0.05, -2.0],
                        [-0.1, 0.0, -0.2],
                        [0.2, 0.1, 0.3],
                        [0.4, 0.1, 2.0],
                    ],
                },
                crate::mlp_steps::MlpTrack {
                    wepl: 2.0,
                    angle: 10.0,
                    points: vec![[0.0, 1.0, -2.0], [0.0, 1.0, 2.0]], // outside in y: dropped
                },
            ],
        };
        let (voxels, w) = load_tracks(&g, &all, &mlp, Storage::Voxels, 1.0).unwrap();
        let (codes, _) = load_tracks(&g, &all, &mlp, Storage::Codes, 1.0).unwrap();
        let (points, _) = load_tracks(&g, &all, &mlp, Storage::Points, 1.0).unwrap();
        assert_eq!(w, vec![1.0, 2.0]);
        let mut s = Scratch::default();
        let (v0, c0) = voxels.with_track(0, &g, &all, &mut s, |v, c| (v.to_vec(), c.to_vec()));
        assert!(!v0.is_empty());
        // the codes give the same voxels and chords (zero chords are dropped)
        let (v1, c1) = codes.with_track(0, &g, &all, &mut s, |v, c| (v.to_vec(), c.to_vec()));
        let nz: Vec<(u32, u16)> = v0
            .iter()
            .copied()
            .zip(c0.iter().copied())
            .filter(|p| p.1 > 0)
            .collect();
        assert_eq!(
            v1.iter()
                .copied()
                .zip(c1.iter().copied())
                .collect::<Vec<_>>(),
            nz
        );
        // the points (quantised to 10 um, clipped to the volume) give the same voxels
        let (v2, c2) = points.with_track(0, &g, &all, &mut s, |v, c| (v.to_vec(), c.to_vec()));
        assert_eq!(v2, v0);
        let sum0: u32 = c0.iter().map(|&c| c as u32).sum();
        let sum2: u32 = c2.iter().map(|&c| c as u32).sum();
        assert!((sum0 as i64 - sum2 as i64).abs() < 50, "{sum0} vs {sum2}");
        // the dropped track is empty everywhere
        for st in [&voxels, &codes, &points] {
            assert!(st.with_track(1, &g, &all, &mut s, |v, _| v.is_empty()));
        }
        // a quarter of the tracks: one
        let (half, w) = load_tracks(&g, &all, &mlp, Storage::Voxels, 0.5).unwrap();
        assert_eq!((half.n_tracks(), w.len()), (1, 1));
    }

    #[test]
    fn clipping_moves_outside_points_to_the_boundary() {
        let g = grid();
        let mut t = vec![vec![[-3000i16, 50, -2000], [0, 50, 0], [3000, 50, 2000]]];
        clip_to_volume(&g, &mut t);
        // x from -3 to 0 crosses x = -0.6 (= -0.5 - 0.1) at 80 %: z there = -0.4, inside
        assert_eq!(t[0][0], [-600, 50, -400]);
        assert_eq!(t[0][2], [600, 50, 400]);
        // a segment not reaching the volume: 90 % of the way
        let mut t = vec![vec![[5000i16, 50, 0], [4000, 50, 0]]];
        clip_to_volume(&g, &mut t);
        assert_eq!(t[0][0], [4100, 50, 0]);
    }
}
