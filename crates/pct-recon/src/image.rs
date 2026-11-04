//! 2-D maps (radiographs, projections, slices) and their PNG rendering.

use std::path::Path;

/// A map with `nx` columns and `ny` rows, `data[ix * ny + iy]` (x-major,
/// like the `WEPL[i][j]` arrays of the original macros); iy = 0 is the
/// bottom row (y increases upwards).
#[derive(Debug, Clone, PartialEq)]
pub struct Map2 {
    pub nx: usize,
    pub ny: usize,
    pub data: Vec<f64>,
}

impl Map2 {
    pub fn zeros(nx: usize, ny: usize) -> Map2 {
        Map2 {
            nx,
            ny,
            data: vec![0.0; nx * ny],
        }
    }

    #[inline]
    pub fn get(&self, ix: usize, iy: usize) -> f64 {
        self.data[ix * self.ny + iy]
    }

    #[inline]
    pub fn set(&mut self, ix: usize, iy: usize, v: f64) {
        self.data[ix * self.ny + iy] = v;
    }

    #[inline]
    pub fn add(&mut self, ix: usize, iy: usize, v: f64) {
        self.data[ix * self.ny + iy] += v;
    }

    pub fn min_max(&self) -> (f64, f64) {
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        for &v in &self.data {
            if v.is_finite() {
                lo = lo.min(v);
                hi = hi.max(v);
            }
        }
        if lo > hi { (0.0, 0.0) } else { (lo, hi) }
    }

    /// The table `x y <name>` of all pixels (x-major order, as the original
    /// `RG_Output.txt`).
    pub fn to_table(&self, value_name: &str) -> crate::table::Table {
        let mut t = crate::table::Table::new(&["x", "y", value_name]);
        for ix in 0..self.nx {
            for iy in 0..self.ny {
                t.push_row(&[ix as f32, iy as f32, self.get(ix, iy) as f32]);
            }
        }
        t
    }

    /// Plain text `X Y value` with a header line, as `RotatingMovie/Angle*.txt`.
    pub fn write_plain(&self, path: &Path, header: &str) -> Result<(), String> {
        use std::io::Write;
        let f = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut w = std::io::BufWriter::new(f);
        let r = (|| -> std::io::Result<()> {
            writeln!(w, "{header}")?;
            for ix in 0..self.nx {
                for iy in 0..self.ny {
                    writeln!(w, "{ix} {iy} {}", crate::table::fmt_g(self.get(ix, iy)))?;
                }
            }
            w.flush()
        })();
        r.map_err(|e| format!("writing {}: {e}", path.display()))
    }

    /// 16-bit greyscale PNG; values are windowed to `[lo, hi]` (black ..
    /// white) and raised to `exponent` after windowing when it is not 1.
    /// The top row of the image is the highest y.
    pub fn write_png(&self, path: &Path, lo: f64, hi: f64, exponent: f64) -> Result<(), String> {
        let f = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let w = std::io::BufWriter::new(f);
        let mut enc = png::Encoder::new(w, self.nx as u32, self.ny as u32);
        enc.set_color(png::ColorType::Grayscale);
        enc.set_depth(png::BitDepth::Sixteen);
        let mut writer = enc
            .write_header()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let span = if hi > lo { hi - lo } else { 1.0 };
        let scale = |v: f64| -> u16 {
            let v = if v.is_finite() { v.clamp(lo, hi) } else { lo };
            let mut u = (v - lo) / span;
            if exponent != 1.0 {
                u = u.powf(exponent);
            }
            (u * 65535.0).round() as u16
        };
        let mut bytes = Vec::with_capacity(self.nx * self.ny * 2);
        for iy in (0..self.ny).rev() {
            for ix in 0..self.nx {
                bytes.extend_from_slice(&scale(self.get(ix, iy)).to_be_bytes());
            }
        }
        writer
            .write_image_data(&bytes)
            .map_err(|e| format!("writing {}: {e}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_and_tables() {
        let mut m = Map2::zeros(3, 2);
        m.set(0, 0, 1.0);
        m.set(2, 1, 4.0);
        assert_eq!(m.min_max(), (0.0, 4.0));
        let dir = std::env::temp_dir().join(format!("pct-recon-image-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("m.png");
        m.write_png(&p, 0.0, 4.0, 1.0).unwrap();
        let dec = png::Decoder::new(std::fs::File::open(&p).unwrap());
        let mut r = dec.read_info().unwrap();
        let mut buf = vec![0; r.output_buffer_size()];
        let info = r.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height), (3, 2));
        // top row is y = 1: pixel (2, 1) = 4 -> white
        assert_eq!(&buf[4..6], &[0xff, 0xff]);
        // bottom-left (0, 0) = 1 -> a quarter
        let v = u16::from_be_bytes([buf[6], buf[7]]);
        assert_eq!(v, 16384);
        let t = m.to_table("WEPL");
        assert_eq!(t.rows, 6);
        assert_eq!(t.row(5), &[2.0, 1.0, 4.0]);
    }
}
