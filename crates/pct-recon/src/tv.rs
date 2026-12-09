//! The total variation (TV) of a volume and its gradient, for the
//! superiorization steps of OS-SART ([`crate::sart`]).
//!
//! TV is the sum over the voxels of the length of the difference vector to
//! the three lower neighbours, `sqrt(eps^2 + dx^2 + dy^2 + dz^2)`. Its
//! gradient points where small, unstructured differences - noise, and the
//! streaks of a few projection angles - grow; a step against it smooths
//! them while it keeps edges (a step is spread along the outline of an
//! edge, not across it). Only differences between two solved voxels count:
//! the edge of the solved region is no edge of the object.
//!
//! The work is split by planes of constant x; every voxel's value depends
//! only on its neighbours, and the sums are added plane by plane in order,
//! so the result does not depend on the number of threads.

/// Differences below this (RSP) are not told apart from 0: it keeps the
/// length, and so the gradient, finite in flat regions.
const EPSILON: f64 = 1e-4;

/// The grid the volume lives on, and which voxels are solved.
pub struct Shape<'a> {
    pub nx: usize,
    pub ny: usize,
    pub nz: usize,
    /// Per column (x, z), index `x * nz + z`: whether its voxels are solved.
    pub inside: &'a [bool],
}

impl Shape<'_> {
    fn plane(&self) -> usize {
        self.ny * self.nz
    }

    fn solved(&self, x: usize, z: usize) -> bool {
        self.inside[x * self.nz + z]
    }
}

/// Run `f(x, plane)` for every plane of constant x of `out`, on up to
/// `threads` threads.
fn by_planes(out: &mut [f64], plane: usize, threads: usize, f: impl Fn(usize, &mut [f64]) + Sync) {
    let planes = out.len() / plane;
    let per = planes.div_ceil(threads.clamp(1, planes.max(1)));
    std::thread::scope(|scope| {
        for (i, group) in out.chunks_mut(per * plane).enumerate() {
            let f = &f;
            scope.spawn(move || {
                for (j, p) in group.chunks_mut(plane).enumerate() {
                    f(i * per + j, p);
                }
            });
        }
    });
}

/// The differences of voxel (x, y, z) to its lower neighbours, 0 where a
/// neighbour is missing or not solved.
fn differences(v: &[f64], s: &Shape, x: usize, y: usize, z: usize) -> [f64; 3] {
    let i = x * s.plane() + y * s.nz + z;
    let here = v[i];
    let dx = if x > 0 && s.solved(x - 1, z) {
        here - v[i - s.plane()]
    } else {
        0.0
    };
    let dy = if y > 0 { here - v[i - s.nz] } else { 0.0 };
    let dz = if z > 0 && s.solved(x, z - 1) {
        here - v[i - 1]
    } else {
        0.0
    };
    [dx, dy, dz]
}

fn length(d: [f64; 3]) -> f64 {
    (EPSILON * EPSILON + d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
}

/// The total variation of the solved voxels of `v`.
pub fn total(v: &[f64], s: &Shape, threads: usize) -> f64 {
    let mut per_plane = vec![0.0; s.nx];
    by_planes(&mut per_plane, 1, threads, |x, out| {
        let mut sum = 0.0;
        for z in 0..s.nz {
            if !s.solved(x, z) {
                continue;
            }
            for y in 0..s.ny {
                sum += length(differences(v, s, x, y, z)) - EPSILON;
            }
        }
        out[0] = sum;
    });
    per_plane.iter().sum()
}

/// The gradient of [`total`] with respect to every voxel (0 for the voxels
/// that are not solved), and its Euclidean norm.
pub fn gradient(v: &[f64], s: &Shape, threads: usize) -> (Vec<f64>, f64) {
    let n = v.len();
    let plane = s.plane();
    // First the unit difference vector of every voxel...
    let mut unit = [vec![0.0; n], vec![0.0; n], vec![0.0; n]];
    for (axis, out) in unit.iter_mut().enumerate() {
        by_planes(out, plane, threads, |x, p| {
            for z in 0..s.nz {
                if !s.solved(x, z) {
                    continue;
                }
                for y in 0..s.ny {
                    let d = differences(v, s, x, y, z);
                    p[y * s.nz + z] = d[axis] / length(d);
                }
            }
        });
    }
    // ... then the derivative: a voxel appears in its own length and in
    // those of its three upper neighbours.
    let mut grad = vec![0.0; n];
    by_planes(&mut grad, plane, threads, |x, p| {
        for z in 0..s.nz {
            if !s.solved(x, z) {
                continue;
            }
            for y in 0..s.ny {
                let i = x * plane + y * s.nz + z;
                let mut g = unit[0][i] + unit[1][i] + unit[2][i];
                if x + 1 < s.nx {
                    g -= unit[0][i + plane];
                }
                if y + 1 < s.ny {
                    g -= unit[1][i + s.nz];
                }
                if z + 1 < s.nz {
                    g -= unit[2][i + 1];
                }
                p[y * s.nz + z] = g;
            }
        }
    });
    let mut per_plane = vec![0.0; s.nx];
    by_planes(&mut per_plane, 1, threads, |x, out| {
        out[0] = grad[x * plane..(x + 1) * plane].iter().map(|g| g * g).sum();
    });
    let norm = per_plane.iter().sum::<f64>().sqrt();
    (grad, norm)
}

/// What is done to the volume after the measurements have moved it, in
/// both solvers: negative RSP set to 0, and steps against the gradient of
/// the total variation, each `weight` times as long as the move the
/// measurements made (as in ASD-POCS, Sidky and Pan 2008).
#[derive(Debug, Clone)]
pub struct Superiorization {
    pub non_negative: bool,
    pub steps: usize,
    pub weight: f64,
    pub dims: [usize; 3],
    /// Per column (x, z): whether its voxels are solved.
    pub inside: Vec<bool>,
    pub threads: usize,
}

impl Superiorization {
    /// Whether anything is done at all.
    pub fn active(&self) -> bool {
        self.non_negative || (self.steps > 0 && self.weight > 0.0)
    }

    fn shape(&self) -> Shape<'_> {
        Shape {
            nx: self.dims[0],
            ny: self.dims[1],
            nz: self.dims[2],
            inside: &self.inside,
        }
    }

    /// The total variation of `rsp` per voxel of `count`.
    pub fn per_voxel(&self, rsp: &[f64], count: u64) -> f64 {
        total(rsp, &self.shape(), self.threads) / count.max(1) as f64
    }

    /// Change `rsp`, which the measurements moved from `before`, in the
    /// voxels that are `crossed`. Returns the RMS change (over `count`
    /// voxels) the measurements made and the one made here.
    pub fn apply(
        &self,
        rsp: &mut [f64],
        before: &[f64],
        crossed: &[bool],
        count: u64,
    ) -> (f64, f64) {
        let rms = |a: &[f64], b: &[f64]| {
            (a.iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum::<f64>() / count.max(1) as f64)
                .sqrt()
        };
        let data = rms(rsp, before);
        if !self.active() {
            return (data, 0.0);
        }
        let floor = if self.non_negative {
            0.0
        } else {
            f64::NEG_INFINITY
        };
        for (r, c) in rsp.iter_mut().zip(crossed) {
            if *c {
                *r = r.max(floor);
            }
        }
        let start = rsp.to_vec();
        let step = self.weight * data * (count as f64).sqrt();
        if step > 0.0 {
            let shape = self.shape();
            for _ in 0..self.steps {
                let (g, norm) = gradient(rsp, &shape, self.threads);
                if norm.is_nan() || norm <= 0.0 {
                    break;
                }
                for ((r, g), c) in rsp.iter_mut().zip(&g).zip(crossed) {
                    if *c {
                        *r = (*r - step * g / norm).max(floor);
                    }
                }
            }
        }
        (data, rms(rsp, &start))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(inside: &[bool]) -> Shape<'_> {
        Shape {
            nx: 4,
            ny: 3,
            nz: 5,
            inside,
        }
    }

    #[test]
    fn the_gradient_is_the_derivative_of_the_total_variation() {
        let inside: Vec<bool> = (0..20).map(|c| c != 7).collect();
        let s = shape(&inside);
        let v: Vec<f64> = (0..60).map(|i| ((i * 37) % 11) as f64 * 0.1).collect();
        let (g, norm) = gradient(&v, &s, 3);
        let h = 1e-6;
        for i in 0..60 {
            let mut up = v.clone();
            up[i] += h;
            let mut down = v.clone();
            down[i] -= h;
            let numeric = (total(&up, &s, 2) - total(&down, &s, 2)) / (2.0 * h);
            assert!(
                (numeric - g[i]).abs() < 1e-5,
                "voxel {i}: {numeric} {}",
                g[i]
            );
        }
        let n2: f64 = g.iter().map(|x| x * x).sum();
        assert!((n2.sqrt() - norm).abs() < 1e-12);
        // A voxel that is not solved has no gradient.
        let column = 7;
        let (x, z) = (column / 5, column % 5);
        for y in 0..3 {
            assert_eq!(g[x * 15 + y * 5 + z], 0.0);
        }
    }

    #[test]
    fn a_flat_volume_has_no_variation_and_the_threads_do_not_matter() {
        let inside = vec![true; 20];
        let s = shape(&inside);
        let flat = vec![1.3; 60];
        assert!(total(&flat, &s, 4).abs() < 1e-12);
        let (_, norm) = gradient(&flat, &s, 4);
        assert_eq!(norm, 0.0);
        let v: Vec<f64> = (0..60).map(|i| (i as f64 * 0.7).sin()).collect();
        let one = gradient(&v, &s, 1);
        assert_eq!(one, gradient(&v, &s, 3));
        assert_eq!(one, gradient(&v, &s, 16));
    }
}
