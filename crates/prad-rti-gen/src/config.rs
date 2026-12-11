//! Configuration file (TOML). The commented template `prad-rti-gen.toml` is
//! compiled in and serves as the built-in defaults; a user file only needs to
//! contain the keys it wants to change.

use rds_pct_core::config::{Format, finite};
// The sections and types that mean the same in every tool of the package.
pub use rds_pct_core::config::{PatientCfg, RtGeometryCfg as GeometryCfg, StudyCfg, Unit};
// How a volume lies in the patient and how it is stored, shared with pct-recon.
pub use rds_pct_core::ctimage::{Axis, Direction, Scale, check_slice_thickness};
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// The commented default configuration (also written by `--init-config`).
pub const DEFAULT_CONFIG: &str = include_str!("../prad-rti-gen.toml");
pub const CONFIG_FILE_NAME: &str = "prad-rti-gen.toml";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub input: InputCfg,
    pub image: ImageCfg,
    pub geometry: GeometryCfg,
    pub volume: VolumeCfg,
    pub patient: PatientCfg,
    pub study: StudyCfg,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputCfg {
    pub x_column: String,
    pub y_column: String,
    pub value_column: String,
    pub wepl_unit: Unit,
    pub y_axis_up: bool,
    pub x_axis_right: bool,
    pub missing_value: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageCfg {
    pub output_unit: Unit,
    pub rescale_slope: f64,
    pub rescale_type: String,
    pub pixel_spacing_mm: [f64; 2],
    pub rt_image_position_mm: Vec<f64>,
    pub image_type: Vec<String>,
    pub conversion_type: String,
    pub rt_image_label: String,
    pub rt_image_name: String,
    pub rt_image_description: String,
    pub window: Vec<f64>,
}

/// Conversion of a reconstructed volume (ROOT ntuple) into a CT series.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VolumeCfg {
    pub ntuple: String,
    pub iteration_column: String,
    pub x_column: String,
    pub y_column: String,
    pub z_column: String,
    pub value_column: String,
    pub edge_column: String,
    pub length_unit: Unit,
    /// -1: the last iteration in the file.
    pub iteration: i64,
    pub slice_axis: Axis,
    pub patient_axes: [Direction; 3],
    /// 0: the voxel size.
    pub slice_thickness_mm: f64,
    pub output: Scale,
    /// HU-to-RSP calibration curve for `output = "hu"`: points [HU, RSP].
    pub hu_to_rsp: Vec<[f64; 2]>,
    pub rescale_slope: f64,
    pub rescale_type: String,
    pub window: Vec<f64>,
    pub patient_position: String,
    pub series_number: i32,
    pub series_description: String,
}

impl Config {
    /// Built-in defaults.
    pub fn default_config() -> Config {
        rds_pct_core::config::built_in(DEFAULT_CONFIG, Format::Toml)
    }

    /// Load a config file and overlay it on the built-in defaults.
    pub fn load(path: &Path) -> Result<Config, String> {
        let cfg: Config = rds_pct_core::config::load(DEFAULT_CONFIG, Format::Toml, path)?;
        cfg.validate()
            .map_err(|e| format!("config {}: {e}", path.display()))?;
        Ok(cfg)
    }

    /// Find the config file to use when none is given on the command line.
    pub fn locate() -> Option<PathBuf> {
        rds_pct_core::config::locate(&[CONFIG_FILE_NAME])
    }

    fn validate(&self) -> Result<(), String> {
        let im = &self.image;
        // TOML has `nan` and `inf`; DICOM has neither - not as a 16-bit
        // pixel and not as a Decimal String. A NaN for missing pixels in
        // particular would not mark them: it would be stored as the largest
        // pixel value.
        if !self.input.missing_value.is_finite() {
            return Err(
                "input.missing_value must be a finite number (DICOM pixels cannot hold NaN; \
                 use a value outside the WEPL range, e.g. 0)"
                    .into(),
            );
        }
        if im
            .pixel_spacing_mm
            .iter()
            .any(|v| !v.is_finite() || *v <= 0.0)
        {
            return Err("image.pixel_spacing_mm values must be > 0".into());
        }
        rds_pct_core::rtimage::validate(
            im.rescale_slope,
            &im.rt_image_position_mm,
            &im.window,
            &im.image_type,
        )?;
        self.geometry.validate()?;
        self.volume.validate()?;
        self.study.validate()
    }
}

impl VolumeCfg {
    /// How the grid lies in the patient and along which axis it is cut.
    pub fn layout(&self) -> rds_pct_core::ctimage::Layout {
        rds_pct_core::ctimage::Layout {
            slice_axis: self.slice_axis,
            patient_axes: self.patient_axes,
        }
    }

    fn validate(&self) -> Result<(), String> {
        for (name, value) in [
            ("volume.ntuple", &self.ntuple),
            ("volume.iteration_column", &self.iteration_column),
            ("volume.x_column", &self.x_column),
            ("volume.y_column", &self.y_column),
            ("volume.z_column", &self.z_column),
            ("volume.value_column", &self.value_column),
            ("volume.edge_column", &self.edge_column),
        ] {
            if value.is_empty() {
                return Err(format!("{name} must not be empty"));
            }
        }
        if self.iteration < -1 {
            return Err("volume.iteration must be an iteration number, or -1 for the last".into());
        }
        check_slice_thickness(self.slice_thickness_mm)
            .map_err(|e| format!("volume.slice_thickness_mm {e}"))?;
        if !self.rescale_slope.is_finite() || self.rescale_slope <= 0.0 {
            return Err("volume.rescale_slope must be > 0".into());
        }
        rds_pct_core::ctimage::HuCurve::new(&self.hu_to_rsp)
            .map_err(|e| format!("volume.hu_to_rsp {e}"))?;
        finite("volume.window", &self.window)?;
        if !matches!(self.window.len(), 0 | 2) {
            return Err("volume.window must be [] or [centre, width]".into());
        }
        rds_pct_core::ctimage::check_patient_axes(&self.patient_axes)
            .map_err(|e| format!("volume.patient_axes {e}"))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_defaults_parse_and_validate() {
        let cfg = Config::default_config();
        cfg.validate().unwrap();
        assert_eq!(cfg.input.wepl_unit, Unit::Cm);
        assert_eq!(cfg.image.output_unit, Unit::Mm);
        assert_eq!(cfg.volume.slice_axis, Axis::Y);
        assert_eq!(
            cfg.volume.patient_axes,
            [Direction::L, Direction::S, Direction::P]
        );
        assert_eq!(cfg.volume.output, Scale::Hu);
        let curve = rds_pct_core::ctimage::HuCurve::new(&cfg.volume.hu_to_rsp).unwrap();
        assert!(curve.hu(1.0).abs() < 5.0, "water {} HU", curve.hu(1.0));
    }

    #[test]
    fn a_partial_file_overrides_only_its_keys() {
        let dir = std::env::temp_dir().join(format!("prad-rti-gen-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("partial.toml");
        std::fs::write(&p, "[image]\npixel_spacing_mm = [0.5, 0.25]\n").unwrap();
        let cfg = Config::load(&p).unwrap();
        assert_eq!(cfg.image.pixel_spacing_mm, [0.5, 0.25]);
        assert_eq!(cfg.image.rescale_slope, 0.01);
        assert_eq!(cfg.input.wepl_unit, Unit::Cm);
    }

    #[test]
    fn unknown_keys_are_errors() {
        let dir = std::env::temp_dir().join(format!("prad-rti-gen-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("typo.toml");
        std::fs::write(&p, "[image]\npixel_spacing = [1, 1]\n").unwrap();
        assert!(Config::load(&p).unwrap_err().contains("unknown field"));
    }

    #[test]
    fn nan_and_inf_are_rejected() {
        let dir = std::env::temp_dir().join(format!("prad-rti-gen-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (file, text, key) in [
            (
                "nan.toml",
                "[input]\nmissing_value = nan\n",
                "input.missing_value",
            ),
            (
                "inf.toml",
                "[input]\nmissing_value = inf\n",
                "input.missing_value",
            ),
            (
                "slope.toml",
                "[image]\nrescale_slope = inf\n",
                "image.rescale_slope",
            ),
            (
                "window.toml",
                "[image]\nwindow = [nan, 100.0]\n",
                "image.window",
            ),
            (
                "gantry.toml",
                "[geometry]\ngantry_angle_deg = nan\n",
                "geometry.gantry_angle_deg",
            ),
        ] {
            let p = dir.join(file);
            std::fs::write(&p, text).unwrap();
            let err = Config::load(&p).unwrap_err();
            assert!(err.contains(key), "{file}: {err}");
        }
    }

    #[test]
    fn the_volume_section_is_validated() {
        let dir = std::env::temp_dir().join(format!("prad-rti-gen-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (file, text, expected) in [
            (
                "thickness.toml",
                "[volume]\nslice_thickness_mm = -1.0\n",
                "volume.slice_thickness_mm",
            ),
            (
                "thickness-nan.toml",
                "[volume]\nslice_thickness_mm = nan\n",
                "volume.slice_thickness_mm",
            ),
            (
                "vslope.toml",
                "[volume]\nrescale_slope = 0.0\n",
                "volume.rescale_slope",
            ),
            (
                "curve.toml",
                "[volume]\nhu_to_rsp = [[0.0, 1.0], [100.0, 0.9]]\n",
                "volume.hu_to_rsp must rise",
            ),
            (
                "axes.toml",
                "[volume]\npatient_axes = [\"L\", \"R\", \"S\"]\n",
                "volume.patient_axes",
            ),
            (
                "axis-name.toml",
                "[volume]\npatient_axes = [\"L\", \"S\", \"Q\"]\n",
                "unknown variant",
            ),
            (
                "slice-axis.toml",
                "[volume]\nslice_axis = \"w\"\n",
                "unknown variant",
            ),
            (
                "iteration.toml",
                "[volume]\niteration = -2\n",
                "volume.iteration",
            ),
            (
                "column.toml",
                "[volume]\nvalue_column = \"\"\n",
                "volume.value_column",
            ),
        ] {
            let p = dir.join(file);
            std::fs::write(&p, text).unwrap();
            let err = Config::load(&p).unwrap_err();
            assert!(err.contains(expected), "{file}: {err}");
        }
        let p = dir.join("volume-ok.toml");
        std::fs::write(
            &p,
            "[volume]\nslice_axis = \"z\"\npatient_axes = [\"R\", \"A\", \"S\"]\noutput = \"rsp\"\n",
        )
        .unwrap();
        let cfg = Config::load(&p).unwrap();
        assert_eq!(cfg.volume.slice_axis, Axis::Z);
        assert_eq!(cfg.volume.output, Scale::Rsp);
        assert_eq!(cfg.volume.patient_axes[0], Direction::R);
    }
}
