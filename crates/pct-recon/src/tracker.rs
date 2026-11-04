//! Fibre indices to positions in the tracker planes (cm).
//!
//! Three modes, as the `FP` argument of the original macros:
//!
//! * **nominal** (`FP = 0`) — a regular pitch of half a fibre width from
//!   `-191.75` fibre widths, plus the alignment offsets of the geometry;
//! * **spot map** (`FP = 1`, `Fiber_Positions.C`) — a beam-spot calibration
//!   (`SF.root`: nominal spot position `xt`, `yt` on a 0.5 cm grid and the
//!   mean fibre indices it lit) turned into a position for every fibre pair
//!   by local plane interpolation;
//! * **fibre map** (`FP = 2`, `GetTD.C`) — measured positions per fibre and
//!   per 12-fibre group of the crossing plane (`TD.root`), plus the
//!   alignment offsets.
//!
//! With `dither` the position is drawn uniformly between the midpoints to
//! the neighbouring fibres instead of the fibre centre.

use crate::geometry::Geometry;
use crate::rng::Rng;
use crate::table::Table;
use serde::Deserialize;
use std::path::Path;

pub const N_FIBERS: usize = 768;
const N_GROUPS: usize = 64;
const INVALID: f32 = -99.0;

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FiberMode {
    Nominal,
    SpotMap,
    FiberMap,
}

pub struct Tracker {
    g: Geometry,
    mode: FiberMode,
    dither: bool,
    spot: Option<SpotMap>,
    fiber: Option<FiberMap>,
}

impl Tracker {
    pub fn new(
        g: Geometry,
        mode: FiberMode,
        dither: bool,
        spot_map: Option<&Path>,
        fiber_map: Option<&Path>,
    ) -> Result<Tracker, String> {
        let spot = match mode {
            FiberMode::SpotMap => {
                let p =
                    spot_map.ok_or("fiber_position = \"spot_map\" needs tracker.spot_map_file")?;
                Some(
                    SpotMap::from_table(&Table::read(p)?, &g)
                        .map_err(|e| format!("{}: {e}", p.display()))?,
                )
            }
            _ => None,
        };
        let fiber = match mode {
            FiberMode::FiberMap => {
                let p = fiber_map
                    .ok_or("fiber_position = \"fiber_map\" needs tracker.fiber_map_file")?;
                Some(
                    FiberMap::from_table(&Table::read(p)?)
                        .map_err(|e| format!("{}: {e}", p.display()))?,
                )
            }
            _ => None,
        };
        Ok(Tracker {
            g,
            mode,
            dither,
            spot,
            fiber,
        })
    }

    pub fn mode(&self) -> FiberMode {
        self.mode
    }

    /// Positions `[xu, yu, xd, yd]` of the hits with fibre indices
    /// (xmu, ymu, xmd, ymd), or None when a fibre has no calibrated position.
    pub fn hits(&self, rng: &mut Rng, xmu: f32, ymu: f32, xmd: f32, ymd: f32) -> Option<[f64; 4]> {
        let idx = |v: f32| -> Option<usize> {
            if v.is_finite() && v >= 0.0 && v < N_FIBERS as f32 {
                Some(v as usize)
            } else {
                None
            }
        };
        let g = &self.g;
        match self.mode {
            FiberMode::Nominal => {
                let fw = g.fiber_width_cm;
                let half_width = -191.75 * fw;
                let r = 0.25 * fw;
                let mut pos = |m: f32, off: f64| {
                    let d = if self.dither { rng.uniform(-r, r) } else { 0.0 };
                    half_width + 0.5 * fw * m as f64 + d + off
                };
                Some([
                    pos(xmu, g.upstream_offset_x_cm),
                    pos(ymu, g.upstream_offset_y_cm),
                    pos(xmd, g.downstream_offset_x_cm),
                    pos(ymd, g.downstream_offset_y_cm),
                ])
            }
            FiberMode::SpotMap => {
                let s = self.spot.as_ref().unwrap();
                let (xmu, ymu, xmd, ymd) = (idx(xmu)?, idx(ymu)?, idx(xmd)?, idx(ymd)?);
                let mut out = [
                    s.xu[xmu * N_FIBERS + ymu],
                    s.yu[xmu * N_FIBERS + ymu],
                    s.xd[xmd * N_FIBERS + ymd],
                    s.yd[xmd * N_FIBERS + ymd],
                ];
                if out.iter().any(|&v| v <= INVALID) {
                    return None;
                }
                if self.dither {
                    // along the fibre's own index, between the midpoints to its neighbours
                    let along = |map: &[f32],
                                 i: usize,
                                 j: usize,
                                 stride: usize,
                                 v: f32,
                                 rng: &mut Rng|
                     -> f32 {
                        let n = if stride == N_FIBERS { i } else { j };
                        if n == 0 || n >= N_FIBERS - 1 {
                            return v;
                        }
                        let k = i * N_FIBERS + j;
                        let (lo, hi) = (map[k - stride], map[k + stride]);
                        if lo > INVALID && hi > INVALID {
                            rng.uniform(0.5 * (lo + v) as f64, 0.5 * (v + hi) as f64) as f32
                        } else {
                            v
                        }
                    };
                    out[0] = along(&s.xu, xmu, ymu, N_FIBERS, out[0], rng);
                    out[1] = along(&s.yu, xmu, ymu, 1, out[1], rng);
                    out[2] = along(&s.xd, xmd, ymd, N_FIBERS, out[2], rng);
                    out[3] = along(&s.yd, xmd, ymd, 1, out[3], rng);
                }
                Some(out.map(|v| v as f64))
            }
            FiberMode::FiberMap => {
                let f = self.fiber.as_ref().unwrap();
                let (xmu, ymu, xmd, ymd) = (idx(xmu)?, idx(ymu)?, idx(xmd)?, idx(ymd)?);
                let xu = f.position(0, xmu, ymu, self.dither, rng)?;
                let yu = f.position(1, xmu, ymu, self.dither, rng)?;
                let xd = f.position(2, xmd, ymd, self.dither, rng)?;
                let yd = f.position(3, xmd, ymd, self.dither, rng)?;
                Some([
                    xu + g.upstream_offset_x_cm,
                    yu + g.upstream_offset_y_cm,
                    xd + g.downstream_offset_x_cm,
                    yd + g.downstream_offset_y_cm,
                ])
            }
        }
    }
}

// ---- fibre map (GetTD) -----------------------------------------------------

/// Measured positions per fibre (`TD.root`): for each of the four planes
/// (xu, yu, xd, yd) a position per fibre index (0..767) and per 12-fibre
/// group (0..63) of the crossing coordinate; 0 where not measured.
pub struct FiberMap {
    spot: [Vec<f32>; 4],
    /// Rank of a fibre among the measured fibres of its group, sorted by
    /// position (-1 when not measured); `[plane][fibre * 64 + group]`.
    rank_of: [Vec<i32>; 4],
    /// Fibre at a rank; `[plane][rank * 64 + group]`.
    fiber_at: [Vec<i32>; 4],
    /// Number of measured fibres per group; `[plane][group]`.
    count: [Vec<usize>; 4],
}

impl FiberMap {
    pub fn from_table(t: &Table) -> Result<FiberMap, String> {
        let col = |n: &str| t.column_index(n).ok_or_else(|| format!("no column {n}"));
        let (cx, cy) = (col("Xm")?, col("Ym")?);
        let pos = [col("xtu")?, col("ytu")?, col("xtd")?, col("ytd")?];
        let cnt = [
            col("xuCount")?,
            col("yuCount")?,
            col("xdCount")?,
            col("ydCount")?,
        ];
        let mut spot: [Vec<f32>; 4] = std::array::from_fn(|_| vec![0.0; N_FIBERS * N_GROUPS]);
        for r in 0..t.rows {
            let (xm, ym) = (t.get(r, cx), t.get(r, cy));
            if !(0.0..N_FIBERS as f32).contains(&xm) || !(0.0..N_GROUPS as f32).contains(&ym) {
                continue;
            }
            let k = xm as usize * N_GROUPS + ym as usize;
            for p in 0..4 {
                if t.get(r, cnt[p]) > 10000.0 {
                    spot[p][k] = t.get(r, pos[p]);
                }
            }
        }
        let mut rank_of: [Vec<i32>; 4] = std::array::from_fn(|_| vec![-1; N_FIBERS * N_GROUPS]);
        let mut fiber_at: [Vec<i32>; 4] = std::array::from_fn(|_| vec![-1; N_FIBERS * N_GROUPS]);
        let mut count: [Vec<usize>; 4] = std::array::from_fn(|_| vec![0; N_GROUPS]);
        for p in 0..4 {
            for h in 0..N_GROUPS {
                let mut measured: Vec<(f32, usize)> = (0..N_FIBERS)
                    .filter(|&i| spot[p][i * N_GROUPS + h] != 0.0)
                    .map(|i| (spot[p][i * N_GROUPS + h], i))
                    .collect();
                measured.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
                for (rank, &(_, i)) in measured.iter().enumerate() {
                    rank_of[p][i * N_GROUPS + h] = rank as i32;
                    fiber_at[p][rank * N_GROUPS + h] = i as i32;
                }
                count[p][h] = measured.len();
            }
        }
        Ok(FiberMap {
            spot,
            rank_of,
            fiber_at,
            count,
        })
    }

    /// `GetTD`: the position of the hit (xm, ym) in plane `plane` (0 = xu,
    /// 1 = yu, 2 = xd, 3 = yd); None where the fibre was not measured.
    pub fn position(
        &self,
        plane: usize,
        xm: usize,
        ym: usize,
        dither: bool,
        rng: &mut Rng,
    ) -> Option<f64> {
        let (x, y) = if plane == 0 || plane == 2 {
            (xm, ym / 12)
        } else {
            (ym, xm / 12)
        };
        if x >= N_FIBERS || y >= N_GROUPS {
            return None;
        }
        let v = self.spot[plane][x * N_GROUPS + y];
        if v == 0.0 {
            return None;
        }
        if !dither {
            return Some(v as f64);
        }
        let rank = self.rank_of[plane][x * N_GROUPS + y];
        let neighbour = |r: i32| -> Option<f32> {
            if r < 0 || r as usize >= self.count[plane][y] {
                return None;
            }
            let f = self.fiber_at[plane][r as usize * N_GROUPS + y];
            Some(self.spot[plane][f as usize * N_GROUPS + y])
        };
        let low = neighbour(rank - 1).map_or(v, |n| 0.5 * (v + n));
        let high = neighbour(rank + 1).map_or(v, |n| 0.5 * (v + n));
        Some(rng.uniform(low as f64, high as f64))
    }
}

// ---- spot map (Fiber_Positions) --------------------------------------------

/// Positions of every fibre pair of the upstream and downstream trackers,
/// from a beam-spot calibration (`SF.root`).
pub struct SpotMap {
    xu: Vec<f32>,
    yu: Vec<f32>,
    xd: Vec<f32>,
    yd: Vec<f32>,
}

const NX_SPOT: usize = 81;
const NY_SPOT: usize = 61;

/// Value at (x, y) of the plane through three points (x_i, y_i, n_i).
fn plane(x: f64, y: f64, p0: [f64; 3], p1: [f64; 3], p2: [f64; 3]) -> f64 {
    let [x0, y0, n0] = p0;
    let [x1, y1, n1] = p1;
    let [x2, y2, n2] = p2;
    let a = (y1 - y0) * (n2 - n0) - (n1 - n0) * (y2 - y0);
    let b = (n1 - n0) * (x2 - x0) - (x1 - x0) * (n2 - n0);
    let c = (x1 - x0) * (y2 - y0) - (y1 - y0) * (x2 - x0);
    let d = -a * x0 - b * y0 - c * n0;
    (-a * x - b * y - d) / c
}

impl SpotMap {
    pub fn from_table(t: &Table, g: &Geometry) -> Result<SpotMap, String> {
        let col = |n: &str| t.column_index(n).ok_or_else(|| format!("no column {n}"));
        let (cxt, cyt) = (col("xt")?, col("yt")?);
        let (cxmu, cymu, cxmd, cymd) = (col("Xmu")?, col("Ymu")?, col("Xmd")?, col("Ymd")?);
        let (sx, sy) = (g.source_distance_x_cm, g.source_distance_y_cm);
        let (z_ux, z_uy, z_dx, z_dy) = (g.z_ux(), g.z_uy(), g.z_dx(), g.z_dy());
        let fw = g.fiber_width_cm;
        let half_width = 192.0 * fw;

        // nominal spot positions projected to the tracker planes
        let mut xup = [0.0f64; NX_SPOT];
        let mut xdp = [0.0f64; NX_SPOT];
        let mut yup = [0.0f64; NY_SPOT];
        let mut ydp = [0.0f64; NY_SPOT];
        for i in 0..NX_SPOT {
            let xip = -20.0 + 0.5 * i as f64;
            xup[i] = xip * (sx + z_ux) / sx;
            xdp[i] = xip * (sx + z_dx) / sx;
            if i < NY_SPOT {
                let yip = -15.0 + 0.5 * i as f64;
                yup[i] = yip * (sy + z_uy) / sy;
                ydp[i] = yip * (sy + z_dy) / sy;
            }
        }
        // measured mean fibre indices per spot
        let mut xmu = vec![0.0f64; NX_SPOT * NY_SPOT];
        let mut ymu = xmu.clone();
        let mut xmd = xmu.clone();
        let mut ymd = xmu.clone();
        let at = |i: usize, j: usize| i * NY_SPOT + j;
        for r in 0..t.rows {
            let (xt, yt) = (t.get(r, cxt) as f64, t.get(r, cyt) as f64);
            let xi = ((xt + 20.25) / 0.5).floor();
            let yi = ((yt + 15.25) / 0.5).floor();
            if !(0.0..NX_SPOT as f64).contains(&xi) || !(0.0..NY_SPOT as f64).contains(&yi) {
                continue;
            }
            let (xi, yi) = (xi as usize, yi as usize);
            xup[xi] = xt * (sx + z_ux) / sx;
            yup[yi] = yt * (sy + z_uy) / sy;
            xdp[xi] = xt * (sx + z_dx) / sx;
            ydp[yi] = yt * (sy + z_dy) / sy;
            xmu[at(xi, yi)] = t.get(r, cxmu) as f64;
            ymu[at(xi, yi)] = t.get(r, cymu) as f64;
            xmd[at(xi, yi)] = t.get(r, cxmd) as f64;
            ymd[at(xi, yi)] = t.get(r, cymd) as f64;
        }

        // the spot grid range covered by the downstream tracker
        let clampi = |v: i64, lo: i64, hi: i64| v.clamp(lo, hi) as usize;
        let xip = (g.downstream_offset_x_cm - half_width) * sx / (sx + z_dx) + 1.0;
        let min_x = clampi(((xip + 20.0) / 0.5).floor() as i64 + 1, 0, 80);
        let xip = (g.downstream_offset_x_cm + half_width) * sx / (sx + z_dx) - 1.0;
        let max_x = clampi(((xip + 20.0) / 0.5).floor() as i64, 0, 80);
        let yip = (g.downstream_offset_y_cm - half_width) * sy / (sy + z_dy) + 1.0;
        let min_y = clampi(((yip + 15.0) / 0.5).floor() as i64 + 1, 0, 60);
        let yip = (g.downstream_offset_y_cm + half_width) * sy / (sy + z_dy) - 1.0;
        let max_y = clampi(((yip + 15.0) / 0.5).floor() as i64, 0, 60);
        if min_x + 2 > max_x || min_y + 2 > max_y {
            return Err("the spot map does not cover the tracker".into());
        }

        // search window of spots around a nominal position
        let window = |center: i64, lo: usize, hi: usize| -> (usize, usize) {
            let (lo, hi) = (lo as i64, hi as i64);
            let mut lower = center - 2;
            let mut upper = center + 2;
            if lower < lo {
                lower = lo;
            } else if lower > hi - 2 {
                lower = hi - 2;
            }
            if upper < lo + 2 {
                upper = lo + 2;
            } else if upper > hi {
                upper = hi;
            }
            (lower as usize, upper as usize)
        };
        let closest = |xm: &[f64],
                       ym: &[f64],
                       (lx, ux): (usize, usize),
                       (ly, uy): (usize, usize),
                       i: f64,
                       j: f64| {
            let mut least = 1000.0;
            let mut best = (0usize, 0usize);
            for gx in lx..=ux {
                for gy in ly..=uy {
                    let d = ((xm[at(gx, gy)] - i).powi(2) + (ym[at(gx, gy)] - j).powi(2)).sqrt();
                    if d < least {
                        least = d;
                        best = (gx, gy);
                    }
                }
            }
            (least, best)
        };
        let interpolate = |xm: &[f64],
                           ym: &[f64],
                           xp: &[f64],
                           yp: &[f64],
                           c: (usize, usize),
                           n: (i64, i64),
                           i: f64,
                           j: f64|
         -> Option<(f32, f32)> {
            let (cx, cy) = c;
            if n.0 < 0 || n.0 >= NX_SPOT as i64 || n.1 < 0 || n.1 >= NY_SPOT as i64 {
                return None;
            }
            let (nx, ny) = (n.0 as usize, n.1 as usize);
            if xm[at(cx, cy)] == 0.0 || xm[at(cx, ny)] == 0.0 || xm[at(nx, cy)] == 0.0 {
                return None;
            }
            let x = plane(
                i,
                j,
                [xm[at(cx, cy)], ym[at(cx, cy)], xp[cx]],
                [xm[at(cx, ny)], ym[at(cx, ny)], xp[cx]],
                [xm[at(nx, cy)], ym[at(nx, cy)], xp[nx]],
            );
            let y = plane(
                i,
                j,
                [xm[at(cx, cy)], ym[at(cx, cy)], yp[cy]],
                [xm[at(cx, ny)], ym[at(cx, ny)], yp[ny]],
                [xm[at(nx, cy)], ym[at(nx, cy)], yp[cy]],
            );
            Some((x as f32, y as f32))
        };

        let n = N_FIBERS * N_FIBERS;
        let mut xu = vec![INVALID; n];
        let mut yu = vec![INVALID; n];
        let mut xd = vec![INVALID; n];
        let mut yd = vec![INVALID; n];
        for i in 0..N_FIBERS {
            for j in 0..N_FIBERS {
                let (fi, fj) = (i as f64, j as f64);
                let k = i * N_FIBERS + j;
                // upstream
                let xip = (-half_width + 0.25 * fw + 0.5 * fw * fi + g.upstream_offset_x_cm)
                    * (sx / (sx + z_ux));
                let yip = (-half_width + 0.25 * fw + 0.5 * fw * fj + g.upstream_offset_y_cm)
                    * (sy / (sy + z_uy));
                let wx = window(((xip + 20.25) / 0.5).floor() as i64, min_x, max_x);
                let wy = window(((yip + 15.25) / 0.5).floor() as i64, min_y, max_y);
                let (least, (cx, cy)) = closest(&xmu, &ymu, wx, wy, fi, fj);
                if least <= 10.0 {
                    let nx = if cx == min_x || (fi > xmu[at(cx, cy)] && cx < max_x) {
                        cx as i64 + 1
                    } else {
                        cx as i64 - 1
                    };
                    // `cy == max_x` as in the original macro
                    let ny = if cy == max_x || (fj > ymu[at(cx, cy)] && cy < max_y) {
                        cy as i64 + 1
                    } else {
                        cy as i64 - 1
                    };
                    if let Some((x, y)) =
                        interpolate(&xmu, &ymu, &xup, &yup, (cx, cy), (nx, ny), fi, fj)
                    {
                        xu[k] = x;
                        yu[k] = y;
                    }
                }
                // downstream
                let xip = (-half_width + 0.25 * fw + 0.5 * fw * fi + g.downstream_offset_x_cm)
                    * (sx / (sx + z_dx));
                let yip = (-half_width + 0.25 * fw + 0.5 * fw * fj + g.downstream_offset_y_cm)
                    * (sy / (sy + z_dy));
                let wx = window(((xip + 20.25) / 0.5).floor() as i64, min_x, max_x);
                let wy = window(((yip + 15.25) / 0.5).floor() as i64, min_y, max_y);
                let (least, (cx, cy)) = closest(&xmd, &ymd, wx, wy, fi, fj);
                if least <= 12.0 {
                    let nx = if cx == 0 || (fi > xmd[at(cx, cy)] && cx < 80) {
                        cx as i64 + 1
                    } else {
                        cx as i64 - 1
                    };
                    let ny = if cy == 0 || (fj > ymd[at(cx, cy)] && cy < 60) {
                        cy as i64 + 1
                    } else {
                        cy as i64 - 1
                    };
                    if let Some((x, y)) =
                        interpolate(&xmd, &ymd, &xdp, &ydp, (cx, cy), (nx, ny), fi, fj)
                    {
                        xd[k] = x;
                        yd[k] = y;
                    }
                }
            }
        }
        Ok(SpotMap { xu, yu, xd, yd })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geometry() -> Geometry {
        Geometry {
            source_distance_x_cm: 660.0,
            source_distance_y_cm: 730.0,
            upstream_tracker_z_cm: -26.0,
            downstream_tracker_z_cm: 26.0,
            upstream_plane_gap_cm: -0.8,
            downstream_plane_gap_cm: -0.2,
            upstream_offset_x_cm: 0.1,
            upstream_offset_y_cm: 0.0,
            downstream_offset_x_cm: 0.0,
            downstream_offset_y_cm: -0.2,
            fiber_width_cm: 0.1,
        }
    }

    #[test]
    fn nominal_positions_are_a_regular_pitch() {
        let t = Tracker::new(geometry(), FiberMode::Nominal, false, None, None).unwrap();
        let mut rng = Rng::new(1);
        let h = t.hits(&mut rng, 0.0, 383.5, 767.0, 100.0).unwrap();
        assert!((h[0] - (-19.175 + 0.1)).abs() < 1e-12);
        assert!((h[1] - 0.0).abs() < 1e-12);
        assert!((h[2] - 19.175).abs() < 1e-12);
        assert!((h[3] - (-19.175 + 5.0 - 0.2)).abs() < 1e-12);
        // dither stays within a quarter fibre of the centre
        let t = Tracker::new(geometry(), FiberMode::Nominal, true, None, None).unwrap();
        for _ in 0..100 {
            let d = t.hits(&mut rng, 100.0, 100.0, 100.0, 100.0).unwrap();
            assert!((d[1] - (-19.175 + 5.0)).abs() <= 0.025);
        }
    }

    #[test]
    fn fiber_map_positions_and_dither() {
        let mut t = Table::new(&[
            "Xm", "Ym", "xtu", "ytu", "xtd", "ytd", "xuCount", "yuCount", "xdCount", "ydCount",
        ]);
        // three measured x fibres in group 2 of plane xu, one not enough counts
        t.push_row(&[10.0, 2.0, -1.0, 0.0, 0.0, 0.0, 20000.0, 0.0, 0.0, 0.0]);
        t.push_row(&[11.0, 2.0, -0.9, 0.0, 0.0, 0.0, 20000.0, 0.0, 0.0, 0.0]);
        t.push_row(&[12.0, 2.0, -0.8, 0.0, 0.0, 0.0, 20000.0, 0.0, 0.0, 0.0]);
        t.push_row(&[13.0, 2.0, -0.7, 0.0, 0.0, 0.0, 5.0, 0.0, 0.0, 0.0]);
        let f = FiberMap::from_table(&t).unwrap();
        let mut rng = Rng::new(5);
        // ym = 24 .. 35 is group 2
        assert_eq!(f.position(0, 11, 30, false, &mut rng), Some(-0.9f32 as f64));
        assert_eq!(f.position(0, 13, 30, false, &mut rng), None);
        assert_eq!(f.position(0, 11, 12, false, &mut rng), None);
        for _ in 0..50 {
            let v = f.position(0, 11, 30, true, &mut rng).unwrap();
            assert!((-0.95..=-0.85).contains(&v), "{v}");
            // the lowest fibre has no lower neighbour: dithered upwards only
            let v = f.position(0, 10, 30, true, &mut rng).unwrap();
            assert!((-1.0..=-0.95).contains(&v), "{v}");
        }
    }

    #[test]
    fn plane_interpolation_is_exact_for_a_plane() {
        let f = |x: f64, y: f64| 2.0 + 0.5 * x - 0.25 * y;
        let v = plane(
            3.0,
            4.0,
            [0.0, 0.0, f(0.0, 0.0)],
            [0.0, 1.0, f(0.0, 1.0)],
            [1.0, 0.0, f(1.0, 0.0)],
        );
        assert!((v - f(3.0, 4.0)).abs() < 1e-12);
    }

    /// A synthetic beam-spot calibration of an ideal tracker: a spot at
    /// (xt, yt) lights the fibre pair at the nominal position, so the
    /// spot map must give the nominal positions back.
    #[test]
    fn spot_map_reproduces_an_ideal_tracker() {
        let mut g = geometry();
        g.upstream_offset_x_cm = 0.0;
        g.downstream_offset_y_cm = 0.0;
        let fw = g.fiber_width_cm;
        let mut t = Table::new(&["xt", "yt", "Xmu", "Ymu", "Xmd", "Ymd"]);
        for i in 0..NX_SPOT {
            for j in 0..NY_SPOT {
                let xt = -20.0 + 0.5 * i as f64;
                let yt = -15.0 + 0.5 * j as f64;
                let index = |pos: f64| (pos + 192.0 * fw - 0.25 * fw) / (0.5 * fw);
                let xu = xt * (g.source_distance_x_cm + g.z_ux()) / g.source_distance_x_cm;
                let yu = yt * (g.source_distance_y_cm + g.z_uy()) / g.source_distance_y_cm;
                let xd = xt * (g.source_distance_x_cm + g.z_dx()) / g.source_distance_x_cm;
                let yd = yt * (g.source_distance_y_cm + g.z_dy()) / g.source_distance_y_cm;
                t.push_row(&[
                    xt as f32,
                    yt as f32,
                    index(xu) as f32,
                    index(yu) as f32,
                    index(xd) as f32,
                    index(yd) as f32,
                ]);
            }
        }
        let tr = Tracker::new(g, FiberMode::SpotMap, false, None, None);
        assert!(tr.is_err(), "the file is required");
        let map = SpotMap::from_table(&t, &g).unwrap();
        let tr = Tracker {
            g,
            mode: FiberMode::SpotMap,
            dither: false,
            spot: Some(map),
            fiber: None,
        };
        let mut rng = Rng::new(1);
        for (xm, ym) in [(300.0, 400.0), (100.0, 500.0), (600.0, 200.0)] {
            let h = tr.hits(&mut rng, xm, ym, xm, ym).unwrap();
            let nominal = |m: f32| -191.75 * fw + 0.5 * fw * m as f64;
            assert!(
                (h[0] - nominal(xm)).abs() < 1e-3,
                "{} vs {}",
                h[0],
                nominal(xm)
            );
            assert!((h[1] - nominal(ym)).abs() < 1e-3);
            assert!((h[2] - nominal(xm)).abs() < 1e-3);
            assert!((h[3] - nominal(ym)).abs() < 1e-3);
        }
    }
}
