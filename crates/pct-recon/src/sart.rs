//! The improved solver: OS-SART (ordered-subsets simultaneous algebraic
//! reconstruction) with the RSP kept non-negative and with total-variation
//! superiorization, for the tracks of one block.
//!
//! The projections of the block are dealt into subsets, every n-th
//! projection into the same one, so that each subset looks at the object
//! from angles far apart. An iteration goes through the subsets one after
//! the other, in an order that keeps successive subsets apart in angle too,
//! and updates the volume after each:
//!
//! ```text
//! RSP_j += relaxation * sum_i c_ij (WEPL_i - sum_k c_ik RSP_k) / L_i / sum_i c_ij
//! ```
//!
//! over the tracks i of the subset, with c_ij the chord of track i in voxel
//! j and L_i the length of track i in the solved voxels; then
//! `RSP_j = max(RSP_j, 0)`. Each update is a projection of the volume onto
//! the measurements of a few angles, so an iteration moves the volume as
//! far as many iterations of a method that looks at all angles at once.
//!
//! The DV sequence finds the least-squares solution, and with 36 angles and
//! noise in every WEPL that solution has streaks along the projection
//! directions and grain that grow from one iteration to the next. After
//! each iteration, `tv_steps` steps against the gradient of the total
//! variation (`crate::tv`) take them out again; each step is `tv_weight`
//! times as long as the change the measurements made in that iteration (as
//! in ASD-POCS, Sidky and Pan 2008), so the smoothing follows the data and
//! fades when the data no longer change the volume.

use crate::project::Projector;
use crate::tv;
use std::ops::Range;

/// What the solver is asked to do.
#[derive(Debug, Clone)]
pub struct Settings {
    pub iterations: usize,
    /// `1 / (voxel size x voxels along x)`, the scale every projection
    /// carries.
    pub uni: f64,
    pub relaxation: f64,
    /// RSP >= 0 and the total-variation steps; `non_negative` is applied
    /// after every subset.
    pub after: tv::Superiorization,
}

/// The figures of an iteration.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stats {
    pub iteration: usize,
    /// RMS of WEPL - sum c RSP over the tracks, each taken just before its
    /// subset updated the volume, cm.
    pub sigma_p: f64,
    /// RMS change of the solved voxels by the measurements, RSP.
    pub data_change: f64,
    /// RMS change by the total-variation steps, RSP.
    pub tv_change: f64,
    /// Total variation of the volume at the end of the iteration, per voxel.
    pub tv: f64,
}

/// What a block gave.
#[derive(Debug, Clone, Default)]
pub struct Summary {
    pub tracks: u64,
    pub crossings: u64,
    pub voxels: u64,
    pub stats: Vec<Stats>,
}

/// The order in which `n` subsets of interleaved angles are visited: each
/// next one as far in angle from those before it as possible (subset k
/// starts k projections into the turn).
pub fn order(n: usize) -> Vec<usize> {
    let mut chosen = vec![0usize];
    while chosen.len() < n {
        let distance = |k: usize| {
            chosen
                .iter()
                .map(|&c| {
                    let d = k.abs_diff(c);
                    d.min(n - d)
                })
                .min()
                .unwrap_or(n)
        };
        let next = (0..n)
            .filter(|k| !chosen.contains(k))
            .max_by_key(|&k| (distance(k), std::cmp::Reverse(k)))
            .unwrap_or(0);
        chosen.push(next);
    }
    chosen.truncate(n);
    chosen
}

/// Where the volume goes after an iteration: `(iteration, rsp)`.
pub type VolumeSink<'a> = dyn FnMut(usize, &[f64]) -> Result<(), String> + 'a;

/// Reconstruct one block: `wepl` of every track, `parts` the tracks of each
/// subset (ranges that together are all tracks), the projections of
/// `proj`. `volume(iteration, rsp)` gets the RSP after every iteration.
pub fn run(
    proj: &mut dyn Projector,
    wepl: &[f32],
    parts: &[Range<usize>],
    s: &Settings,
    volume: &mut VolumeSink<'_>,
    progress: &mut dyn FnMut(&str),
) -> Result<Summary, String> {
    let voxels: usize = s.after.dims.iter().product();
    progress("walking the tracks");
    let counts = proj.counts()?;
    let valid: Vec<bool> = counts.iter().map(|c| *c > 0).collect();
    let p_count = valid.iter().filter(|v| **v).count() as u64;
    if p_count == 0 {
        return Err("no track of the block crosses a voxel that is solved".into());
    }

    // L_i: the length of every track in the solved voxels (times uni, as
    // every projection is).
    progress("lengths of the tracks");
    let lengths = proj.forward(&vec![1.0; voxels])?;
    // sum_i c_ij of every subset.
    let mut weights: Vec<Vec<f32>> = Vec::with_capacity(parts.len());
    for (t, part) in parts.iter().enumerate() {
        progress(&format!("weights of the voxels, subset {}", t + 1));
        let w = proj.backward_part(None, part.clone())?;
        weights.push(w.into_iter().map(|v| v as f32).collect());
    }
    let crossed: Vec<bool> = (0..voxels)
        .map(|v| weights.iter().any(|w| w[v] > 0.0))
        .collect();
    let v_count = crossed.iter().filter(|c| **c).count() as u64;
    let floor = if s.after.non_negative {
        0.0
    } else {
        f64::NEG_INFINITY
    };

    let mut summary = Summary {
        tracks: p_count,
        crossings: counts.iter().map(|c| u64::from(*c)).sum(),
        voxels: v_count,
        stats: Vec::new(),
    };
    let mut rsp = vec![0.0f64; voxels];
    let visit = order(parts.len());
    for iteration in 1..=s.iterations {
        let before = rsp.clone();
        let mut chi2 = 0.0f64;
        for (n, &t) in visit.iter().enumerate() {
            progress(&format!(
                "iteration {iteration}, subset {}/{}",
                n + 1,
                visit.len()
            ));
            let part = parts[t].clone();
            if part.is_empty() {
                continue;
            }
            let forward = proj.forward_part(&rsp, part.clone())?;
            let mut residual = vec![0.0f64; part.len()];
            for (i, r) in residual.iter_mut().enumerate() {
                let k = part.start + i;
                if valid[k] && lengths[k] > 0.0 {
                    // Both the projection and the length carry uni: the
                    // ratio is in RSP.
                    let d = s.uni * f64::from(wepl[k]) - forward[i];
                    chi2 += (d / s.uni) * (d / s.uni);
                    *r = d / lengths[k];
                }
            }
            let update = proj.backward_part(Some(&residual), part)?;
            let w = &weights[t];
            for ((r, u), w) in rsp.iter_mut().zip(&update).zip(w) {
                if *w > 0.0 {
                    *r = (*r + s.relaxation * u / f64::from(*w)).max(floor);
                }
            }
        }
        let (data_change, tv_change) = s.after.apply(&mut rsp, &before, &crossed, v_count);
        summary.stats.push(Stats {
            iteration,
            sigma_p: (chi2 / p_count as f64).sqrt(),
            data_change,
            tv_change,
            tv: s.after.per_voxel(&rsp, v_count),
        });
        volume(iteration, &rsp)?;
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::solver::tests::Matrix;

    #[test]
    fn successive_subsets_are_far_apart_in_angle() {
        assert_eq!(order(1), vec![0]);
        let o = order(12);
        assert_eq!(o[..4], [0, 6, 3, 9]);
        let mut sorted = o.clone();
        sorted.sort();
        assert_eq!(sorted, (0..12).collect::<Vec<_>>());
    }

    fn settings(iterations: usize, tv_steps: usize) -> Settings {
        Settings {
            iterations,
            uni: 0.5,
            relaxation: 1.0,
            after: tv::Superiorization {
                non_negative: true,
                steps: tv_steps,
                weight: 0.2,
                dims: [2, 1, 2],
                inside: vec![true; 4],
                threads: 2,
            },
        }
    }

    /// The rows, columns and diagonals of a 2 x 2 square, and one more.
    fn chords() -> Vec<Vec<f64>> {
        vec![
            vec![1.0, 1.0, 0.0, 0.0],
            vec![0.0, 0.0, 1.0, 1.0],
            vec![1.0, 0.0, 1.0, 0.0],
            vec![0.0, 1.0, 0.0, 1.0],
            vec![1.414, 0.0, 0.0, 1.414],
            vec![0.0, 1.414, 1.414, 0.0],
            vec![1.0, 0.5, 0.0, 0.0],
        ]
    }

    #[test]
    fn a_consistent_problem_converges_to_its_solution() {
        let truth = [1.0, 1.3, 0.2, 1.0];
        let chords = chords();
        let wepl: Vec<f32> = chords
            .iter()
            .map(|r| r.iter().zip(&truth).map(|(c, t)| c * t).sum::<f64>() as f32)
            .collect();
        let mut m = Matrix { chords, uni: 0.5 };
        let mut seen = Vec::new();
        let mut last = Vec::new();
        let summary = run(
            &mut m,
            &wepl,
            &[0..2, 2..4, 4..7],
            &settings(200, 0),
            &mut |it, rsp| {
                seen.push(it);
                last = rsp.to_vec();
                Ok(())
            },
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(seen, (1..=200).collect::<Vec<_>>());
        for (r, t) in last.iter().zip(&truth) {
            assert!((r - t).abs() < 1e-3, "{last:?}");
        }
        let first = summary.stats[0].sigma_p;
        let end = summary.stats.last().unwrap().sigma_p;
        assert!(end < 1e-3 * first, "{first} -> {end}");
        assert_eq!((summary.tracks, summary.voxels), (7, 4));
    }

    #[test]
    fn no_voxel_goes_below_zero() {
        // Measurements that a negative voxel would fit best.
        let chords = chords();
        let truth = [1.0, -0.5, 0.8, 1.2];
        let wepl: Vec<f32> = chords
            .iter()
            .map(|r| r.iter().zip(&truth).map(|(c, t)| c * t).sum::<f64>() as f32)
            .collect();
        let mut m = Matrix { chords, uni: 0.5 };
        let mut low = f64::INFINITY;
        run(
            &mut m,
            &wepl,
            std::slice::from_ref(&(0..7)),
            &settings(20, 5),
            &mut |_, rsp| {
                low = rsp.iter().fold(low, |m, v| m.min(*v));
                Ok(())
            },
            &mut |_| {},
        )
        .unwrap();
        assert!(low >= 0.0, "{low}");
    }
}
