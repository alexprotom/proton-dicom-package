//! The third step: the iterative least-squares solution for the relative
//! stopping power (RSP) of the voxels, `DV_Sequence.C` with
//! `DV_Optimize.C`, for the tracks of one block.
//!
//! For a track i with chords c_ij through voxels j, and `uni` = 1 / width
//! of the grid, the residual is `dp_i = uni (sum_j c_ij RSP_j - WEPL_i)`
//! and the update map `dV_j = sum_i uni c_ij dp_i / sum_i uni c_ij`, the
//! residuals back-projected and normalised by the weight of the voxel.
//! Starting from RSP = 0, every iteration builds `steps` further directions
//! by projecting the previous one forward and back again, P_h = F V_(h-1)
//! and V_h = B P_h, and takes the combination RSP += sum_h K_h V_h that
//! makes the residuals as small as they can be in that space: in odd
//! iterations the squares of the update map (sum dV^2), in even ones those
//! of the residuals (sum dp^2), as the macro alternates.
//!
//! Everything here is in double precision, as in the macros; the
//! projections come from a [`Projector`].

use crate::project::Projector;

/// What the solver is asked to do.
#[derive(Debug, Clone)]
pub struct Settings {
    pub steps: usize,
    pub iterations: usize,
    pub uni: f64,
    /// Voxels along y and z, to find the y slice of a voxel.
    pub ny: usize,
    pub nz: usize,
    /// y slices of the statistics, inclusive.
    pub report: (usize, usize),
    /// Call back with the volume after every step, not only after the
    /// last step of an iteration.
    pub every_step: bool,
    /// After every iteration: RSP >= 0 and total-variation steps, not in
    /// the macros. When anything is done, the next iteration starts from
    /// the update map of the residuals of the changed volume.
    pub after: crate::tv::Superiorization,
}

/// The figures `DV_Sequence.C` prints after every iteration.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stats {
    pub iteration: usize,
    /// Sum of the squared residuals, cm^2.
    pub p_chi2: f64,
    /// Sum of the squared updates, cm^2.
    pub v_chi2: f64,
    /// Residual per track and per voxel, cm.
    pub sigma_p: f64,
    pub sigma_v: f64,
    /// RMS, sum and sum of the magnitudes of the update in the reported
    /// slices, cm.
    pub rms_dv: f64,
    pub sum_dv: f64,
    pub sum_abs_dv: f64,
}

/// What a block gave.
#[derive(Debug, Clone, Default)]
pub struct Summary {
    /// Tracks with solved voxels.
    pub tracks: u64,
    /// Voxels crossed, over all tracks.
    pub crossings: u64,
    /// Voxels crossed by at least one track.
    pub voxels: u64,
    pub stats: Vec<Stats>,
    /// Iterations whose directions were not independent: the last ones
    /// were left out of the solution.
    pub reduced: Vec<(usize, usize)>,
}

/// Solve `a x = b` (n x n, row by row) by Gaussian elimination with partial
/// pivoting; `None` when the matrix is singular to working precision.
pub fn solve(a: &[Vec<f64>], b: &[f64]) -> Option<Vec<f64>> {
    let n = b.len();
    let mut m: Vec<Vec<f64>> = a.iter().map(|r| r[..n].to_vec()).collect();
    let mut x = b.to_vec();
    let size = m.iter().flatten().fold(0.0f64, |s, v| s.max(v.abs()));
    if !(size > 0.0 && size.is_finite()) {
        return None;
    }
    for k in 0..n {
        let p = (k..n).max_by(|&i, &j| m[i][k].abs().total_cmp(&m[j][k].abs()))?;
        if m[p][k].abs() <= 1e-15 * size {
            return None;
        }
        m.swap(k, p);
        x.swap(k, p);
        let (pivot, rest) = m.split_at_mut(k + 1);
        let pivot = &pivot[k];
        for (i, row) in rest.iter_mut().enumerate() {
            let f = row[k] / pivot[k];
            if f != 0.0 {
                for (a, b) in row[k..n].iter_mut().zip(&pivot[k..n]) {
                    *a -= f * b;
                }
                x[k + 1 + i] -= f * x[k];
            }
        }
    }
    for k in (0..n).rev() {
        let s: f64 = (k + 1..n).map(|j| m[k][j] * x[j]).sum();
        x[k] = (x[k] - s) / m[k][k];
    }
    x.iter().all(|v| v.is_finite()).then_some(x)
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// The solution in the first `n` directions, or with fewer when those
/// are not independent; with the number used.
fn coefficients(q: &[Vec<f64>], p: &[f64], n: usize) -> (Vec<f64>, usize) {
    for m in (1..=n).rev() {
        if let Some(k) = solve(&q[..m], &p[..m]) {
            return (k, m);
        }
    }
    (Vec::new(), 0)
}

/// Where the volume goes after a step: `(iteration, step, rsp)`.
pub type VolumeSink<'a> = dyn FnMut(usize, usize, &[f64]) -> Result<(), String> + 'a;

/// Reconstruct one block: `wepl` of every track, the projections of
/// `proj`. `volume(iteration, step, rsp)` gets the RSP after every step
/// (with `every_step`) or after the last step of every iteration;
/// `progress` hears what is being done.
pub fn run(
    proj: &mut dyn Projector,
    wepl: &[f32],
    s: &Settings,
    volume: &mut VolumeSink<'_>,
    progress: &mut dyn FnMut(&str),
) -> Result<Summary, String> {
    let uni = s.uni;
    progress("walking the tracks");
    let counts = proj.counts()?;
    let valid: Vec<bool> = counts.iter().map(|c| *c > 0).collect();
    let p_count = valid.iter().filter(|v| **v).count() as u64;
    let pv_count: u64 = counts.iter().map(|c| u64::from(*c)).sum();
    if p_count == 0 {
        return Err("no track of the block crosses a voxel that is solved".into());
    }

    // ---- the start: RSP = 0, residuals = -WEPL ---------------------------
    progress("weights of the voxels");
    let weight = proj.backward(None)?;
    let mut dp: Vec<f64> = wepl
        .iter()
        .zip(&valid)
        .map(|(w, v)| if *v { -uni * f64::from(*w) } else { 0.0 })
        .collect();
    progress("first back projection");
    let mut dv = proj.backward(Some(&dp))?;
    let mut v_count = 0u64;
    for (d, w) in dv.iter_mut().zip(&weight) {
        if *w > 0.0 {
            *d /= w;
            v_count += 1;
        }
    }
    let mut rsp = vec![0.0f64; dv.len()];
    let figures = |iteration: usize, dp: &[f64], dv: &[f64]| {
        let p_chi2 = dot(dp, dp) / (uni * uni);
        let v_chi2 = dot(dv, dv) / (uni * uni);
        let (mut sum, mut total, mut total2) = (0.0, 0.0, 0.0);
        for (i, d) in dv.iter().enumerate() {
            let y = (i % (s.ny * s.nz)) / s.nz;
            if y >= s.report.0 && y <= s.report.1 {
                sum += d;
                total += d.abs();
                total2 += d * d;
            }
        }
        let vc = v_count.max(1) as f64;
        let per_voxel = pv_count as f64 / vc;
        let free = if v_count < p_count {
            (p_count - v_count) as f64
        } else {
            p_count as f64
        };
        let sigma_p = (p_chi2 / free).sqrt();
        Stats {
            iteration,
            p_chi2,
            v_chi2,
            sigma_p,
            sigma_v: sigma_p / per_voxel.sqrt(),
            rms_dv: (total2 / (uni * uni) / vc).sqrt(),
            sum_dv: sum / uni,
            sum_abs_dv: total / uni,
        }
    };
    let mut summary = Summary {
        tracks: p_count,
        crossings: pv_count,
        voxels: v_count,
        stats: vec![figures(0, &dp, &dv)],
        reduced: Vec::new(),
    };

    let crossed: Vec<bool> = weight.iter().map(|w| *w > 0.0).collect();
    let n = s.steps;
    let floor = if s.after.non_negative {
        0.0
    } else {
        f64::NEG_INFINITY
    };
    for iteration in 1..=s.iterations {
        let before = s.after.active().then(|| rsp.clone());
        let dv_chi2 = iteration % 2 == 1;
        // P[0] = dp, V[0] = dv; then P[h] = F V[h-1], V[h] = B P[h] / weight.
        let mut p_dirs: Vec<Vec<f64>> = Vec::with_capacity(n + 1);
        let mut v_dirs: Vec<Vec<f64>> = Vec::with_capacity(n + 1);
        p_dirs.push(std::mem::take(&mut dp));
        v_dirs.push(std::mem::take(&mut dv));
        for h in 1..=n {
            progress(&format!("iteration {iteration}, step {h}"));
            let p = proj.forward(&v_dirs[h - 1])?;
            let mut v = proj.backward(Some(&p))?;
            for (d, w) in v.iter_mut().zip(&weight) {
                if *w > 0.0 {
                    *d /= w;
                }
            }
            p_dirs.push(p);
            v_dirs.push(v);
        }

        // The small system: Q K = p.
        let space = |a: usize, b: usize| {
            if dv_chi2 {
                dot(&v_dirs[a], &v_dirs[b])
            } else {
                dot(&p_dirs[a], &p_dirs[b])
            }
        };
        // Symmetric, Q[i][j] = Q[j][i]: the same product either way round.
        let q: Vec<Vec<f64>> = (0..n)
            .map(|i| (0..n).map(|j| space(i.max(j) + 1, i.min(j) + 1)).collect())
            .collect();
        let rhs: Vec<f64> = (0..n).map(|h| -space(0, h + 1)).collect();

        if s.every_step {
            // After step m: the solution in the first m directions, what
            // this iteration gives with `steps = m`.
            for m in 1..n {
                let (k, used) = coefficients(&q, &rhs, m);
                let mut partial = rsp.clone();
                for (h, kh) in k.iter().enumerate().take(used) {
                    for (r, v) in partial.iter_mut().zip(&v_dirs[h]) {
                        *r += kh * v;
                    }
                }
                for (r, c) in partial.iter_mut().zip(&crossed) {
                    if *c {
                        *r = r.max(floor);
                    }
                }
                volume(iteration, m, &partial)?;
            }
        }
        let (k, used) = coefficients(&q, &rhs, n);
        if used < n {
            summary.reduced.push((iteration, used));
        }
        let mut new_dv = v_dirs[0].clone();
        for (h, kh) in k.iter().enumerate() {
            for (r, v) in rsp.iter_mut().zip(&v_dirs[h]) {
                *r += kh * v;
            }
            for (d, v) in new_dv.iter_mut().zip(&v_dirs[h + 1]) {
                *d += kh * v;
            }
        }
        drop(v_dirs);
        drop(p_dirs);
        if let Some(before) = &before {
            progress(&format!("iteration {iteration}, constraints"));
            s.after.apply(&mut rsp, before, &crossed, v_count);
        }
        volume(iteration, n, &rsp)?;

        // The residuals of the new volume.
        progress(&format!("iteration {iteration}, residuals"));
        let forward = proj.forward(&rsp)?;
        dp = forward
            .iter()
            .zip(wepl)
            .zip(&valid)
            .map(|((f, w), v)| if *v { f - uni * f64::from(*w) } else { 0.0 })
            .collect();
        dv = if before.is_some() {
            // The volume is not where the directions took it: the update
            // map of its own residuals.
            let mut fresh = proj.backward(Some(&dp))?;
            for (d, w) in fresh.iter_mut().zip(&weight) {
                if *w > 0.0 {
                    *d /= w;
                }
            }
            fresh
        } else {
            new_dv
        };
        summary.stats.push(figures(iteration, &dp, &dv));
    }
    Ok(summary)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn small_systems_are_solved_and_singular_ones_refused() {
        let a = vec![
            vec![4.0, 1.0, 2.0],
            vec![1.0, 3.0, 0.5],
            vec![2.0, 0.5, 5.0],
        ];
        let x = solve(&a, &[1.0, 2.0, 3.0]).unwrap();
        for i in 0..3 {
            let r: f64 = (0..3).map(|j| a[i][j] * x[j]).sum();
            assert!((r - [1.0, 2.0, 3.0][i]).abs() < 1e-12);
        }
        let singular = vec![vec![1.0, 2.0], vec![2.0, 4.0]];
        assert!(solve(&singular, &[1.0, 2.0]).is_none());
        // ... and the leading part that is regular is used instead.
        let (k, used) = coefficients(&singular, &[1.0, 2.0], 2);
        assert_eq!((k, used), (vec![1.0], 1));
        assert!(solve(&[vec![0.0]], &[1.0]).is_none());
    }

    /// A projector on an explicit matrix: tracks x voxels of chords.
    pub(crate) struct Matrix {
        pub(crate) chords: Vec<Vec<f64>>,
        pub(crate) uni: f64,
    }

    impl Projector for Matrix {
        fn describe(&self) -> String {
            "matrix".into()
        }
        fn len(&self) -> usize {
            self.chords.len()
        }
        fn counts(&mut self) -> Result<Vec<u32>, String> {
            Ok(self
                .chords
                .iter()
                .map(|r| r.iter().filter(|c| **c > 0.0).count() as u32)
                .collect())
        }
        fn forward_part(
            &mut self,
            field: &[f64],
            part: std::ops::Range<usize>,
        ) -> Result<Vec<f64>, String> {
            Ok(self.chords[part]
                .iter()
                .map(|r| self.uni * dot(r, field))
                .collect())
        }
        fn backward_part(
            &mut self,
            values: Option<&[f64]>,
            part: std::ops::Range<usize>,
        ) -> Result<Vec<f64>, String> {
            let mut out = vec![0.0; self.chords[0].len()];
            for (i, r) in self.chords[part].iter().enumerate() {
                let v = values.map_or(1.0, |v| v[i]);
                for (o, c) in out.iter_mut().zip(r) {
                    *o += self.uni * c * v;
                }
            }
            Ok(out)
        }
    }

    #[test]
    fn a_consistent_problem_converges_to_its_solution() {
        // Four voxels in a 2 x 2 square (y = 0, x and z in 0..2) and the
        // rows, columns and diagonals through them.
        let truth = [1.0, 1.3, 0.2, 1.0];
        let chords = vec![
            vec![1.0, 1.0, 0.0, 0.0],
            vec![0.0, 0.0, 1.0, 1.0],
            vec![1.0, 0.0, 1.0, 0.0],
            vec![0.0, 1.0, 0.0, 1.0],
            vec![1.414, 0.0, 0.0, 1.414],
            vec![0.0, 1.414, 1.414, 0.0],
            vec![1.0, 0.5, 0.0, 0.0],
        ];
        let wepl: Vec<f32> = chords.iter().map(|r| dot(r, &truth) as f32).collect();
        let mut m = Matrix { chords, uni: 0.5 };
        let s = Settings {
            steps: 3,
            iterations: 6,
            uni: 0.5,
            ny: 1,
            nz: 2,
            report: (0, 0),
            every_step: true,
            after: crate::tv::Superiorization {
                non_negative: false,
                steps: 0,
                weight: 0.0,
                dims: [2, 1, 2],
                inside: vec![true; 4],
                threads: 1,
            },
        };
        let mut seen = Vec::new();
        let mut last = Vec::new();
        let summary = run(
            &mut m,
            &wepl,
            &s,
            &mut |it, step, rsp| {
                seen.push((it, step));
                last = rsp.to_vec();
                Ok(())
            },
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(seen.len(), 6 * 3);
        assert_eq!(seen[..4], [(1, 1), (1, 2), (1, 3), (2, 1)]);
        for (r, t) in last.iter().zip(&truth) {
            assert!((r - t).abs() < 1e-3, "{last:?}");
        }
        let first = summary.stats[0].p_chi2;
        let end = summary.stats.last().unwrap().p_chi2;
        assert!(end < 1e-6 * first, "{first} -> {end}");
        assert_eq!((summary.tracks, summary.voxels), (7, 4));
    }
}
