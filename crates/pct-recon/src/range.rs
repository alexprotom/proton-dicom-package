//! Range–energy table of protons in water (`K_to_R.C`, `R_to_K.C`).
//!
//! The original macros read the TNtuple `R_from_K.root` (kinetic energy in
//! MeV, CSDA range in cm) and interpolated linearly on fine grids. Here the
//! same table is compiled in and interpolated linearly; a different table can
//! be loaded from a two-column text file (`MeV R`, comment lines start with
//! `#`, an optional header line of names).

const WATER: &str = include_str!("../data/water_range.txt");

#[derive(Debug, Clone)]
pub struct RangeTable {
    /// Kinetic energy (MeV), strictly increasing.
    energy: Vec<f64>,
    /// Range (cm), strictly increasing.
    range: Vec<f64>,
}

impl RangeTable {
    /// The built-in proton-in-water table (0 .. 330 MeV, 1 MeV steps).
    pub fn water() -> RangeTable {
        RangeTable::parse(WATER).expect("built-in range table must be valid")
    }

    pub fn load(path: &std::path::Path) -> Result<RangeTable, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read range table {}: {e}", path.display()))?;
        RangeTable::parse(&text).map_err(|e| format!("range table {}: {e}", path.display()))
    }

    pub fn parse(text: &str) -> Result<RangeTable, String> {
        let mut energy = Vec::new();
        let mut range = Vec::new();
        for (i, line) in text.lines().enumerate() {
            let t = line.trim();
            if t.is_empty() || t.starts_with('#') {
                continue;
            }
            let f: Vec<&str> = t
                .split([' ', '\t', ',', ';'])
                .filter(|s| !s.is_empty())
                .collect();
            if f.len() < 2 {
                return Err(format!("line {}: expected two columns (MeV, cm)", i + 1));
            }
            match (f[0].parse::<f64>(), f[1].parse::<f64>()) {
                (Ok(k), Ok(r)) => {
                    energy.push(k);
                    range.push(r);
                }
                _ if energy.is_empty() => continue, // header line
                _ => return Err(format!("line {}: cannot parse '{t}'", i + 1)),
            }
        }
        if energy.len() < 2 {
            return Err("a range table needs at least two rows".into());
        }
        for w in energy.windows(2) {
            if w[1].is_nan() || w[1] <= w[0] {
                return Err("energies must increase strictly".into());
            }
        }
        for w in range.windows(2) {
            if w[1].is_nan() || w[1] <= w[0] {
                return Err("ranges must increase strictly".into());
            }
        }
        Ok(RangeTable { energy, range })
    }

    pub fn max_energy(&self) -> f64 {
        *self.energy.last().unwrap()
    }

    pub fn max_range(&self) -> f64 {
        *self.range.last().unwrap()
    }

    /// Range in water (cm) of a proton with kinetic energy `k` (MeV).
    /// Below the table the first row's range is returned (0 for the built-in
    /// table); above it the last segment is extrapolated.
    pub fn k_to_r(&self, k: f64) -> f64 {
        interpolate(&self.energy, &self.range, k)
    }

    /// Kinetic energy (MeV) of a proton with residual range `r` (cm).
    pub fn r_to_k(&self, r: f64) -> f64 {
        interpolate(&self.range, &self.energy, r)
    }
}

fn interpolate(xs: &[f64], ys: &[f64], x: f64) -> f64 {
    if x.is_nan() || x <= xs[0] {
        return ys[0];
    }
    let n = xs.len();
    // first index with xs[j] >= x, as in the original `while(x > K_[j]) j++`
    let j = xs.partition_point(|v| *v < x).min(n - 1).max(1);
    let (x0, x1, y0, y1) = (xs[j - 1], xs[j], ys[j - 1], ys[j]);
    y0 + (y1 - y0) * (x - x0) / (x1 - x0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_table_round_trips() {
        let t = RangeTable::water();
        assert_eq!(t.max_energy(), 330.0);
        assert!((t.k_to_r(200.0) - 25.973343).abs() < 1e-6);
        assert!((t.k_to_r(100.0) - 7.719894).abs() < 1e-6);
        for k in [1.5, 70.25, 199.99, 229.7, 329.5] {
            let r = t.k_to_r(k);
            assert!((t.r_to_k(r) - k).abs() < 1e-9, "{k}");
        }
        assert_eq!(t.k_to_r(0.0), 0.0);
        assert_eq!(t.k_to_r(-5.0), 0.0);
        assert_eq!(t.r_to_k(0.0), 0.0);
        // extrapolation beyond the last row continues the last segment
        let slope = (60.414177 - 60.11136) / 1.0;
        assert!((t.k_to_r(331.0) - (60.414177 + slope)).abs() < 1e-6);
    }

    #[test]
    fn midpoints_interpolate_linearly() {
        let t = RangeTable::parse("MeV R\n0 0\n10 1\n20 4\n").unwrap();
        assert_eq!(t.k_to_r(5.0), 0.5);
        assert_eq!(t.k_to_r(15.0), 2.5);
        assert_eq!(t.r_to_k(2.5), 15.0);
    }

    #[test]
    fn bad_tables_are_rejected() {
        assert!(RangeTable::parse("0 0\n10 1\n5 2\n").is_err());
        assert!(RangeTable::parse("0 0\n").is_err());
        assert!(RangeTable::parse("0 0\n1 x\n").is_err());
    }
}
