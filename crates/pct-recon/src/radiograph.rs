//! WEPL radiographs per projection angle (`Radiograph_MLP.C`,
//! `RotatingMovie.C`): the selected tracks of an angle bin are binned on the
//! image plane by their MLP position and the WEPL is averaged per pixel.
//! The sum of all radiographs gives, row by row, the median x position from
//! which the rotation axis offset can be judged.

use crate::config::Context;
use crate::image::Map2;
use crate::trace::{Track, by_bin, select};
use rayon::prelude::*;

pub struct Radiographs {
    /// One map per angle bin, None where the bin has no events.
    pub maps: Vec<Option<Map2>>,
    /// Number of selected tracks per bin.
    pub counts: Vec<usize>,
    /// Sum of all maps.
    pub total: Map2,
}

/// Radiographs of all angle bins from the traced tracks.
pub fn radiographs(ctx: &Context, tracks: &[Track]) -> Radiographs {
    let r = &ctx.cfg.radiograph;
    let (nx, ny, ps) = (r.pixels_x, r.pixels_y, r.pixel_size_cm);
    let xlow = -0.5 * ps * nx as f64;
    let ylow = -0.5 * ps * ny as f64;
    let cut_bins_x = (nx as f64 * ps / ctx.cfg.selection.cut_pixel_size_cm) as usize;
    let cut_bins_y = (ny as f64 * ps / ctx.cfg.selection.cut_pixel_size_cm) as usize;
    let bins = by_bin(tracks, ctx.cfg.angles.n_bins());

    let per_bin: Vec<(Option<Map2>, usize)> = bins
        .par_iter()
        .map(|members| {
            if members.is_empty() {
                return (None, 0);
            }
            let kept = select(ctx, tracks, members, cut_bins_x, cut_bins_y);
            let mut sum = Map2::zeros(nx, ny);
            let mut count = vec![0u32; nx * ny];
            let mut used = 0;
            for &i in &kept {
                let t = &tracks[i];
                let (Some(ix), Some(iy)) = (
                    crate::cuts::cell(t.xi as f64, xlow, ps, nx),
                    crate::cuts::cell(t.yi as f64, ylow, ps, ny),
                ) else {
                    continue;
                };
                sum.add(ix, iy, t.wepl as f64);
                count[ix * ny + iy] += 1;
                used += 1;
            }
            for (v, &c) in sum.data.iter_mut().zip(&count) {
                if c > 0 {
                    *v /= c as f64;
                }
            }
            (Some(sum), used)
        })
        .collect();

    let mut total = Map2::zeros(nx, ny);
    for (m, _) in &per_bin {
        if let Some(m) = m {
            for (t, v) in total.data.iter_mut().zip(&m.data) {
                *t += v;
            }
        }
    }
    let counts = per_bin.iter().map(|(_, c)| *c).collect();
    Radiographs {
        maps: per_bin.into_iter().map(|(m, _)| m).collect(),
        counts,
        total,
    }
}

/// Per row of the summed radiograph, the x (cm) at which half of the row's
/// WEPL is reached (the "median" of `RotatingMovie`), interpolated within
/// the pixel; `xlow` for empty rows.
pub fn row_medians(total: &Map2, pixel_size: f64) -> Vec<f64> {
    let xlow = -0.5 * pixel_size * total.nx as f64;
    (0..total.ny)
        .map(|j| {
            let tot: f64 = (0..total.nx).map(|i| total.get(i, j)).sum();
            let mut tot2 = 0.0;
            let mut median = xlow;
            for i in 0..total.nx {
                let w = total.get(i, j);
                tot2 += w;
                if tot > 0.0 && tot2 >= 0.5 * tot {
                    median = if w != 0.0 {
                        xlow + pixel_size * (i as f64 + (w - (tot2 - 0.5 * tot)) / w)
                    } else {
                        xlow + pixel_size * i as f64
                    };
                    break;
                }
            }
            median
        })
        .collect()
}

/// Mean of the row medians over rows `first ..= last` (clamped to the map).
pub fn axis_estimate(medians: &[f64], first: usize, last: usize) -> f64 {
    if medians.is_empty() {
        return 0.0;
    }
    let last = last.min(medians.len() - 1);
    let first = first.min(last);
    medians[first..=last].iter().sum::<f64>() / (last - first + 1) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn medians_find_the_centre_of_a_uniform_row() {
        // 10 pixels of 0.1 cm: a uniform row is centred on 0
        let mut m = Map2::zeros(10, 2);
        for i in 0..10 {
            m.set(i, 0, 1.0);
        }
        for i in 2..6 {
            m.set(i, 1, 2.0); // pixels 2..5 -> centre at x = -0.5 + 0.4 = -0.1
        }
        let med = row_medians(&m, 0.1);
        assert!((med[0] - 0.0).abs() < 1e-12, "{}", med[0]);
        assert!((med[1] + 0.1).abs() < 1e-12, "{}", med[1]);
        assert!((axis_estimate(&med, 0, 1) + 0.05).abs() < 1e-12);
        assert_eq!(row_medians(&Map2::zeros(10, 1), 0.1)[0], -0.5);
    }
}
