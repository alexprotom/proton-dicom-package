//! The image: which pixel a position is in, the mean WEPL of the particles
//! of each pixel, and the image in the order DICOM and a ROOT scan want it.

use crate::config::Config;
use crate::events::Events;

/// The pixels of the image: `cols` x `rows` squares, centred on the beam
/// axis, x to the right and y up.
#[derive(Debug, Clone, Copy)]
pub struct Grid {
    pub cols: usize,
    pub rows: usize,
    pub pixel: f64,
    x_low: f64,
    y_low: f64,
}

impl Grid {
    pub fn new(cfg: &Config) -> Grid {
        let r = &cfg.reconstruction;
        let (half_x, half_y) = cfg.half_size();
        Grid {
            cols: r.columns as usize,
            rows: r.rows as usize,
            pixel: r.pixel_size_cm,
            x_low: -half_x,
            y_low: -half_y,
        }
    }

    /// Column (from the left) and row (from the bottom) of the pixel that
    /// holds the point, or `None` outside the image.
    ///
    /// `floor`, not a conversion to an integer: that rounds towards zero
    /// and would count the strip one pixel wide left of and below the image
    /// as its first column and row.
    pub fn pixel_of(&self, x: f32, y: f32) -> Option<(usize, usize)> {
        let ix = ((f64::from(x) - self.x_low) / self.pixel).floor();
        let iy = ((f64::from(y) - self.y_low) / self.pixel).floor();
        // NaN fails both comparisons.
        if ix >= 0.0 && ix < self.cols as f64 && iy >= 0.0 && iy < self.rows as f64 {
            Some((ix as usize, iy as usize))
        } else {
            None
        }
    }
}

/// The radiograph: mean WEPL (cm) and number of particles of each pixel,
/// at `[iy * cols + ix]` with `iy` counted from the bottom.
#[derive(Debug)]
pub struct Radiograph {
    pub cols: usize,
    pub rows: usize,
    pub pixel_cm: f64,
    pub mean: Vec<f64>,
    pub count: Vec<u32>,
}

impl Radiograph {
    /// Mean WEPL per pixel of the particles `selected`.
    pub fn from_events(ev: &Events, selected: &[u32], grid: &Grid) -> Radiograph {
        let n = grid.cols * grid.rows;
        let mut sum = vec![0.0f64; n];
        let mut count = vec![0u32; n];
        for &i in selected {
            let i = i as usize;
            // Every particle that was kept is inside the image.
            if let Some((ix, iy)) = grid.pixel_of(ev.x[i], ev.y[i]) {
                let k = iy * grid.cols + ix;
                sum[k] += f64::from(ev.wepl[i]);
                count[k] += 1;
            }
        }
        for (s, c) in sum.iter_mut().zip(&count) {
            if *c > 0 {
                *s /= f64::from(*c);
            }
        }
        Radiograph {
            cols: grid.cols,
            rows: grid.rows,
            pixel_cm: grid.pixel,
            mean: sum,
            count,
        }
    }

    /// Number of pixels that have particles.
    pub fn filled(&self) -> usize {
        self.count.iter().filter(|c| **c > 0).count()
    }

    /// Smallest and largest WEPL of the pixels that have particles.
    pub fn range(&self) -> Option<(f64, f64)> {
        let mut filled = self
            .mean
            .iter()
            .zip(&self.count)
            .filter(|(_, c)| **c > 0)
            .map(|(m, _)| *m);
        let first = filled.next()?;
        Some(filled.fold((first, first), |(lo, hi), m| (lo.min(m), hi.max(m))))
    }

    /// WEPL of the pixel in column `ix`, row `iy` from the bottom; `empty`
    /// where no particle is.
    fn value(&self, ix: usize, iy: usize, empty: f64) -> f64 {
        let k = iy * self.cols + ix;
        if self.count[k] > 0 {
            self.mean[k]
        } else {
            empty
        }
    }

    /// The image in DICOM pixel order - `[row * cols + col]`, row 0 at the
    /// top - with every value multiplied by `factor` (cm to the stored
    /// unit) and `empty_cm` in the pixels without particles.
    pub fn dicom_values(
        &self,
        empty_cm: f64,
        factor: f64,
        y_axis_up: bool,
        x_axis_right: bool,
    ) -> Vec<f64> {
        let mut out = Vec::with_capacity(self.cols * self.rows);
        for row in 0..self.rows {
            let iy = if y_axis_up { self.rows - 1 - row } else { row };
            for col in 0..self.cols {
                let ix = if x_axis_right {
                    col
                } else {
                    self.cols - 1 - col
                };
                out.push(self.value(ix, iy, empty_cm) * factor);
            }
        }
        out
    }

    /// The image as the text `Radiograph_MLP.C` wrote (`RG_Output.txt`): a
    /// ROOT `TTree::Scan` of an ntuple `x:y:WEPL`, x and y being the pixel
    /// indices and WEPL in cm. `prad-rti-gen` and the plotting scripts of
    /// the macros read it.
    pub fn scan_text(&self, empty_cm: f64) -> String {
        const RULE: &str = "************************************************\n";
        let mut s = String::with_capacity(49 * (self.cols * self.rows + 4));
        s.push_str(RULE);
        s.push_str("*    Row   *       x.x *       y.y * WEPL.WEPL *\n");
        s.push_str(RULE);
        let mut row = 0u64;
        for ix in 0..self.cols {
            for iy in 0..self.rows {
                let w = general(self.value(ix, iy, empty_cm));
                s.push_str(&format!("* {row:>8} * {ix:>9} * {iy:>9} * {w:>9} *\n"));
                row += 1;
            }
        }
        s.push_str(RULE);
        s
    }
}

/// Where the rotation axis of a turning object is in the image, from the
/// radiographs of its projections.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Axis {
    /// x of the axis, cm: the mean over the rows.
    pub x_cm: f64,
    /// Smallest and largest x of a single row.
    pub spread_cm: (f64, f64),
    /// Rows that went into it.
    pub rows: usize,
}

/// `RotatingMovie.C`'s estimate of the rotation axis: add the radiographs
/// of all projections; in each row, the x that halves the summed WET
/// (interpolated within the pixel) is where the axis is, since every part
/// of the object goes round it; the estimate is the mean over the rows
/// `rows` (from the bottom, inclusive; `None`: all).
///
/// Unlike the macro, a row without any WET is left out instead of counting
/// as the left edge of the image. `None` when no row has WET.
pub fn rotation_axis(projections: &[&Radiograph], rows: Option<(usize, usize)>) -> Option<Axis> {
    let first = projections.first()?;
    let (cols, n_rows) = (first.cols, first.rows);
    let mut sum = vec![0.0f64; cols * n_rows];
    for r in projections {
        assert_eq!((r.cols, r.rows), (cols, n_rows), "projections of one grid");
        for (s, (m, c)) in sum.iter_mut().zip(r.mean.iter().zip(&r.count)) {
            if *c > 0 {
                *s += m;
            }
        }
    }
    let x_low = -0.5 * cols as f64 * first.pixel_cm;
    let (from, to) = rows.unwrap_or((0, n_rows.saturating_sub(1)));
    let mut medians = Vec::new();
    for iy in from..=to.min(n_rows.saturating_sub(1)) {
        let row = &sum[iy * cols..(iy + 1) * cols];
        let total: f64 = row.iter().sum();
        if total <= 0.0 {
            continue;
        }
        let mut cumulative = 0.0;
        for (ix, w) in row.iter().enumerate() {
            cumulative += w;
            if cumulative >= 0.5 * total {
                let within = if *w != 0.0 {
                    (w - (cumulative - 0.5 * total)) / w
                } else {
                    0.0
                };
                medians.push(x_low + first.pixel_cm * (ix as f64 + within));
                break;
            }
        }
    }
    if medians.is_empty() {
        return None;
    }
    let mean = medians.iter().sum::<f64>() / medians.len() as f64;
    let spread = medians
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), m| {
            (lo.min(*m), hi.max(*m))
        });
    Some(Axis {
        x_cm: mean,
        spread_cm: spread,
        rows: medians.len(),
    })
}

/// A number as C's `%.8g` prints it, which is how ROOT scans a `Float_t`:
/// eight significant digits, no trailing zeros, an exponent only where the
/// plain form would be long.
fn general(v: f64) -> String {
    if v == 0.0 || !v.is_finite() {
        return if v == 0.0 { "0".into() } else { format!("{v}") };
    }
    let scientific = format!("{v:.7e}");
    let (mantissa, exponent) = scientific.split_once('e').expect("an exponent");
    let exponent: i32 = exponent.parse().expect("a number");
    let trim = |s: &str| {
        if s.contains('.') {
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            s.to_string()
        }
    };
    if (-4..8).contains(&exponent) {
        let decimals = (7 - exponent) as usize;
        trim(&format!("{v:.decimals$}"))
    } else {
        let sign = if exponent < 0 { '-' } else { '+' };
        format!("{}e{sign}{:02}", trim(mantissa), exponent.abs())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(cols: u32, rows: u32, pixel: f64) -> Grid {
        let mut cfg = Config::default_config();
        cfg.reconstruction.columns = cols;
        cfg.reconstruction.rows = rows;
        cfg.reconstruction.pixel_size_cm = pixel;
        Grid::new(&cfg)
    }

    fn events(points: &[(f32, f32, f32)]) -> Events {
        let mut ev = Events::default();
        for &(x, y, w) in points {
            ev.energy.push(200.0);
            ev.scatter_x.push(0.0);
            ev.scatter_y.push(0.0);
            ev.x.push(x);
            ev.y.push(y);
            ev.wepl.push(w);
        }
        ev
    }

    #[test]
    fn the_image_is_centred_and_its_edges_belong_to_the_lower_pixel() {
        // 4 x 2 pixels of 0.5 cm: x from -1 to 1, y from -0.5 to 0.5.
        let g = grid(4, 2, 0.5);
        assert_eq!(g.pixel_of(-1.0, -0.5), Some((0, 0)));
        assert_eq!(g.pixel_of(-0.75, 0.25), Some((0, 1)));
        assert_eq!(g.pixel_of(0.0, 0.0), Some((2, 1)));
        assert_eq!(g.pixel_of(0.99, 0.49), Some((3, 1)));
        // The upper edges are outside ...
        assert_eq!(g.pixel_of(1.0, 0.0), None);
        assert_eq!(g.pixel_of(0.0, 0.5), None);
        // ... and so is everything below the lower ones, however close:
        // truncation would put these into column and row 0.
        assert_eq!(g.pixel_of(-1.01, 0.0), None);
        assert_eq!(g.pixel_of(0.0, -0.51), None);
        assert_eq!(g.pixel_of(-1.49, -0.99), None);
        assert_eq!(g.pixel_of(f32::NAN, 0.0), None);
        assert_eq!(g.pixel_of(0.0, f32::INFINITY), None);
    }

    #[test]
    fn a_pixel_is_the_mean_of_its_particles() {
        let g = grid(4, 2, 0.5);
        let ev = events(&[
            (-0.9, -0.4, 1.0), // pixel (0, 0)
            (-0.8, -0.3, 2.0), // pixel (0, 0)
            (0.7, 0.2, 5.0),   // pixel (3, 1)
            (0.1, 0.1, 9.0),   // pixel (2, 1), not selected
        ]);
        let r = Radiograph::from_events(&ev, &[0, 1, 2], &g);
        assert_eq!(r.count, [2, 0, 0, 0, 0, 0, 0, 1]);
        assert_eq!(r.mean[0], 1.5);
        assert_eq!(r.mean[7], 5.0);
        assert_eq!(r.filled(), 2);
        assert_eq!(r.range(), Some((1.5, 5.0)));
        assert_eq!(Radiograph::from_events(&ev, &[], &g).range(), None);
    }

    /// 3 x 2 pixels whose value tells where they are: 10 * ix + iy.
    fn labelled() -> Radiograph {
        Radiograph {
            cols: 3,
            rows: 2,
            pixel_cm: 0.1,
            mean: vec![0.0, 10.0, 20.0, 1.0, 11.0, 21.0],
            count: vec![1, 1, 1, 1, 0, 1],
        }
    }

    #[test]
    fn the_dicom_image_has_the_highest_y_in_its_top_row() {
        let r = labelled();
        // y up, x right: top row is iy = 1; (1, 1) is empty.
        assert_eq!(
            r.dicom_values(-1.0, 1.0, true, true),
            [1.0, -1.0, 21.0, 0.0, 10.0, 20.0]
        );
        // y = 0 on top
        assert_eq!(
            r.dicom_values(-1.0, 1.0, false, true),
            [0.0, 10.0, 20.0, 1.0, -1.0, 21.0]
        );
        // x to the left
        assert_eq!(
            r.dicom_values(-1.0, 1.0, true, false),
            [21.0, -1.0, 1.0, 20.0, 10.0, 0.0]
        );
        // cm to mm, the empty value with them
        assert_eq!(
            r.dicom_values(0.5, 10.0, true, true),
            [10.0, 5.0, 210.0, 0.0, 100.0, 200.0]
        );
    }

    #[test]
    fn the_scan_text_is_what_root_writes() {
        let text = labelled().scan_text(0.0);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3 + 6 + 1);
        assert_eq!(lines[0], "************************************************");
        assert_eq!(lines[1], "*    Row   *       x.x *       y.y * WEPL.WEPL *");
        assert_eq!(lines[2], lines[0]);
        // x is the outer loop, as in the macro.
        assert_eq!(lines[3], "*        0 *         0 *         0 *         0 *");
        assert_eq!(lines[4], "*        1 *         0 *         1 *         1 *");
        assert_eq!(lines[5], "*        2 *         1 *         0 *        10 *");
        assert_eq!(lines[6], "*        3 *         1 *         1 *         0 *");
        assert_eq!(lines[8], "*        5 *         2 *         1 *        21 *");
        assert_eq!(lines[9], lines[0]);
        assert!(lines.iter().all(|l| l.len() == 48));
    }

    /// `cols` x `rows` pixels of 1 cm; `fill(ix, iy)` is the WET, `None` empty.
    fn grid_of(cols: usize, rows: usize, fill: impl Fn(usize, usize) -> Option<f64>) -> Radiograph {
        let mut mean = Vec::new();
        let mut count = Vec::new();
        for iy in 0..rows {
            for ix in 0..cols {
                let v = fill(ix, iy);
                mean.push(v.unwrap_or(0.0));
                count.push(u32::from(v.is_some()));
            }
        }
        Radiograph {
            cols,
            rows,
            pixel_cm: 1.0,
            mean,
            count,
        }
    }

    #[test]
    fn the_rotation_axis_halves_the_sum_of_the_projections() {
        // 10 columns from x = -5 to 5. A block seen from two sides: once
        // at columns 2..4 (x -3..-1), once at 6..8 (x 1..3). Together they
        // are symmetric about x = 0.
        let a = grid_of(10, 3, |ix, _| (2..5).contains(&ix).then_some(4.0));
        let b = grid_of(10, 3, |ix, _| (6..9).contains(&ix).then_some(4.0));
        let axis = rotation_axis(&[&a, &b], None).unwrap();
        assert!(axis.x_cm.abs() < 1e-12, "{axis:?}");
        assert_eq!(axis.rows, 3);

        // Within a pixel: one block alone, columns 2..4 with WET 4, 4, 8:
        // half of 16 is reached 0 of the way into column 4 -> x = -1 + 0.
        let c = grid_of(10, 1, |ix, _| match ix {
            2 | 3 => Some(4.0),
            4 => Some(8.0),
            _ => None,
        });
        let axis = rotation_axis(&[&c], None).unwrap();
        assert!((axis.x_cm - (-1.0)).abs() < 1e-12, "{axis:?}");
        // ... and 1 / 4 of the way with 4, 4, 16 (half of 24 is 12).
        let d = grid_of(10, 1, |ix, _| match ix {
            2 | 3 => Some(4.0),
            4 => Some(16.0),
            _ => None,
        });
        assert!((rotation_axis(&[&d], None).unwrap().x_cm - (-0.75)).abs() < 1e-12);
    }

    #[test]
    fn the_axis_uses_the_chosen_rows_and_skips_empty_ones() {
        // The block moves one column right per row: rows 0..3 have their
        // axis at -2.5, -1.5, -0.5, 0.5; row 4 is empty.
        let r = grid_of(10, 5, |ix, iy| (iy < 4 && ix == 2 + iy).then_some(1.0));
        let all = rotation_axis(&[&r], None).unwrap();
        assert_eq!(all.rows, 4);
        assert!((all.x_cm - (-1.0)).abs() < 1e-12, "{all:?}");
        assert_eq!(all.spread_cm, (-2.5, 0.5));
        let some = rotation_axis(&[&r], Some((1, 2))).unwrap();
        assert!(
            (some.x_cm - (-1.0)).abs() < 1e-12 && some.rows == 2,
            "{some:?}"
        );
        assert_eq!(rotation_axis(&[&r], Some((4, 4))), None);
        assert_eq!(rotation_axis(&[], None), None);
    }

    #[test]
    fn numbers_are_printed_with_eight_significant_digits() {
        for (v, text) in [
            (0.0, "0"),
            (2.21260043, "2.2126004"),
            (12.3456789012, "12.345679"),
            (10.0, "10"),
            (0.5, "0.5"),
            (0.00012345678912, "0.00012345679"),
            (0.0000123, "1.23e-05"),
            (123456789.0, "1.2345679e+08"),
            (-3.25, "-3.25"),
            (45.5579, "45.5579"),
        ] {
            assert_eq!(general(v), text, "{v}");
        }
    }
}
