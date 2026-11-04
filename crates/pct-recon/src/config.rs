//! Configuration file (TOML). The commented template `pct-recon.toml` is
//! compiled in and serves as the built-in defaults; a user file only needs to
//! contain the keys it wants to change.

use crate::events::EventColumns;
use crate::geometry::Geometry;
use crate::hull::HullVolume;
use crate::range::RangeTable;
use crate::tracker::FiberMode;
use serde::Deserialize;
use std::path::{Path, PathBuf};

pub const DEFAULT_CONFIG: &str = include_str!("../pct-recon.toml");
pub const CONFIG_FILE_NAME: &str = "pct-recon.toml";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub input: InputCfg,
    pub geometry: GeometryCfg,
    pub range_table: RangeTableCfg,
    pub tracker: TrackerCfg,
    pub angles: AnglesCfg,
    pub selection: SelectionCfg,
    pub hull: HullCfg,
    pub radiograph: RadiographCfg,
    pub filter: FilterCfg,
    pub mlp: MlpCfg,
    pub reconstruction: ReconstructionCfg,
    pub export: ExportCfg,
    pub dicom: DicomCfg,
    pub patient: PatientCfg,
    pub study: StudyCfg,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputCfg {
    pub events: String,
    pub columns: EventColumns,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GeometryCfg {
    pub file: String,
    #[serde(flatten)]
    pub values: Geometry,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RangeTableCfg {
    pub file: String,
    pub upstream_wet_cm: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrackerCfg {
    pub fiber_position: FiberMode,
    pub spot_map_file: String,
    pub fiber_map_file: String,
    pub dither: bool,
    pub seed: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnglesCfg {
    pub degrees_per_unit: f64,
    pub start_angle_deg: f64,
    pub step_deg: f64,
    pub axis_x_cm: f64,
    pub axis_z_cm: f64,
}

impl AnglesCfg {
    /// Number of angle bins (`int(360.001 / A_step)`).
    pub fn n_bins(&self) -> usize {
        (360.001 / self.step_deg) as usize
    }

    /// Angle in degrees (0 .. 360) of an event's `t`.
    pub fn angle_of(&self, t: f64) -> f64 {
        let mut a = if self.degrees_per_unit == 0.0 {
            t
        } else {
            self.degrees_per_unit * t
        };
        a -= self.start_angle_deg;
        a -= 360.0 * (a / 360.0).trunc();
        if a < 0.0 {
            a += 360.0;
        }
        a
    }

    /// Angle bin of an angle, None outside 0 .. n_bins.
    pub fn bin_of(&self, angle: f64) -> Option<usize> {
        let b = (angle / self.step_deg).floor();
        if b >= 0.0 && b < self.n_bins() as f64 {
            Some(b as usize)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectionCfg {
    pub chi2_cut: f64,
    pub sigma_cut: f64,
    pub cut_pixel_size_cm: f64,
    pub energy_layers: bool,
    pub min_residual_range_cm: f64,
    pub max_residual_range_cm: f64,
    pub count_cut: usize,
    pub simulation: bool,
    pub fiber_wet_cm: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HullCfg {
    pub file: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RadiographCfg {
    pub pixel_size_cm: f64,
    pub pixels_x: usize,
    pub pixels_y: usize,
    pub plane_cm: Option<f64>,
    pub wepl_min: f64,
    pub wepl_max: f64,
    pub exponent: f64,
    pub axis_rows: Vec<usize>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilterCfg {
    pub field_size_x_cm: f64,
    pub field_size_y_cm: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MlpCfg {
    pub step_length_cm: f64,
    pub blocks: usize,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Storage {
    Voxels,
    Codes,
    Points,
}

/// Which voxels the solver may change (`hull` argument of `DV_Sequence`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SolveRegion {
    /// The cylinder inscribed in the x-z extent of the volume (-1).
    Cylinder,
    /// Every voxel (-2).
    All,
    /// Voxels whose hull layer is at most this (>= 0).
    HullLayer(i32),
}

impl<'de> Deserialize<'de> for SolveRegion {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<SolveRegion, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Name(String),
            Layer(i64),
        }
        match Raw::deserialize(d)? {
            Raw::Name(s) if s == "cylinder" => Ok(SolveRegion::Cylinder),
            Raw::Name(s) if s == "all" => Ok(SolveRegion::All),
            Raw::Name(s) => Err(serde::de::Error::custom(format!(
                "solve_region must be \"cylinder\", \"all\" or a hull layer number, not \"{s}\""
            ))),
            Raw::Layer(l) if l >= 0 => Ok(SolveRegion::HullLayer(l as i32)),
            Raw::Layer(-1) => Ok(SolveRegion::Cylinder),
            Raw::Layer(-2) => Ok(SolveRegion::All),
            Raw::Layer(l) => Err(serde::de::Error::custom(format!(
                "solve_region: invalid layer {l}"
            ))),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReconstructionCfg {
    pub voxel_size_cm: f64,
    pub voxels_x: usize,
    pub voxels_y: usize,
    pub voxels_z: usize,
    pub y_low_cm: Option<f64>,
    pub low_slice: Option<usize>,
    pub high_slice: Option<usize>,
    pub steps: usize,
    pub iterations: usize,
    pub fraction: f64,
    pub j_weight: bool,
    pub dp_cut: f64,
    pub storage: Storage,
    pub solve_region: SolveRegion,
    pub start_file: String,
    pub start_iteration: usize,
    pub start_from_file: bool,
}

impl ReconstructionCfg {
    pub fn y_low(&self) -> f64 {
        self.y_low_cm
            .unwrap_or(-0.5 * self.voxel_size_cm * self.voxels_y as f64)
    }
    pub fn slice_range(&self) -> (usize, usize) {
        (
            self.low_slice.unwrap_or(0),
            self.high_slice.unwrap_or(self.voxels_y.saturating_sub(1)),
        )
    }
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Projection {
    /// x vs y, summed over z (0).
    Xy,
    /// z vs y, summed over x (1).
    Zy,
    /// x vs z, summed over y (2).
    Xz,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportCfg {
    pub iteration: i64,
    pub projection: Projection,
    pub low_slice: Option<usize>,
    pub high_slice: Option<usize>,
    pub window: Vec<f64>,
    pub dev: bool,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Rescale {
    Hu,
    Rsp,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DicomCfg {
    pub rescale: Rescale,
    pub flip_x: bool,
    pub flip_y: bool,
    pub flip_z: bool,
    pub rt_image: bool,
    pub rt_image_rescale_slope_mm: f64,
    pub sad_mm: f64,
    pub sid_mm: f64,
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
        Config::parse(&text).map_err(|e| format!("config {}: {e}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Config, String> {
        let mut base: toml::Table = toml::from_str(DEFAULT_CONFIG).expect("valid default config");
        let user: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
        merge(&mut base, user);
        let cfg: Config = toml::Value::Table(base)
            .try_into()
            .map_err(|e: toml::de::Error| e.to_string())?;
        cfg.validate()?;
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

    pub fn validate(&self) -> Result<(), String> {
        let positive = |name: &str, v: f64| -> Result<(), String> {
            if v.is_nan() || v <= 0.0 {
                return Err(format!("{name} must be > 0"));
            }
            Ok(())
        };
        if self.geometry.file.is_empty() {
            self.geometry.values.validate()?;
        }
        positive("angles.step_deg", self.angles.step_deg)?;
        if self.angles.step_deg > 360.0 {
            return Err("angles.step_deg must be <= 360".into());
        }
        positive(
            "selection.cut_pixel_size_cm",
            self.selection.cut_pixel_size_cm,
        )?;
        positive("radiograph.pixel_size_cm", self.radiograph.pixel_size_cm)?;
        if self.radiograph.pixels_x == 0 || self.radiograph.pixels_y == 0 {
            return Err("radiograph.pixels_x / pixels_y must be > 0".into());
        }
        if self.radiograph.axis_rows.len() != 2
            || self.radiograph.axis_rows[0] > self.radiograph.axis_rows[1]
        {
            return Err("radiograph.axis_rows must be [first, last]".into());
        }
        positive("filter.field_size_x_cm", self.filter.field_size_x_cm)?;
        positive("filter.field_size_y_cm", self.filter.field_size_y_cm)?;
        positive("mlp.step_length_cm", self.mlp.step_length_cm)?;
        if self.mlp.blocks == 0 {
            return Err("mlp.blocks must be >= 1".into());
        }
        let r = &self.reconstruction;
        positive("reconstruction.voxel_size_cm", r.voxel_size_cm)?;
        if r.voxels_x == 0 || r.voxels_y == 0 || r.voxels_z == 0 {
            return Err("reconstruction.voxels_* must be > 0".into());
        }
        if r.steps == 0 {
            return Err("reconstruction.steps must be >= 1".into());
        }
        if !(r.fraction > 0.0 && r.fraction <= 1.0) {
            return Err("reconstruction.fraction must be in (0, 1]".into());
        }
        let (lo, hi) = r.slice_range();
        if lo > hi || hi >= r.voxels_y {
            return Err(
                "reconstruction.low_slice / high_slice must lie within the y slices".into(),
            );
        }
        if (r.start_from_file || r.dp_cut > 0.0) && r.start_file.is_empty() {
            return Err("reconstruction.start_from_file / dp_cut need start_file".into());
        }
        if matches!(r.solve_region, SolveRegion::HullLayer(_)) && self.hull.file.is_empty() {
            return Err("reconstruction.solve_region = <layer> needs hull.file".into());
        }
        if !matches!(self.export.window.len(), 0 | 2) {
            return Err("export.window must be [] or [min, max]".into());
        }
        if self.export.iteration < -1 {
            return Err("export.iteration must be >= -1".into());
        }
        positive(
            "dicom.rt_image_rescale_slope_mm",
            self.dicom.rt_image_rescale_slope_mm,
        )?;
        positive("dicom.sad_mm", self.dicom.sad_mm)?;
        positive("dicom.sid_mm", self.dicom.sid_mm)?;
        for (name, uid) in [
            ("study.study_instance_uid", &self.study.study_instance_uid),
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

pub fn is_valid_uid(uid: &str) -> bool {
    uid.len() <= 64
        && !uid.is_empty()
        && uid.split('.').all(|c| {
            !c.is_empty()
                && c.bytes().all(|b| b.is_ascii_digit())
                && (c == "0" || !c.starts_with('0'))
        })
}

/// What every stage needs: the configuration and the resources it names.
pub struct Context {
    pub cfg: Config,
    pub geometry: Geometry,
    pub range: RangeTable,
    pub hull: Option<HullVolume>,
}

/// A path named in the configuration: absolute as is, otherwise relative to
/// the working directory when it exists there, else to `base` (the folder of
/// the configuration file).
pub fn resolve(base: &Path, p: &str) -> PathBuf {
    let path = Path::new(p);
    if path.is_absolute() || path.exists() {
        path.to_path_buf()
    } else {
        base.join(path)
    }
}

impl Context {
    /// Load the geometry file, range table and hull named by the configuration
    /// (relative paths are taken from the working directory, then from
    /// `base`, the configuration file's folder).
    pub fn new(cfg: Config, base: &Path) -> Result<Context, String> {
        let resolve = |p: &str| resolve(base, p);
        let geometry = if cfg.geometry.file.is_empty() {
            cfg.geometry.values
        } else {
            let g = Geometry::from_legacy_file(&resolve(&cfg.geometry.file))?;
            g.validate()
                .map_err(|e| format!("{}: {e}", cfg.geometry.file))?;
            g
        };
        let range = if cfg.range_table.file.is_empty() {
            RangeTable::water()
        } else {
            RangeTable::load(&resolve(&cfg.range_table.file))?
        };
        let hull = if cfg.hull.file.is_empty() {
            None
        } else {
            Some(HullVolume::read(&resolve(&cfg.hull.file))?)
        };
        Ok(Context {
            cfg,
            geometry,
            range,
            hull,
        })
    }

    /// Beam energy after the upstream material (`R_to_K(K_to_R(E0) - wet)`).
    pub fn entry_energy(&self, e0: f64) -> f64 {
        self.range
            .r_to_k(self.range.k_to_r(e0) - self.cfg.range_table.upstream_wet_cm)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_defaults_parse_and_validate() {
        let cfg = Config::default_config();
        cfg.validate().unwrap();
        assert_eq!(cfg.tracker.fiber_position, FiberMode::Nominal);
        assert_eq!(cfg.reconstruction.solve_region, SolveRegion::Cylinder);
        assert_eq!(cfg.reconstruction.y_low(), -6.0);
        assert_eq!(cfg.reconstruction.slice_range(), (0, 119));
        assert_eq!(cfg.angles.n_bins(), 36);
        assert_eq!(cfg.export.projection, Projection::Xy);
        assert_eq!(cfg.dicom.rescale, Rescale::Hu);
    }

    #[test]
    fn a_partial_file_overrides_only_its_keys() {
        let cfg = Config::parse(
            "[reconstruction]\nvoxels_y = 60\nsolve_region = 3\n[hull]\nfile = \"h.bin\"\n",
        )
        .unwrap();
        assert_eq!(cfg.reconstruction.voxels_y, 60);
        assert_eq!(cfg.reconstruction.y_low(), -3.0);
        assert_eq!(cfg.reconstruction.solve_region, SolveRegion::HullLayer(3));
        assert_eq!(cfg.reconstruction.voxels_x, 120);
        let cfg = Config::parse(
            "[reconstruction]\nsolve_region = \"all\"\ny_low_cm = -2.5\nhigh_slice = 10\n",
        )
        .unwrap();
        assert_eq!(cfg.reconstruction.solve_region, SolveRegion::All);
        assert_eq!(cfg.reconstruction.y_low(), -2.5);
        assert_eq!(cfg.reconstruction.slice_range(), (0, 10));
    }

    #[test]
    fn errors_are_reported() {
        assert!(
            Config::parse("[reconstruction]\nsolve_region = 2\n")
                .unwrap_err()
                .contains("hull.file")
        );
        assert!(
            Config::parse("[radiograph]\npixel_size = 1\n")
                .unwrap_err()
                .contains("unknown field")
        );
        assert!(
            Config::parse("[angles]\nstep_deg = 0\n")
                .unwrap_err()
                .contains("step_deg")
        );
        assert!(
            Config::parse("[study]\nstudy_instance_uid = \"1.02\"\n")
                .unwrap_err()
                .contains("UID")
        );
    }

    #[test]
    fn angles_wrap_and_bin() {
        let a = Config::default_config().angles;
        assert_eq!(a.angle_of(0.0), 0.0);
        assert_eq!(a.angle_of(3.0), 30.0);
        assert_eq!(a.angle_of(36.0), 0.0);
        assert_eq!(a.angle_of(-1.0), 350.0);
        assert_eq!(a.bin_of(359.9), Some(35));
        assert_eq!(a.bin_of(360.0), None);
        let b = AnglesCfg {
            degrees_per_unit: 0.0,
            start_angle_deg: 90.0,
            step_deg: 2.0,
            axis_x_cm: 0.0,
            axis_z_cm: 0.0,
        };
        assert_eq!(b.n_bins(), 180);
        assert_eq!(b.angle_of(100.0), 10.0);
        assert_eq!(b.angle_of(10.0), 280.0);
    }

    #[test]
    fn the_context_applies_the_upstream_wet() {
        let cfg = Config::default_config();
        let ctx = Context::new(cfg, Path::new(".")).unwrap();
        let e = ctx.entry_energy(200.0);
        assert!(e < 200.0 && e > 197.0, "{e}");
        assert!(ctx.hull.is_none());
    }
}
