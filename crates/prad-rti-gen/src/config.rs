//! Configuration file (TOML). The commented template `prad-rti-gen.toml` is
//! compiled in and serves as the built-in defaults; a user file only needs to
//! contain the keys it wants to change.

use serde::Deserialize;
use std::path::{Path, PathBuf};

/// The commented default configuration (also written by `--init-config`).
pub const DEFAULT_CONFIG: &str = include_str!("../prad-rti-gen.toml");
pub const CONFIG_FILE_NAME: &str = "prad-rti-gen.toml";

#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Unit {
    Mm,
    Cm,
}

impl Unit {
    /// Factor that converts a value in this unit to mm.
    pub fn to_mm(self) -> f64 {
        match self {
            Unit::Mm => 1.0,
            Unit::Cm => 10.0,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Unit::Mm => "mm",
            Unit::Cm => "cm",
        }
    }
}

/// One of the three axes of the reconstruction grid.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Axis {
    X,
    Y,
    Z,
}

impl Axis {
    pub fn index(self) -> usize {
        self as usize
    }
    pub fn name(self) -> &'static str {
        ["X", "Y", "Z"][self.index()]
    }
}

/// A direction in the patient: Left, Right, Anterior, Posterior, Superior
/// (head), Inferior (feet).
#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
pub enum Direction {
    L,
    R,
    A,
    P,
    S,
    I,
}

impl Direction {
    /// Unit vector in the DICOM patient coordinate system, whose axes
    /// point to the patient's left, posterior and head.
    pub fn vector(self) -> [f64; 3] {
        match self {
            Direction::L => [1.0, 0.0, 0.0],
            Direction::R => [-1.0, 0.0, 0.0],
            Direction::P => [0.0, 1.0, 0.0],
            Direction::A => [0.0, -1.0, 0.0],
            Direction::S => [0.0, 0.0, 1.0],
            Direction::I => [0.0, 0.0, -1.0],
        }
    }
    /// The patient axis this direction lies on: 0 left-right, 1
    /// anterior-posterior, 2 head-feet.
    pub fn patient_axis(self) -> usize {
        match self {
            Direction::L | Direction::R => 0,
            Direction::A | Direction::P => 1,
            Direction::S | Direction::I => 2,
        }
    }
}

/// What a stored volume value means.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Scale {
    /// The relative stopping power itself (water = 1).
    Rsp,
    /// 1000 x (RSP - 1): water 0, vacuum -1000, like Hounsfield units.
    Hu,
}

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

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GeometryCfg {
    pub radiation_machine_name: String,
    pub primary_dosimeter_unit: String,
    pub radiation_machine_sad_mm: f64,
    pub rt_image_sid_mm: f64,
    pub gantry_angle_deg: f64,
    pub beam_limiting_device_angle_deg: f64,
    pub patient_support_angle_deg: f64,
    pub x_ray_image_receptor_angle_deg: f64,
    pub x_ray_image_receptor_translation_mm: Vec<f64>,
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
    pub rescale_slope: f64,
    pub rescale_type: String,
    pub window: Vec<f64>,
    pub patient_position: String,
    pub series_number: i32,
    pub series_description: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatientCfg {
    pub name: String,
    pub id: String,
    pub birth_date: String,
    pub sex: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StudyCfg {
    pub study_instance_uid: String,
    pub series_instance_uid: String,
    pub frame_of_reference_uid: String,
    pub study_id: String,
    pub study_description: String,
    pub accession_number: String,
    pub referring_physician: String,
    pub series_number: i32,
    pub series_description: String,
    pub operator: String,
    pub institution_name: String,
    pub manufacturer: String,
    pub specific_character_set: String,
}

/// Recursively overlay `user` on top of `base` (tables are merged, everything else replaced).
fn merge(base: &mut toml::Table, user: toml::Table) {
    for (k, v) in user {
        match (base.get_mut(&k), v) {
            (Some(toml::Value::Table(b)), toml::Value::Table(u)) => merge(b, u),
            (_, v) => {
                base.insert(k, v);
            }
        }
    }
}

impl Config {
    /// Built-in defaults.
    pub fn default_config() -> Config {
        toml::from_str(DEFAULT_CONFIG).expect("built-in default config must be valid")
    }

    /// Load a config file and overlay it on the built-in defaults.
    pub fn load(path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read config {}: {e}", path.display()))?;
        let mut base: toml::Table = toml::from_str(DEFAULT_CONFIG).expect("valid default config");
        let user: toml::Table =
            toml::from_str(&text).map_err(|e| format!("config {}: {e}", path.display()))?;
        merge(&mut base, user);
        let cfg: Config = toml::Value::Table(base)
            .try_into()
            .map_err(|e| format!("config {}: {e}", path.display()))?;
        cfg.validate()
            .map_err(|e| format!("config {}: {e}", path.display()))?;
        Ok(cfg)
    }

    /// Find the config file to use when none is given on the command line.
    pub fn locate() -> Option<PathBuf> {
        let cwd = PathBuf::from(CONFIG_FILE_NAME);
        if cwd.is_file() {
            return Some(cwd);
        }
        let exe_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
        let p = exe_dir.join(CONFIG_FILE_NAME);
        p.is_file().then_some(p)
    }

    fn validate(&self) -> Result<(), String> {
        let im = &self.image;
        let g = &self.geometry;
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
        if !im.rescale_slope.is_finite() || im.rescale_slope <= 0.0 {
            return Err("image.rescale_slope must be > 0".into());
        }
        if im
            .pixel_spacing_mm
            .iter()
            .any(|v| !v.is_finite() || *v <= 0.0)
        {
            return Err("image.pixel_spacing_mm values must be > 0".into());
        }
        let numbers: [(&str, &[f64]); 9] = [
            ("image.rt_image_position_mm", &im.rt_image_position_mm),
            ("image.window", &im.window),
            (
                "geometry.radiation_machine_sad_mm",
                &[g.radiation_machine_sad_mm],
            ),
            ("geometry.rt_image_sid_mm", &[g.rt_image_sid_mm]),
            ("geometry.gantry_angle_deg", &[g.gantry_angle_deg]),
            (
                "geometry.beam_limiting_device_angle_deg",
                &[g.beam_limiting_device_angle_deg],
            ),
            (
                "geometry.patient_support_angle_deg",
                &[g.patient_support_angle_deg],
            ),
            (
                "geometry.x_ray_image_receptor_angle_deg",
                &[g.x_ray_image_receptor_angle_deg],
            ),
            (
                "geometry.x_ray_image_receptor_translation_mm",
                &g.x_ray_image_receptor_translation_mm,
            ),
        ];
        for (name, values) in numbers {
            if values.iter().any(|v| !v.is_finite()) {
                return Err(format!("{name} must be finite (no nan or inf)"));
            }
        }
        if !matches!(im.rt_image_position_mm.len(), 0 | 2) {
            return Err("image.rt_image_position_mm must be [] or [x, y]".into());
        }
        if !matches!(im.window.len(), 0 | 2) {
            return Err("image.window must be [] or [centre, width]".into());
        }
        if im.image_type.len() < 3 {
            return Err("image.image_type needs at least 3 values, e.g. [\"DERIVED\", \"SECONDARY\", \"RADIOGRAPH\"]".into());
        }
        if !matches!(
            self.geometry.x_ray_image_receptor_translation_mm.len(),
            0 | 3
        ) {
            return Err(
                "geometry.x_ray_image_receptor_translation_mm must be [] or [x, y, z]".into(),
            );
        }
        self.volume.validate()?;
        for (name, uid) in [
            ("study.study_instance_uid", &self.study.study_instance_uid),
            ("study.series_instance_uid", &self.study.series_instance_uid),
            (
                "study.frame_of_reference_uid",
                &self.study.frame_of_reference_uid,
            ),
        ] {
            if !uid.is_empty() && !is_valid_uid(uid) {
                return Err(format!("{name} is not a valid DICOM UID: {uid}"));
            }
        }
        Ok(())
    }
}

impl VolumeCfg {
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
        if self.window.iter().any(|v| !v.is_finite()) {
            return Err("volume.window must be finite (no nan or inf)".into());
        }
        if !matches!(self.window.len(), 0 | 2) {
            return Err("volume.window must be [] or [centre, width]".into());
        }
        // Three directions along three different patient axes: anything
        // else (two axes both pointing left-right, say) is not a grid.
        let mut seen = [false; 3];
        for d in self.patient_axes {
            seen[d.patient_axis()] = true;
        }
        if seen != [true; 3] {
            return Err(
                "volume.patient_axes needs one of L/R, one of A/P and one of S/I, \
                 e.g. [\"L\", \"S\", \"P\"]"
                    .into(),
            );
        }
        Ok(())
    }
}

/// A slice thickness is 0 (the voxel size) or a positive, finite length.
pub fn check_slice_thickness(mm: f64) -> Result<(), String> {
    if mm.is_finite() && mm >= 0.0 {
        Ok(())
    } else {
        Err("must be a length in mm, or 0 for the voxel size".into())
    }
}

pub fn is_valid_uid(uid: &str) -> bool {
    uid.len() <= 64
        && !uid.is_empty()
        && uid.split('.').all(|c| {
            !c.is_empty()
                && c.bytes().all(|b| b.is_ascii_digit())
                && (c == "0" || !c.starts_with('0'))
        })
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
        assert_eq!(cfg.volume.output, Scale::Rsp);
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
            "[volume]\nslice_axis = \"z\"\npatient_axes = [\"R\", \"A\", \"S\"]\noutput = \"hu\"\n",
        )
        .unwrap();
        let cfg = Config::load(&p).unwrap();
        assert_eq!(cfg.volume.slice_axis, Axis::Z);
        assert_eq!(cfg.volume.output, Scale::Hu);
        assert_eq!(cfg.volume.patient_axes[0], Direction::R);
    }

    #[test]
    fn uid_syntax() {
        assert!(is_valid_uid("1.2.840.10008.5.1.4.1.1.481.1"));
        assert!(!is_valid_uid("1.02.3"));
        assert!(!is_valid_uid("1..2"));
        assert!(!is_valid_uid("1.2.a"));
    }
}
