//! The iterative least-squares solver for the RSP volume (`DV_Sequence.C`,
//! `DV_Optimize.C`).
//!
//! For every track `i` the residual `dp_i = uni * (sum_j chord_ij RSP_j -
//! WEPL_i)` (uni = 1 / volume width) is back-projected into the voxel
//! update `dV_j = sum_i uni chord_ij dp_i / sum_i uni chord_ij`. Each cycle
//! builds `N` further directions by alternately forward- and
//! back-projecting the previous one, then finds the combination of these
//! directions that minimises either the residual chi² (even cycles) or the
//! update chi² (odd cycles), and applies it to the RSP.

use crate::rspmap::RspVolume;
use crate::voxel::{Grid, Inside, Scratch, TrackStore};
use rayon::prelude::*;

#[derive(Debug, Clone)]
pub struct DvOptions {
    /// Directions per cycle (nSteps).
    pub steps: usize,
    /// Cycles (nIt).
    pub iterations: usize,
    /// Weight voxel updates by `1 - j / nV` along the track.
    pub j_weight: bool,
    /// Drop tracks whose initial residual (cm) exceeds this (0: none).
    pub dp_cut: f64,
    /// A previous solution: the initial RSP when `start_from_map`, and the
    /// map against which `dp_cut` judges the residuals.
    pub map: Option<Vec<f32>>,
    pub start_from_map: bool,
    /// y slices reported in the statistics.
    pub low_slice: usize,
    pub high_slice: usize,
}

/// Figures printed after every cycle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DvStats {
    /// Sum of squared residuals (cm²) and squared updates (cm²).
    pub pchi2: f64,
    pub vchi2: f64,
    /// Residual per track and per voxel (cm).
    pub sigma_p: f64,
    pub sigma_v: f64,
    /// RMS, sum and sum of magnitudes of the update in the reported slices (cm).
    pub rms_dv: f64,
    pub sum_dv: f64,
    pub sum_abs_dv: f64,
}

/// Split `0 .. n` into one contiguous range per thread.
fn ranges(n: usize) -> Vec<std::ops::Range<usize>> {
    let t = rayon::current_num_threads().max(1);
    let chunk = n.div_ceil(t).max(1);
    (0..n)
        .step_by(chunk)
        .map(|s| s..(s + chunk).min(n))
        .collect()
}

/// Forward projection `out_i = uni * sum_j chord_ij field_j` for every track.
fn forward(
    grid: &Grid,
    inside: &Inside,
    store: &TrackStore,
    field: &[f64],
    uni: f64,
    out: &mut [f64],
) {
    let n = out.len();
    out.par_chunks_mut(4096).enumerate().for_each(|(c, chunk)| {
        let mut scratch = Scratch::default();
        for (k, o) in chunk.iter_mut().enumerate() {
            let i = c * 4096 + k;
            if i >= n {
                break;
            }
            *o = store.with_track(i, grid, inside, &mut scratch, |v, ch| {
                let mut s = 0.0;
                for (&vox, &chord) in v.iter().zip(ch) {
                    s += uni * (chord as f64 * Grid::CHORD_UNIT) * field[vox as usize];
                }
                s
            });
        }
    });
}

/// Back projection: `acc_j += uni * w_j * chord_ij * value_i` and, when
/// `weights` is given, `weights_j += uni * w_j * chord_ij`, with `w_j = 1 -
/// j / nV` when `j_weight`. Returns the number of tracks with voxels and the
/// number of (track, voxel) pairs.
#[allow(clippy::too_many_arguments)]
fn backward(
    grid: &Grid,
    inside: &Inside,
    store: &TrackStore,
    value: &[f64],
    uni: f64,
    j_weight: bool,
    acc: &mut [f64],
    mut weights: Option<&mut [f64]>,
) -> (usize, usize) {
    let n_vox = grid.n_voxels();
    let n = value.len();
    let with_weights = weights.is_some();
    let partials: Vec<(Vec<f64>, Vec<f64>, usize, usize)> = ranges(n)
        .into_par_iter()
        .map(|r| {
            let mut a = vec![0.0f64; n_vox];
            let mut w = if with_weights {
                vec![0.0f64; n_vox]
            } else {
                Vec::new()
            };
            let mut scratch = Scratch::default();
            let (mut tracks, mut pairs) = (0usize, 0usize);
            for i in r {
                let dp = value[i];
                store.with_track(i, grid, inside, &mut scratch, |v, ch| {
                    let nv = v.len();
                    if nv == 0 {
                        return;
                    }
                    tracks += 1;
                    pairs += nv;
                    for (j, (&vox, &chord)) in v.iter().zip(ch).enumerate() {
                        let jw = if j_weight {
                            1.0 - j as f64 / nv as f64
                        } else {
                            1.0
                        };
                        let c = uni * jw * chord as f64 * Grid::CHORD_UNIT;
                        a[vox as usize] += c * dp;
                        if with_weights {
                            w[vox as usize] += c;
                        }
                    }
                });
            }
            (a, w, tracks, pairs)
        })
        .collect();
    let (mut tracks, mut pairs) = (0, 0);
    for (a, w, t, p) in partials {
        tracks += t;
        pairs += p;
        for (x, y) in acc.iter_mut().zip(&a) {
            *x += y;
        }
        if let Some(ws) = weights.as_deref_mut() {
            for (x, y) in ws.iter_mut().zip(&w) {
                *x += y;
            }
        }
    }
    (tracks, pairs)
}

/// Solve `a x = b` by Gaussian elimination with partial pivoting; None when
/// the matrix is singular.
pub fn solve_linear(mut a: Vec<Vec<f64>>, mut b: Vec<f64>) -> Option<Vec<f64>> {
    let n = b.len();
    let scale = a
        .iter()
        .flatten()
        .fold(0.0f64, |m, v| m.max(v.abs()))
        .max(f64::MIN_POSITIVE);
    for k in 0..n {
        let p = (k..n).max_by(|&i, &j| a[i][k].abs().partial_cmp(&a[j][k].abs()).unwrap())?;
        if a[p][k].abs() <= 1e-18 * scale {
            return None;
        }
        a.swap(k, p);
        b.swap(k, p);
        let row_k = a[k].clone();
        for i in k + 1..n {
            let f = a[i][k] / row_k[k];
            if f != 0.0 {
                for (aij, akj) in a[i][k..].iter_mut().zip(&row_k[k..]) {
                    *aij -= f * akj;
                }
                b[i] -= f * b[k];
            }
        }
    }
    let mut x = vec![0.0; n];
    for k in (0..n).rev() {
        let s: f64 = (k + 1..n).map(|j| a[k][j] * x[j]).sum();
        x[k] = (b[k] - s) / a[k][k];
    }
    Some(x)
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.par_iter().zip(b).map(|(x, y)| x * y).sum()
}

/// `DV_Optimize`: one cycle of `n` directions. Updates `rsp` and `dv`.
#[allow(clippy::too_many_arguments)]
fn dv_optimize(
    grid: &Grid,
    inside: &Inside,
    store: &TrackStore,
    dp: &[f64],
    dv: &mut [f64],
    dweight: &[f64],
    rsp: &mut [f64],
    uni: f64,
    n: usize,
    dvchi2: bool,
    j_weight: bool,
    log: &mut dyn FnMut(&str),
) {
    let n_ev = dp.len();
    let n_vox = rsp.len();
    let mut p: Vec<Vec<f64>> = Vec::with_capacity(n + 1);
    let mut v: Vec<Vec<f64>> = Vec::with_capacity(n + 1);
    p.push(dp.to_vec());
    v.push(dv.to_vec());
    for h in 1..=n {
        let mut ph = vec![0.0; n_ev];
        forward(grid, inside, store, &v[h - 1], uni, &mut ph);
        let mut vh = vec![0.0; n_vox];
        backward(grid, inside, store, &ph, uni, j_weight, &mut vh, None);
        for (x, &w) in vh.iter_mut().zip(dweight) {
            if w > 0.0 {
                *x /= w;
            }
        }
        p.push(ph);
        v.push(vh);
    }
    let series: &[Vec<f64>] = if dvchi2 { &v } else { &p };
    let mut q = vec![vec![0.0; n]; n];
    for i in 0..n {
        for j in 0..=i {
            q[i][j] = dot(&series[i + 1], &series[j + 1]);
            q[j][i] = q[i][j];
        }
    }
    let rhs: Vec<f64> = (0..n).map(|h| -dot(&series[0], &series[h + 1])).collect();
    let Some(k) = solve_linear(q.clone(), rhs.clone()) else {
        log("warning: singular direction matrix, cycle skipped");
        return;
    };
    let mut chi2_change = 0.0;
    for i in 0..n {
        chi2_change -= 2.0 * k[i] * rhs[i];
        for j in 0..n {
            chi2_change += k[i] * k[j] * q[i][j];
        }
    }
    log(&format!(
        "coefficients {} (chi2 change {chi2_change:.6e})",
        k.iter()
            .map(|x| format!("{x:.6}"))
            .collect::<Vec<_>>()
            .join(" ")
    ));
    rsp.par_iter_mut()
        .zip(dv.par_iter_mut())
        .enumerate()
        .for_each(|(i, (r, d))| {
            for h in 0..n {
                *r += k[h] * v[h][i];
                *d += k[h] * v[h + 1][i];
            }
        });
}

/// `DV_Sequence`: the full reconstruction of one block. The volume holds
/// iteration 0 (the initial RSP and first update) and one entry per cycle.
pub fn dv_sequence(
    grid: &Grid,
    inside: &Inside,
    store: &mut TrackStore,
    wepl: &[f64],
    opt: &DvOptions,
    log: &mut dyn FnMut(&str),
) -> Result<(RspVolume, Vec<DvStats>), String> {
    let n_vox = grid.n_voxels();
    let n_ev = wepl.len();
    if store.n_tracks() != n_ev {
        return Err("track store and WEPL list differ in length".into());
    }
    let uni = 1.0 / (grid.pixel_size * grid.bins_x as f64);
    let (lo, hi) = (
        opt.low_slice,
        opt.high_slice.min(grid.bins_y.saturating_sub(1)),
    );

    let mut rsp: Vec<f64> = match &opt.map {
        Some(m) if m.len() == n_vox => m.iter().map(|&v| v as f64).collect(),
        Some(m) => {
            return Err(format!(
                "the start map has {} voxels, the grid {n_vox}",
                m.len()
            ));
        }
        None => vec![0.0; n_vox],
    };
    let use_map = opt.start_from_map || opt.dp_cut > 0.0;
    if use_map && opt.map.is_none() {
        return Err("start_from_file / dp_cut need a start map".into());
    }

    // initial residuals
    let mut dp = vec![0.0f64; n_ev];
    if use_map {
        forward(grid, inside, store, &rsp, uni, &mut dp);
    }
    let mut scratch = Scratch::default();
    let mut dropped = 0usize;
    for i in 0..n_ev {
        let nv = store.with_track(i, grid, inside, &mut scratch, |v, _| v.len());
        if nv == 0 {
            dp[i] = 0.0;
            continue;
        }
        dp[i] -= uni * wepl[i];
        if opt.dp_cut > 0.0 {
            if (dp[i] / uni).abs() > opt.dp_cut {
                dp[i] = 0.0;
                store.clear_track(i);
                dropped += 1;
                continue;
            }
            if !opt.start_from_map {
                dp[i] = -uni * wepl[i];
            }
        }
    }
    if opt.dp_cut > 0.0 {
        log(&format!("{dropped} tracks dropped by dp_cut"));
    }
    if !opt.start_from_map {
        rsp.iter_mut().for_each(|r| *r = 0.0);
    }

    let mut dv = vec![0.0f64; n_vox];
    let mut dweight = vec![0.0f64; n_vox];
    let (p_count, pv_count) = backward(
        grid,
        inside,
        store,
        &dp,
        uni,
        opt.j_weight,
        &mut dv,
        Some(&mut dweight),
    );
    let mut v_count = 0usize;
    for (d, &w) in dv.iter_mut().zip(&dweight) {
        if w > 0.0 {
            *d /= w;
            v_count += 1;
        }
    }
    if p_count == 0 || v_count == 0 {
        return Err("no track crosses the solved region".into());
    }
    let npv = pv_count as f64 / v_count as f64;
    let stats_of = |dp: &[f64], dv: &[f64]| -> DvStats {
        let pchi2: f64 = dp.iter().map(|x| x * x).sum();
        let vchi2: f64 = dv.iter().map(|x| x * x).sum();
        let (mut sum, mut total, mut total2) = (0.0, 0.0, 0.0);
        for (i, &d) in dv.iter().enumerate() {
            let (_, y, _) = grid.coords(i);
            if y >= lo && y <= hi {
                sum += d;
                total += d.abs();
                total2 += d * d;
            }
        }
        let rms_dv = ((total2 / (uni * uni)) / v_count as f64).sqrt();
        let sigma_p = if v_count < p_count {
            ((pchi2 / (uni * uni)) / (p_count - v_count) as f64).sqrt()
        } else {
            ((pchi2 / (uni * uni)) / p_count as f64).sqrt()
        };
        DvStats {
            pchi2: pchi2 / (uni * uni),
            vchi2: vchi2 / (uni * uni),
            sigma_p,
            sigma_v: sigma_p / npv.sqrt(),
            rms_dv,
            sum_dv: sum / uni,
            sum_abs_dv: total / uni,
        }
    };
    let report = |s: &DvStats, prev: Option<&DvStats>, log: &mut dyn FnMut(&str)| {
        let pct = |now: f64, before: f64| -> String {
            if before > 0.0 {
                format!(" ({:+.2}%)", 100.0 * (now / before - 1.0))
            } else {
                String::new()
            }
        };
        log(&format!(
            "pChi2 = {:.6e}{}",
            s.pchi2,
            prev.map_or(String::new(), |p| pct(s.pchi2, p.pchi2))
        ));
        log(&format!(
            "vChi2 = {:.6e}{}",
            s.vchi2,
            prev.map_or(String::new(), |p| pct(s.vchi2, p.vchi2))
        ));
        log(&format!("SigmaP = {:.4} mm", 10.0 * s.sigma_p));
        log(&format!("SigmaV = {:.4} mm", 10.0 * s.sigma_v));
        log(&format!(
            "RMS DV = {:.4} mm ({:.1}% of SigmaV)",
            10.0 * s.rms_dv,
            100.0 * s.rms_dv / s.sigma_v
        ));
        log(&format!(
            "Sum of DV = {:.6} ({:.1}% of Sum of |DV|)",
            s.sum_dv,
            if s.sum_abs_dv > 0.0 {
                100.0 * s.sum_dv.abs() / s.sum_abs_dv
            } else {
                0.0
            }
        ));
        log(&format!(
            "Sum of |DV| = {:.6}{}",
            s.sum_abs_dv,
            prev.map_or(String::new(), |p| pct(s.sum_abs_dv, p.sum_abs_dv))
        ));
    };

    let mut volume = RspVolume {
        grid: *grid,
        rsp: Vec::with_capacity(opt.iterations + 1),
        dev: Vec::with_capacity(opt.iterations + 1),
    };
    let mut all_stats = Vec::with_capacity(opt.iterations + 1);
    volume.rsp.push(rsp.iter().map(|&v| v as f32).collect());
    volume.dev.push(dv.iter().map(|&v| v as f32).collect());
    let mut stats = stats_of(&dp, &dv);
    log(&format!(
        "{n_ev} tracks, {p_count} with voxels, {v_count} voxels hit, {npv:.1} tracks per voxel"
    ));
    log("iteration 0");
    report(&stats, None, log);
    all_stats.push(stats);

    for cycle in 1..=opt.iterations {
        log(&format!("iteration {cycle}"));
        let dvchi2 = cycle % 2 == 1;
        dv_optimize(
            grid,
            inside,
            store,
            &dp,
            &mut dv,
            &dweight,
            &mut rsp,
            uni,
            opt.steps,
            dvchi2,
            opt.j_weight,
            log,
        );
        forward(grid, inside, store, &rsp, uni, &mut dp);
        for i in 0..n_ev {
            let nv = store.with_track(i, grid, inside, &mut scratch, |v, _| v.len());
            dp[i] = if nv == 0 { 0.0 } else { dp[i] - uni * wepl[i] };
        }
        volume.rsp.push(rsp.iter().map(|&v| v as f32).collect());
        volume.dev.push(dv.iter().map(|&v| v as f32).collect());
        let s = stats_of(&dp, &dv);
        report(&s, Some(&stats), log);
        stats = s;
        all_stats.push(stats);
    }
    Ok((volume, all_stats))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{SolveRegion, Storage};
    use crate::mlp_steps::{MlpSteps, MlpTrack};
    use crate::voxel::{load_tracks, voxel_chord};

    #[test]
    fn linear_solver() {
        let a = vec![vec![2.0, 1.0], vec![1.0, 3.0]];
        let x = solve_linear(a, vec![3.0, 5.0]).unwrap();
        assert!((x[0] - 0.8).abs() < 1e-12 && (x[1] - 1.4).abs() < 1e-12);
        assert!(solve_linear(vec![vec![1.0, 2.0], vec![2.0, 4.0]], vec![1.0, 2.0]).is_none());
    }

    /// A disc of RSP 1 in a 10 cm box, parallel beams from 36 angles with
    /// exact WEPLs: the solver must recover the disc.
    #[test]
    fn reconstructs_a_disc_phantom() {
        let grid = Grid {
            bins_x: 20,
            bins_y: 3,
            bins_z: 20,
            pixel_size: 0.5,
            ylow: -0.75,
        };
        let all = Inside::new(&grid, SolveRegion::All, None).unwrap();
        let region = Inside::new(&grid, SolveRegion::Cylinder, None).unwrap();
        let mut truth = vec![0.0f64; grid.n_voxels()];
        for (v, t) in truth.iter_mut().enumerate() {
            let (x, y, z) = grid.coords(v);
            let (cx, _, cz) = grid.centre(x, y, z);
            if (cx * cx + cz * cz).sqrt() < 3.0 {
                *t = 1.0;
            }
        }
        let mut tracks = Vec::new();
        for a in 0..36 {
            let th = (a as f64) * 5.0f64.to_radians();
            let (s, c) = th.sin_cos();
            for k in 0..37 {
                let off = -4.5 + 0.25 * k as f64;
                for y in [-0.5f32, 0.0, 0.5] {
                    // a line at distance `off` from the centre, direction (c, s)
                    let p0 = [(-c * 8.0 - s * off) as f32, y, (-s * 8.0 + c * off) as f32];
                    let p1 = [(c * 8.0 - s * off) as f32, y, (s * 8.0 + c * off) as f32];
                    let (v, ch) = voxel_chord(&grid, &all, &[p0, p1]);
                    let wepl: f64 = v
                        .iter()
                        .zip(&ch)
                        .map(|(&v, &c)| truth[v as usize] * c as f64)
                        .sum();
                    tracks.push(MlpTrack {
                        wepl: wepl as f32,
                        angle: (a * 5) as f32,
                        points: vec![p0, p1],
                    });
                }
            }
        }
        let mlp = MlpSteps { tracks };
        let (mut store, wepl) = load_tracks(&grid, &region, &mlp, Storage::Voxels, 1.0).unwrap();
        let opt = DvOptions {
            steps: 5,
            iterations: 6,
            j_weight: false,
            dp_cut: 0.0,
            map: None,
            start_from_map: false,
            low_slice: 0,
            high_slice: 2,
        };
        let mut lines = Vec::new();
        let (vol, stats) = dv_sequence(&grid, &region, &mut store, &wepl, &opt, &mut |s| {
            lines.push(s.to_string())
        })
        .unwrap();
        assert_eq!(vol.n_iterations(), 7);
        assert!(
            stats.last().unwrap().pchi2 < 0.05 * stats[0].pchi2,
            "{stats:?}"
        );
        let last = vol.rsp.last().unwrap();
        let mut err_in = 0.0f64;
        let mut n_in = 0;
        let mut err_out = 0.0f64;
        let mut n_out = 0;
        for (v, &value) in last.iter().enumerate() {
            if !region.get(v) {
                continue;
            }
            let (x, y, z) = grid.coords(v);
            let (cx, _, cz) = grid.centre(x, y, z);
            let r = (cx * cx + cz * cz).sqrt();
            if r < 2.0 {
                err_in += (value as f64 - 1.0).abs();
                n_in += 1;
            } else if r > 4.0 {
                err_out += value as f64;
                n_out += 1;
            }
        }
        let (mean_in, mean_out) = (err_in / n_in as f64, err_out / n_out as f64);
        assert!(mean_in < 0.1, "inside error {mean_in}");
        assert!(mean_out.abs() < 0.1, "outside error {mean_out}");
        assert!(lines.iter().any(|l| l.starts_with("pChi2")));
    }
}
