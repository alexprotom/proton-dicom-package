//! Tracker and beam-line geometry: the eleven numbers of the original
//! `Geometry.txt` (`Get_Geometry.C`). All lengths in cm.
//!
//! The beam travels along +z. Each tracker has an x-fibre plane and a y-fibre
//! plane separated by a gap; `z_u`/`z_d` are the tracker centres, so the x
//! planes are at `z - gap/2` and the y planes at `z + gap/2`.

use serde::Deserialize;
use std::path::Path;

#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Geometry {
    /// Virtual source distance of the horizontal scanning magnet, S_x.
    pub source_distance_x_cm: f64,
    /// Virtual source distance of the vertical scanning magnet, S_y.
    pub source_distance_y_cm: f64,
    /// Upstream tracker position along the beam, Z_u.
    pub upstream_tracker_z_cm: f64,
    /// Downstream tracker position along the beam, Z_d.
    pub downstream_tracker_z_cm: f64,
    /// Gap between the x and y fibre planes of the upstream tracker, dz_u.
    pub upstream_plane_gap_cm: f64,
    /// Gap between the x and y fibre planes of the downstream tracker, dz_d.
    pub downstream_plane_gap_cm: f64,
    /// Alignment offsets added to the fibre positions.
    pub upstream_offset_x_cm: f64,
    pub upstream_offset_y_cm: f64,
    pub downstream_offset_x_cm: f64,
    pub downstream_offset_y_cm: f64,
    /// Fibre pitch; a fibre index step of 1 is half a fibre width (the two
    /// layers of a plane are staggered).
    pub fiber_width_cm: f64,
}

impl Geometry {
    /// z of the upstream x-fibre plane.
    pub fn z_ux(&self) -> f64 {
        self.upstream_tracker_z_cm - 0.5 * self.upstream_plane_gap_cm
    }
    /// z of the upstream y-fibre plane.
    pub fn z_uy(&self) -> f64 {
        self.upstream_tracker_z_cm + 0.5 * self.upstream_plane_gap_cm
    }
    /// z of the downstream x-fibre plane.
    pub fn z_dx(&self) -> f64 {
        self.downstream_tracker_z_cm - 0.5 * self.downstream_plane_gap_cm
    }
    /// z of the downstream y-fibre plane.
    pub fn z_dy(&self) -> f64 {
        self.downstream_tracker_z_cm + 0.5 * self.downstream_plane_gap_cm
    }

    /// The original text format: eleven lines `value unit`, the product of
    /// the two being the quantity in cm, in the order S_x, S_y, Z_u, Z_d,
    /// dz_u, dz_d, x_u offset, y_u offset, x_d offset, y_d offset, fibre width.
    pub fn from_legacy_file(path: &Path) -> Result<Geometry, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read geometry file {}: {e}", path.display()))?;
        let mut v = Vec::with_capacity(11);
        for (i, line) in text.lines().enumerate() {
            let t = line.trim();
            if t.is_empty() || t.starts_with('#') {
                continue;
            }
            let mut it = t.split_whitespace();
            let value: f64 = it.next().and_then(|s| s.parse().ok()).ok_or_else(|| {
                format!("{}: line {}: expected `value unit`", path.display(), i + 1)
            })?;
            let unit: f64 = it.next().and_then(|s| s.parse().ok()).ok_or_else(|| {
                format!("{}: line {}: expected `value unit`", path.display(), i + 1)
            })?;
            v.push(value * unit);
            if v.len() == 11 {
                break;
            }
        }
        if v.len() < 11 {
            return Err(format!(
                "{}: expected 11 `value unit` lines, found {}",
                path.display(),
                v.len()
            ));
        }
        Ok(Geometry {
            source_distance_x_cm: v[0],
            source_distance_y_cm: v[1],
            upstream_tracker_z_cm: v[2],
            downstream_tracker_z_cm: v[3],
            upstream_plane_gap_cm: v[4],
            downstream_plane_gap_cm: v[5],
            upstream_offset_x_cm: v[6],
            upstream_offset_y_cm: v[7],
            downstream_offset_x_cm: v[8],
            downstream_offset_y_cm: v[9],
            fiber_width_cm: v[10],
        })
    }

    pub fn validate(&self) -> Result<(), String> {
        let finite = [
            self.source_distance_x_cm,
            self.source_distance_y_cm,
            self.upstream_tracker_z_cm,
            self.downstream_tracker_z_cm,
            self.upstream_plane_gap_cm,
            self.downstream_plane_gap_cm,
            self.upstream_offset_x_cm,
            self.upstream_offset_y_cm,
            self.downstream_offset_x_cm,
            self.downstream_offset_y_cm,
            self.fiber_width_cm,
        ]
        .iter()
        .all(|v| v.is_finite());
        if !finite {
            return Err("geometry values must be finite".into());
        }
        if self.source_distance_x_cm <= 0.0 || self.source_distance_y_cm <= 0.0 {
            return Err("geometry.source_distance_*_cm must be > 0".into());
        }
        if self.downstream_tracker_z_cm <= self.upstream_tracker_z_cm {
            return Err("geometry.downstream_tracker_z_cm must be > upstream_tracker_z_cm".into());
        }
        if self.fiber_width_cm <= 0.0 {
            return Err("geometry.fiber_width_cm must be > 0".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_legacy_file() {
        let dir = std::env::temp_dir().join(format!("pct-recon-geom-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("Geometry.txt");
        std::fs::write(
            &p,
            "660.0 1\n730.0 1\n-26.0 1\n26.0 1\n-8 0.1\n-2 0.1\n-1.1 1\n0.5 1\n+0.7 1\n0.3 1\n1.01 0.1",
        )
        .unwrap();
        let g = Geometry::from_legacy_file(&p).unwrap();
        assert_eq!(g.source_distance_x_cm, 660.0);
        assert!((g.upstream_plane_gap_cm + 0.8).abs() < 1e-12);
        assert!((g.fiber_width_cm - 0.101).abs() < 1e-12);
        assert!((g.z_ux() - (-26.0 + 0.4)).abs() < 1e-12);
        assert!((g.z_dy() - (26.0 - 0.1)).abs() < 1e-12);
        g.validate().unwrap();
    }
}
