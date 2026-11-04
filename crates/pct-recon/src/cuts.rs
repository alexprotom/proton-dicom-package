//! Event selection on a pixel grid: `Statistical_Cuts` (iterative ±n sigma
//! windows on the track displacement and the WEPL per pixel) and
//! `EnergyLayers` (for multi-energy scans: per pixel, keep the energies whose
//! residual range lies in a window above the object's WEPL).
//!
//! The original computed means and RMS with ROOT `TH1D` histograms (800 bins
//! over ±40 cm for displacements, 1200 bins over ±60 cm for WEPL), i.e. from
//! bin centres and without under/overflow; [`binned_stats`] does the same.

use crate::range::RangeTable;
use rayon::prelude::*;

/// Mean and RMS of the bin centres of a histogram filled with `values`
/// (entries outside `[lo, hi)` are ignored, as ROOT's under/overflow).
pub fn binned_stats(
    values: impl Iterator<Item = f64>,
    nbins: usize,
    lo: f64,
    hi: f64,
) -> (f64, f64) {
    let w = (hi - lo) / nbins as f64;
    let (mut n, mut s, mut s2) = (0usize, 0.0f64, 0.0f64);
    for v in values {
        let b = ((v - lo) / w).floor();
        if !(b >= 0.0 && b < nbins as f64) {
            continue;
        }
        let c = lo + (b + 0.5) * w;
        n += 1;
        s += c;
        s2 += c * c;
    }
    if n == 0 {
        return (0.0, 0.0);
    }
    let mean = s / n as f64;
    (mean, (s2 / n as f64 - mean * mean).max(0.0).sqrt())
}

/// Grid cell of a coordinate, or None outside `[0, n)` (also for NaN).
#[inline]
pub fn cell(v: f64, low: f64, size: f64, n: usize) -> Option<usize> {
    let b = ((v - low) / size).floor();
    if b >= 0.0 && b < n as f64 {
        Some(b as usize)
    } else {
        None
    }
}

/// Per-event track data used by the cuts: displacement between the
/// trackers (xs, ys), position at the image plane (xi, yi) and WEPL.
pub struct TrackSample<'a> {
    pub xs: &'a [f32],
    pub ys: &'a [f32],
    pub xi: &'a [f32],
    pub yi: &'a [f32],
    pub wpl: &'a [f32],
}

impl TrackSample<'_> {
    pub fn len(&self) -> usize {
        self.xs.len()
    }
    pub fn is_empty(&self) -> bool {
        self.xs.is_empty()
    }
}

#[derive(Debug, Clone, Copy)]
struct PixelStats {
    mean_x: f64,
    mean_y: f64,
    mean_w: f64,
    rms_x: f64,
    rms_y: f64,
    rms_w: f64,
}

fn pixel_stats(s: &TrackSample, members: &[usize], sigma_cut: f64) -> PixelStats {
    let xs = |i: usize| s.xs[i] as f64;
    let ys = |i: usize| s.ys[i] as f64;
    let w = |i: usize| s.wpl[i] as f64;
    let (mut mean_x, mut rms_x) = binned_stats(members.iter().map(|&i| xs(i)), 800, -40.0, 40.0);
    let (mut mean_y, mut rms_y) = binned_stats(members.iter().map(|&i| ys(i)), 800, -40.0, 40.0);
    rms_x = rms_x.max(0.01);
    rms_y = rms_y.max(0.01);
    let in_xy = |i: usize, mx: f64, rx: f64, my: f64, ry: f64| {
        xs(i) >= mx - sigma_cut * rx
            && xs(i) <= mx + sigma_cut * rx
            && ys(i) >= my - sigma_cut * ry
            && ys(i) <= my + sigma_cut * ry
    };
    for _ in 0..9 {
        let keep = |&&i: &&usize| in_xy(i, mean_x, rms_x, mean_y, rms_y);
        let (mx, rx) = binned_stats(
            members.iter().filter(keep).map(|&i| xs(i)),
            800,
            -40.0,
            40.0,
        );
        let (my, ry) = binned_stats(
            members.iter().filter(keep).map(|&i| ys(i)),
            800,
            -40.0,
            40.0,
        );
        mean_x = mx;
        mean_y = my;
        rms_x = rx.max(0.01);
        rms_y = ry.max(0.01);
    }
    let (mut mean_w, mut rms_w) = binned_stats(
        members
            .iter()
            .filter(|&&i| in_xy(i, mean_x, rms_x, mean_y, rms_y))
            .map(|&i| w(i)),
        1200,
        -60.0,
        60.0,
    );
    rms_w = rms_w.max(0.1);
    for _ in 0..9 {
        let (mw, rw) = binned_stats(
            members
                .iter()
                .filter(|&&i| {
                    in_xy(i, mean_x, rms_x, mean_y, rms_y)
                        && w(i) >= mean_w - sigma_cut * rms_w
                        && w(i) <= mean_w + sigma_cut * rms_w
                        && w(i) <= mean_w + 1.5
                })
                .map(|&i| w(i)),
            1200,
            -60.0,
            60.0,
        );
        mean_w = mw;
        rms_w = rw.max(0.1);
    }
    PixelStats {
        mean_x,
        mean_y,
        mean_w,
        rms_x,
        rms_y,
        rms_w,
    }
}

/// `Statistical_Cuts`: indices of the events kept. The image plane is
/// divided into `n_bins_x` x `n_bins_y` cells of `cut_pixel_size` centred on
/// the origin; per cell the displacement and WEPL distributions are trimmed
/// iteratively to ±`sigma_cut` RMS, and events outside the final windows (or
/// outside the grid) are dropped.
pub fn statistical_cuts(
    s: &TrackSample,
    n_bins_x: usize,
    n_bins_y: usize,
    cut_pixel_size: f64,
    sigma_cut: f64,
) -> Vec<usize> {
    let n = s.len();
    let n_bins = n_bins_x * n_bins_y;
    let xlow = -0.5 * cut_pixel_size * n_bins_x as f64;
    let ylow = -0.5 * cut_pixel_size * n_bins_y as f64;
    let bin: Vec<Option<usize>> = (0..n)
        .map(|i| {
            let bx = cell(s.xi[i] as f64, xlow, cut_pixel_size, n_bins_x)?;
            let by = cell(s.yi[i] as f64, ylow, cut_pixel_size, n_bins_y)?;
            Some(bx * n_bins_y + by)
        })
        .collect();
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); n_bins];
    for (i, b) in bin.iter().enumerate() {
        if let Some(b) = b {
            members[*b].push(i);
        }
    }
    let stats: Vec<PixelStats> = members
        .par_iter()
        .map(|m| pixel_stats(s, m, sigma_cut))
        .collect();

    (0..n)
        .filter(|&i| {
            let Some(b) = bin[i] else { return false };
            let p = &stats[b];
            let (xs, ys, w) = (s.xs[i] as f64, s.ys[i] as f64, s.wpl[i] as f64);
            xs > p.mean_x - sigma_cut * p.rms_x
                && xs < p.mean_x + sigma_cut * p.rms_x
                && ys > p.mean_y - sigma_cut * p.rms_y
                && ys < p.mean_y + sigma_cut * p.rms_y
                && w > p.mean_w - sigma_cut * p.rms_w
                && w < p.mean_w + sigma_cut * p.rms_w
        })
        .collect()
}

/// `EnergyLayers`: event selection for scans with several beam energies.
///
/// Events are grouped by energy (`en`). Per group the statistical cuts are
/// applied (when `sigma_cut > 0`) and a mean WEPL per cell is formed. Per
/// cell the object WEPL is the mean of the lowest energy whose range exceeds
/// it by more than `min_rr` with at least `count_cut` events; a group is then
/// kept in that cell when its range lies between `wepl + min_rr` and
/// `wepl + max_rr`. The surviving events of all groups go through the
/// statistical cuts once more. Returns indices into the input.
#[allow(clippy::too_many_arguments)]
pub fn energy_layers(
    rt: &RangeTable,
    en: &[f32],
    s: &TrackSample,
    n_bins_x: usize,
    n_bins_y: usize,
    cut_pixel_size: f64,
    sigma_cut: f64,
    min_rr: f64,
    max_rr: f64,
    count_cut: usize,
) -> Vec<usize> {
    let n = s.len();
    if n == 0 {
        return Vec::new();
    }
    // groups by (integer) energy, in order of first appearance
    let mut energies: Vec<f32> = Vec::new();
    let mut group_of: Vec<usize> = Vec::with_capacity(n);
    for &e in en {
        let key = (e + 0.001).floor();
        let g = match energies.iter().position(|&x| (x + 0.001).floor() == key) {
            Some(g) => g,
            None => {
                energies.push(e);
                energies.len() - 1
            }
        };
        group_of.push(g);
    }
    let n_en = energies.len();
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); n_en];
    for (i, &g) in group_of.iter().enumerate() {
        members[g].push(i);
    }
    // groups sorted by energy
    let mut order: Vec<usize> = (0..n_en).collect();
    order.sort_by(|&a, &b| {
        energies[a]
            .partial_cmp(&energies[b])
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let xlow = -0.5 * n_bins_x as f64 * cut_pixel_size;
    let ylow = -0.5 * n_bins_y as f64 * cut_pixel_size;
    let cell_of = |i: usize| -> Option<usize> {
        let bx = cell(s.xi[i] as f64, xlow, cut_pixel_size, n_bins_x)?;
        let by = cell(s.yi[i] as f64, ylow, cut_pixel_size, n_bins_y)?;
        Some(bx * n_bins_y + by)
    };

    // per group: selected events (global indices) and mean WEPL per cell
    let n_cells = n_bins_x * n_bins_y;
    let mut selected: Vec<Vec<usize>> = Vec::with_capacity(n_en);
    let mut mean_w: Vec<Vec<f64>> = vec![vec![0.0; n_cells]; n_en];
    let mut count: Vec<Vec<usize>> = vec![vec![0; n_cells]; n_en];
    for (h, m) in members.iter().enumerate() {
        let sub = subsample(s, m);
        let kept: Vec<usize> = if sigma_cut > 0.0 {
            statistical_cuts(
                &sub.as_sample(),
                n_bins_x,
                n_bins_y,
                cut_pixel_size,
                sigma_cut,
            )
            .into_iter()
            .map(|k| m[k])
            .collect()
        } else {
            m.clone()
        };
        for &i in &kept {
            if let Some(c) = cell_of(i) {
                mean_w[h][c] += s.wpl[i] as f64;
                count[h][c] += 1;
            }
        }
        for c in 0..n_cells {
            if count[h][c] > 0 {
                mean_w[h][c] /= count[h][c] as f64;
            }
        }
        selected.push(kept);
    }

    let mut good: Vec<Vec<bool>> = vec![vec![false; n_cells]; n_en];
    for c in 0..n_cells {
        let mut wepl = 100.0;
        for &k in &order {
            if mean_w[k][c] < rt.k_to_r(energies[k] as f64) - min_rr && count[k][c] >= count_cut {
                wepl = mean_w[k][c];
                break;
            }
        }
        for h in 0..n_en {
            let range = rt.k_to_r(energies[h] as f64);
            // `order[h] == 0`: as in the original, the first energy of the
            // data is exempt from the upper range limit
            if range > wepl + min_rr && (range < wepl + max_rr || order[h] == 0) {
                good[h][c] = true;
            }
        }
    }

    let mut survivors: Vec<usize> = Vec::new();
    for (h, sel) in selected.iter().enumerate() {
        survivors.extend(
            sel.iter()
                .copied()
                .filter(|&i| cell_of(i).is_some_and(|c| good[h][c])),
        );
    }
    if sigma_cut > 0.0 {
        let sub = subsample(s, &survivors);
        statistical_cuts(
            &sub.as_sample(),
            n_bins_x,
            n_bins_y,
            cut_pixel_size,
            sigma_cut,
        )
        .into_iter()
        .map(|k| survivors[k])
        .collect()
    } else {
        survivors
    }
}

struct OwnedSample {
    xs: Vec<f32>,
    ys: Vec<f32>,
    xi: Vec<f32>,
    yi: Vec<f32>,
    wpl: Vec<f32>,
}

impl OwnedSample {
    fn as_sample(&self) -> TrackSample<'_> {
        TrackSample {
            xs: &self.xs,
            ys: &self.ys,
            xi: &self.xi,
            yi: &self.yi,
            wpl: &self.wpl,
        }
    }
}

fn subsample(s: &TrackSample, idx: &[usize]) -> OwnedSample {
    OwnedSample {
        xs: idx.iter().map(|&i| s.xs[i]).collect(),
        ys: idx.iter().map(|&i| s.ys[i]).collect(),
        xi: idx.iter().map(|&i| s.xi[i]).collect(),
        yi: idx.iter().map(|&i| s.yi[i]).collect(),
        wpl: idx.iter().map(|&i| s.wpl[i]).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rng::Rng;

    #[test]
    fn binned_stats_use_bin_centres_and_drop_overflow() {
        let (m, r) = binned_stats([0.0, 0.0, 1000.0].into_iter(), 800, -40.0, 40.0);
        assert!((m - 0.05).abs() < 1e-12); // the centre of the bin holding 0
        assert_eq!(r, 0.0);
        // -1 and 1 sit on bin edges: centres -0.95 and 1.05
        let (m, r) = binned_stats([-1.0, 1.0].into_iter(), 800, -40.0, 40.0);
        assert!((m - 0.05).abs() < 1e-9, "{m}");
        assert!((r - 1.0).abs() < 1e-9, "{r}");
        assert_eq!(binned_stats(std::iter::empty(), 10, 0.0, 1.0), (0.0, 0.0));
    }

    /// Gaussian noise around a smooth WEPL map plus a few gross outliers:
    /// the cuts drop the outliers and keep almost all of the rest.
    #[test]
    fn statistical_cuts_remove_outliers() {
        let mut rng = Rng::new(7);
        let n = 20000;
        let (mut xs, mut ys, mut xi, mut yi, mut wpl) = (vec![], vec![], vec![], vec![], vec![]);
        let gauss = |rng: &mut Rng| -> f64 {
            // Box–Muller
            let u1 = rng.next_f64().max(1e-12);
            let u2 = rng.next_f64();
            (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
        };
        for i in 0..n {
            let x = rng.uniform(-1.5, 1.5);
            let y = rng.uniform(-1.5, 1.5);
            xi.push(x as f32);
            yi.push(y as f32);
            xs.push((0.1 * gauss(&mut rng)) as f32);
            ys.push((0.1 * gauss(&mut rng)) as f32);
            let outlier = i % 100 == 0;
            let w = 5.0 + x + 0.3 * gauss(&mut rng) + if outlier { -4.0 } else { 0.0 };
            wpl.push(w as f32);
        }
        let s = TrackSample {
            xs: &xs,
            ys: &ys,
            xi: &xi,
            yi: &yi,
            wpl: &wpl,
        };
        let kept = statistical_cuts(&s, 20, 20, 0.15, 3.0);
        assert!(kept.len() > (n as f64 * 0.9) as usize, "{}", kept.len());
        assert!(kept.iter().all(|&i| i % 100 != 0), "an outlier survived");
        // without a grid cell no event survives
        let far: Vec<f32> = vec![10.0; n];
        let s2 = TrackSample {
            xs: &xs,
            ys: &ys,
            xi: &far,
            yi: &yi,
            wpl: &wpl,
        };
        assert!(statistical_cuts(&s2, 20, 20, 0.15, 3.0).is_empty());
    }

    #[test]
    fn energy_layers_pick_the_energy_matching_the_object() {
        let rt = RangeTable::water();
        // two energies; the object is 5 cm thick on the left (x < 0) and
        // 20 cm thick on the right. 100 MeV (range 7.7 cm) can only measure
        // the left side, 200 MeV (26 cm) both, but is only wanted where the
        // residual range stays below max_rr = 10.5 cm.
        let mut en = vec![];
        let (mut xs, mut ys, mut xi, mut yi, mut wpl) = (vec![], vec![], vec![], vec![], vec![]);
        let mut rng = Rng::new(3);
        for i in 0..4000 {
            let e = if i % 2 == 0 { 100.0 } else { 200.0 };
            let x = rng.uniform(-1.5, 1.5);
            let thick = if x < 0.0 { 5.0 } else { 20.0 };
            let r = rt.k_to_r(e);
            let w = if thick < r - 0.5 {
                thick + rng.uniform(-0.05, 0.05)
            } else {
                r - 0.5 + rng.uniform(-0.5, 0.0)
            };
            en.push(e as f32);
            xi.push(x as f32);
            yi.push(rng.uniform(-1.5, 1.5) as f32);
            xs.push(rng.uniform(-0.01, 0.01) as f32);
            ys.push(rng.uniform(-0.01, 0.01) as f32);
            wpl.push(w as f32);
        }
        let s = TrackSample {
            xs: &xs,
            ys: &ys,
            xi: &xi,
            yi: &yi,
            wpl: &wpl,
        };
        let kept = energy_layers(&rt, &en, &s, 20, 20, 0.15, 0.0, 2.0, 10.5, 1);
        assert!(!kept.is_empty());
        for &i in &kept {
            if xi[i] < 0.0 {
                assert_eq!(en[i], 100.0, "left side should be measured with 100 MeV");
            } else {
                assert_eq!(en[i], 200.0, "right side needs 200 MeV");
            }
        }
        // about 1000 events of 100 MeV on the left
        let left_kept = kept.iter().filter(|&&i| xi[i] < 0.0).count();
        assert!(left_kept > 800, "{left_kept}");
    }
}
