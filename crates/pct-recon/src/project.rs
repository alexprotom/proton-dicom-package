//! Forward and back projection along the tracks of a block: what
//! `GetVoxels.C` hands to `DV_Sequence.C` and `DV_Optimize.C` for every
//! track, on the processors ([`Cpu`]) or on the graphics card
//! (`crate::gpu::Gpu`).
//!
//! Neither keeps the voxels of the tracks: hundreds of millions of tracks
//! of a few hundred voxels each would not fit into memory. Every projection
//! walks the tracks through the grid again (`Read_MLP_steps.C` with its
//! option 2 does the same).
//!
//! A back projection adds up contributions of many tracks in the same
//! voxel, in whatever order threads finish. In floating point the last bits
//! of the sum would depend on that order; here every contribution is
//! rounded to a fixed point number first (a 64-bit integer of a power-of-two
//! scale, [`fixed_scale`]), and integers add up to the same sum in any
//! order. So the volume does not depend on the number of threads, nor on
//! the GPU's scheduling, to the last bit.

use crate::grid::Grid;
use crate::tracks::Tracks;
use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Tracks a job walks.
const JOB: usize = 1 << 13;
/// Most memory the per-thread sums of a back projection may take, bytes.
const SUM_MEMORY: usize = 4 << 30;

/// The projections the solvers need, whatever computes them.
///
/// A projection runs over a part of the tracks, a range of their numbers:
/// the whole block for the DV sequence, one subset of it at a time for
/// OS-SART ([`crate::sart`]). The values of a part are those of its tracks,
/// in order, the first one at index 0.
pub trait Projector {
    /// What computes them, for the report.
    fn describe(&self) -> String;
    /// The number of tracks.
    fn len(&self) -> usize;
    /// Walk every track once: the number of solved voxels of each, 0 for
    /// a track without any (or one that leaves the grid at the top or the
    /// bottom). The other projections leave those tracks out.
    fn counts(&mut self) -> Result<Vec<u32>, String>;
    /// `uni * sum(chord * field[voxel])` along every track of `part`; 0
    /// for a track without voxels.
    fn forward_part(&mut self, field: &[f64], part: Range<usize>) -> Result<Vec<f64>, String>;
    /// For every voxel, the sum over the tracks of `part` through it of
    /// `uni * w * chord * values[track]`, `w = 1 - j / n` with
    /// `weight_along_track` (j-th of n voxels), else 1. `None`: values of 1
    /// - the weights of the voxels.
    fn backward_part(
        &mut self,
        values: Option<&[f64]>,
        part: Range<usize>,
    ) -> Result<Vec<f64>, String>;

    /// [`Projector::forward_part`] over all tracks.
    fn forward(&mut self, field: &[f64]) -> Result<Vec<f64>, String> {
        let n = self.len();
        self.forward_part(field, 0..n)
    }

    /// [`Projector::backward_part`] over all tracks.
    fn backward(&mut self, values: Option<&[f64]>) -> Result<Vec<f64>, String> {
        let n = self.len();
        self.backward_part(values, 0..n)
    }
}

/// The constants of a projection.
#[derive(Debug, Clone, Copy)]
pub struct Weighting {
    /// `1 / (voxel size x voxels along x)`, the macro's `uni`.
    pub uni: f64,
    pub along_track: bool,
}

/// The fixed-point scale of a back projection: the largest power of two
/// with which no voxel's sum can leave 62 bits. A voxel gets at most
/// `uni * longest chord * |value|` from a track, so all tracks together
/// give it at most `uni * longest chord * sum |values|`.
pub fn fixed_scale(uni: f64, pixel: f64, sum_abs: f64) -> f64 {
    let bound = uni * 3f64.sqrt() * pixel * sum_abs;
    if !(bound.is_finite() && bound > 0.0) {
        return 1.0;
    }
    let exp = (2f64.powi(62) / bound).log2().floor().clamp(-60.0, 60.0);
    2f64.powi(exp as i32)
}

/// The weight of the `j`-th of the `n` voxels of a track.
pub fn along_track(j: u32, n: u32) -> f64 {
    1.0 - f64::from(j) / f64::from(n)
}

/// The projections on the processors.
pub struct Cpu<'a> {
    grid: &'a Grid,
    tracks: &'a Tracks,
    w: Weighting,
    threads: usize,
    counts: Vec<u32>,
}

impl<'a> Cpu<'a> {
    pub fn new(grid: &'a Grid, tracks: &'a Tracks, w: Weighting, threads: usize) -> Cpu<'a> {
        Cpu {
            grid,
            tracks,
            w,
            threads,
            counts: Vec::new(),
        }
    }

    /// Run `work(track, points)` for the tracks of `part` on all threads:
    /// one value per track, in order.
    fn per_track<T: Copy + Default + Send>(
        &self,
        part: Range<usize>,
        work: impl Fn(usize, &mut Vec<[f32; 3]>) -> T + Sync,
    ) -> Vec<T> {
        let n = part.len();
        let parts =
            rds_pct_core::parallel::run(n.div_ceil(JOB), self.threads, Vec::new, |points, job| {
                let range = part.start + job * JOB..part.start + ((job + 1) * JOB).min(n);
                Ok::<_, std::convert::Infallible>(
                    range.map(|k| work(k, points)).collect::<Vec<T>>(),
                )
            })
            .unwrap_or_else(|never| match never {});
        parts.concat()
    }
}

impl Projector for Cpu<'_> {
    fn describe(&self) -> String {
        format!("CPU, {} threads", self.threads)
    }

    fn len(&self) -> usize {
        self.tracks.len()
    }

    fn counts(&mut self) -> Result<Vec<u32>, String> {
        let (grid, tracks) = (self.grid, self.tracks);
        self.counts = self.per_track(0..tracks.len(), |k, points| {
            tracks.points_of(k, points);
            grid.walk(points, |_, _| {}).unwrap_or(0)
        });
        Ok(self.counts.clone())
    }

    fn forward_part(&mut self, field: &[f64], part: Range<usize>) -> Result<Vec<f64>, String> {
        let (grid, tracks, counts, uni) = (self.grid, self.tracks, &self.counts, self.w.uni);
        Ok(self.per_track(part, |k, points| {
            if counts[k] == 0 {
                return 0.0;
            }
            tracks.points_of(k, points);
            let mut sum = 0.0f64;
            // A walk that was whole when it was counted is whole again.
            let _ = grid.walk(points, |v, chord| {
                sum += f64::from(chord) * field[v as usize]
            });
            uni * sum
        }))
    }

    fn backward_part(
        &mut self,
        values: Option<&[f64]>,
        part: Range<usize>,
    ) -> Result<Vec<f64>, String> {
        let (grid, tracks, counts, w) = (self.grid, self.tracks, &self.counts, self.w);
        let first = part.start;
        let n = part.len();
        let voxels = grid.voxels();
        let sum_abs: f64 = match values {
            Some(v) => (0..n)
                .filter(|k| counts[first + *k] > 0)
                .map(|k| v[k].abs())
                .sum(),
            None => (0..n).filter(|k| counts[first + *k] > 0).count() as f64,
        };
        let scale = fixed_scale(w.uni, f64::from(grid.pixel), sum_abs);
        // One sum per thread, added up at the end: integers, so in any order.
        let threads = self
            .threads
            .min((SUM_MEMORY / (8 * voxels)).max(1))
            .clamp(1, n.div_ceil(JOB).max(1));
        let next = AtomicUsize::new(0);
        let worker = || {
            let mut sum = vec![0i64; voxels];
            let mut points = Vec::new();
            loop {
                let job = next.fetch_add(1, Ordering::Relaxed);
                if job * JOB >= n {
                    break;
                }
                for i in job * JOB..((job + 1) * JOB).min(n) {
                    let k = first + i;
                    let nv = counts[k];
                    if nv == 0 {
                        continue;
                    }
                    let value = values.map_or(1.0, |v| v[i]);
                    tracks.points_of(k, &mut points);
                    let mut j = 0u32;
                    let _ = grid.walk(&points, |v, chord| {
                        let jw = if w.along_track {
                            along_track(j, nv)
                        } else {
                            1.0
                        };
                        let c = w.uni * jw * f64::from(chord) * value;
                        sum[v as usize] = sum[v as usize].wrapping_add((c * scale).round() as i64);
                        j += 1;
                    });
                }
            }
            sum
        };
        let sums: Vec<Vec<i64>> = if threads == 1 {
            vec![worker()]
        } else {
            std::thread::scope(|scope| {
                let handles: Vec<_> = (0..threads).map(|_| scope.spawn(worker)).collect();
                handles
                    .into_iter()
                    .map(|h| h.join().unwrap_or_else(|p| std::panic::resume_unwind(p)))
                    .collect()
            })
        };
        let mut total = vec![0i64; voxels];
        for s in &sums {
            for (t, v) in total.iter_mut().zip(s) {
                *t = t.wrapping_add(*v);
            }
        }
        Ok(total.into_iter().map(|t| t as f64 / scale).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, Region};

    /// A grid of 8 x 3 x 8 voxels of 1 cm and some slanted tracks through it.
    fn setup() -> (Grid, Tracks) {
        let mut cfg = Config::default_config();
        cfg.reconstruction.voxels = [8, 3, 8];
        cfg.reconstruction.voxel_size_cm = 1.0;
        cfg.reconstruction.region = Region::All;
        let grid = Grid::new(&cfg);
        let mut tracks = Tracks::default();
        tracks.start.push(0);
        let mut state = 7u64;
        let mut next = || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((state >> 33) as f64) / (1u64 << 31) as f64
        };
        for _ in 0..3000 {
            let a = [next() * 7.0 - 3.5, next() * 2.0 - 1.0, -4.1];
            let b = [next() * 7.0 - 3.5, next() * 2.0 - 1.0, 4.1];
            for p in [a, b] {
                tracks
                    .points
                    .push(p.map(|v| (v / crate::tracks::UNIT_CM).round() as i16));
            }
            tracks.start.push(tracks.points.len() as u32);
            tracks.wepl.push((5.0 + next()) as f32);
        }
        (grid, tracks)
    }

    #[test]
    fn the_back_projection_does_not_depend_on_the_number_of_threads() {
        let (grid, tracks) = setup();
        let w = Weighting {
            uni: 1.0 / 8.0,
            along_track: true,
        };
        let values: Vec<f64> = (0..tracks.len()).map(|k| (k as f64 * 0.37).sin()).collect();
        let mut results = Vec::new();
        for threads in [1, 3, 8] {
            let mut cpu = Cpu::new(&grid, &tracks, w, threads);
            cpu.counts().unwrap();
            results.push(cpu.backward(Some(&values)).unwrap());
        }
        assert!(results.iter().all(|r| r == &results[0]));
        assert!(results[0].iter().any(|v| *v != 0.0));
    }

    #[test]
    fn back_projection_is_the_transpose_of_forward_projection() {
        // <B p, f> = <p, F f> for any p and f: the two walk the same voxels
        // with the same chords.
        let (grid, tracks) = setup();
        let w = Weighting {
            uni: 1.0 / 8.0,
            along_track: false,
        };
        let mut cpu = Cpu::new(&grid, &tracks, w, 4);
        let counts = cpu.counts().unwrap();
        assert!(counts.iter().filter(|c| **c > 0).count() > 2500);
        let p: Vec<f64> = (0..tracks.len()).map(|k| (k as f64).cos()).collect();
        let f: Vec<f64> = (0..grid.voxels()).map(|v| 1.0 + (v % 7) as f64).collect();
        let bp = cpu.backward(Some(&p)).unwrap();
        let ff = cpu.forward(&f).unwrap();
        let left: f64 = bp.iter().zip(&f).map(|(a, b)| a * b).sum();
        let right: f64 = p.iter().zip(&ff).map(|(a, b)| a * b).sum();
        assert!(
            (left - right).abs() < 1e-9 * right.abs().max(1.0),
            "{left} {right}"
        );
    }

    #[test]
    fn the_weights_are_the_back_projection_of_ones() {
        let (grid, tracks) = setup();
        let w = Weighting {
            uni: 0.125,
            along_track: false,
        };
        let mut cpu = Cpu::new(&grid, &tracks, w, 2);
        cpu.counts().unwrap();
        let ones = vec![1.0; tracks.len()];
        assert_eq!(
            cpu.backward(None).unwrap(),
            cpu.backward(Some(&ones)).unwrap()
        );
    }

    #[test]
    fn the_scale_leaves_room_for_every_sum() {
        let s = fixed_scale(1.0 / 30.0, 0.2, 2.0e7);
        let bound = (1.0 / 30.0) * 3f64.sqrt() * 0.2 * 2.0e7;
        assert!(s * bound <= 2f64.powi(62) && 2.0 * s * bound > 2f64.powi(62));
        assert_eq!(s.log2().fract(), 0.0);
        assert_eq!(fixed_scale(0.1, 0.2, 0.0), 1.0);
    }
}
