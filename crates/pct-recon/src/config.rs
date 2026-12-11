//! Configuration file: Markdown with the values in tables
//! (`rds_pct_core::config::parse_markdown`). The template `pct-recon.md` is
//! compiled in and serves as the built-in defaults; a user file only needs
//! to contain the keys it wants to change.

use rds_pct_core::config::{Format, finite};
pub use rds_pct_core::config::{PatientCfg, StudyCfg};
use rds_pct_core::ctimage::{self, Axis, Direction, Layout, Scale};
pub use rds_pct_core::cuts::CutsCfg;
use rds_pct_core::physics;
pub use rds_pct_core::tracker::{BeamCfg, InputCfg, TrackerCfg, Turn};
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// The default configuration, a Markdown document (also written by
/// `--init-config`).
pub const DEFAULT_CONFIG: &str = include_str!("../pct-recon.md");
pub const CONFIG_FILE_NAME: &str = "pct-recon.md";
/// Where a configuration is looked for, in this order, in the working
/// directory and then next to the executable.
const CONFIG_LOCATIONS: [&str; 2] = ["pct-recon.md", "config/pct-recon.md"];

/// Smallest angle step: 36000 projections of a turn, which also keeps the
/// number of a projection within 16 bits.
const MIN_STEP_DEG: f64 = 0.01;
/// Most cut cells of one projection.
const MAX_CUT_CELLS: u64 = 1 << 26;
/// Most voxels: 2^28, a GiB per volume in single precision.
const MAX_VOXELS: u64 = 1 << 28;
/// Most voxels along one axis: the side of a DICOM image.
const MAX_VOXELS_PER_AXIS: u32 = 65535;
/// The shortest MLP step: anything finer is a typo, and would give tens of
/// thousands of points per particle.
const MIN_STEP_CM: f64 = 0.01;
/// Most blocks and directions; more is a typo.
const MAX_BLOCKS: u32 = 1024;
const MAX_STEPS: u32 = 64;
const MAX_ITERATIONS: u32 = 1000;
const MAX_TV_STEPS: u32 = 1000;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub input: InputCfg,
    pub tracker: TrackerCfg,
    pub beam: BeamCfg,
    pub angles: AnglesCfg,
    pub filter: FilterCfg,
    pub cuts: CutsCfg,
    pub mlp: MlpCfg,
    pub reconstruction: ReconstructionCfg,
    pub output: OutputCfg,
    pub volume: VolumeCfg,
    pub patient: PatientCfg,
    pub study: StudyCfg,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnglesCfg {
    pub step_deg: f64,
    /// The macro's `aV`; its 0 ("the time is the angle") is 1 here.
    pub deg_per_time: f64,
    pub start_deg: f64,
    pub axis_x_cm: f64,
    pub axis_z_cm: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilterCfg {
    pub field_size_cm: [f64; 2],
    pub simulation: bool,
    pub fiber_wet_cm: f64,
    pub dither: bool,
    pub dither_seed: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MlpCfg {
    pub step_cm: f64,
    pub blocks: u32,
}

/// Which voxels the solver changes.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Region {
    /// The cylinder about the y axis that fits into the grid (`hull = -1`).
    Cylinder,
    /// Every voxel (`hull = -2`).
    All,
}

/// How the RSP is solved for.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Algorithm {
    /// `DV_Sequence.C` / `DV_Optimize.C`, as the macros ([`crate::solver`]).
    Dv,
    /// OS-SART, RSP >= 0, total-variation superiorization ([`crate::sart`]).
    Sart,
}

/// Where the projections are computed.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Device {
    /// The graphics card; the processors when there is none.
    Gpu,
    Cpu,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReconstructionCfg {
    pub voxels: [u32; 3],
    pub voxel_size_cm: f64,
    pub centre_y_cm: f64,
    pub algorithm: Algorithm,
    pub iterations: u32,
    pub steps: u32,
    pub weight_along_track: bool,
    pub subsets: u32,
    pub relaxation: f64,
    pub non_negative: bool,
    pub tv_steps: u32,
    pub tv_weight: f64,
    pub region: Region,
    pub report_slices: Vec<u32>,
    pub device: Device,
    /// 0: all processors but two.
    pub threads: u32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputCfg {
    pub every_step: bool,
}

/// The CT series: the keys of the `[volume]` section of prad-rti-gen that
/// are about the output.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VolumeCfg {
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

impl VolumeCfg {
    pub fn layout(&self) -> Layout {
        Layout {
            slice_axis: self.slice_axis,
            patient_axes: self.patient_axes,
        }
    }
}

impl AnglesCfg {
    pub fn turn(&self) -> Turn {
        Turn {
            step_deg: self.step_deg,
            deg_per_time: self.deg_per_time,
            start_deg: self.start_deg,
        }
    }
}

impl Config {
    /// Built-in defaults.
    pub fn default_config() -> Config {
        rds_pct_core::config::built_in(DEFAULT_CONFIG, Format::Markdown)
    }

    /// Load a config file and overlay it on the built-in defaults. The
    /// command line may still change it: [`Config::validate`] comes after.
    pub fn load(path: &Path) -> Result<Config, String> {
        rds_pct_core::config::load(DEFAULT_CONFIG, Format::Markdown, path)
    }

    /// Find the config file to use when none is given on the command line.
    pub fn locate() -> Option<PathBuf> {
        rds_pct_core::config::locate(&CONFIG_LOCATIONS)
    }

    /// Apply `tracker.geometry_file`, which is relative to `base`, the
    /// folder of the configuration file. Returns the file that was read.
    pub fn apply_geometry_file(&mut self, base: &Path) -> Result<Option<PathBuf>, String> {
        if self.tracker.geometry_file.is_empty() {
            return Ok(None);
        }
        let path = base.join(&self.tracker.geometry_file);
        self.tracker = self
            .tracker
            .with_geometry_file(&path)
            .map_err(|e| format!("tracker.geometry_file: {e}"))?;
        Ok(Some(path))
    }

    /// Everything a reconstruction relies on, checked once: TOML accepts
    /// `nan` and `inf`, and a grid or a geometry that does not work would
    /// not fail - it would give a volume.
    pub fn validate(&self) -> Result<(), String> {
        self.input.validate()?;
        self.tracker.validate()?;
        self.beam.validate()?;

        let a = &self.angles;
        if !a.step_deg.is_finite() || !(MIN_STEP_DEG..=360.0).contains(&a.step_deg) {
            return Err(format!(
                "angles.step_deg must be {MIN_STEP_DEG} to 360 degrees"
            ));
        }
        if !a.deg_per_time.is_finite() || a.deg_per_time == 0.0 {
            return Err(
                "angles.deg_per_time must be a number other than 0 (1: the time column holds \
                 the angle in degrees)"
                    .into(),
            );
        }
        finite("angles.start_deg", &[a.start_deg])?;
        finite("angles.axis_x_cm", &[a.axis_x_cm])?;
        finite("angles.axis_z_cm", &[a.axis_z_cm])?;

        let f = &self.filter;
        finite("filter.field_size_cm", &f.field_size_cm)?;
        if f.field_size_cm.iter().any(|v| *v <= 0.0) {
            return Err("filter.field_size_cm must be > 0 in x and y".into());
        }
        if !f.fiber_wet_cm.is_finite() || f.fiber_wet_cm < 0.0 {
            return Err("filter.fiber_wet_cm must be 0 or more".into());
        }

        self.cuts.validate()?;
        let (nx, ny) = self.cut_cells();
        if nx.saturating_mul(ny) > MAX_CUT_CELLS {
            return Err(format!(
                "cuts.cell_size_cm is too small for filter.field_size_cm: more than \
                 {MAX_CUT_CELLS} cells"
            ));
        }

        let m = &self.mlp;
        if !m.step_cm.is_finite() || m.step_cm < MIN_STEP_CM {
            return Err(format!("mlp.step_cm must be at least {MIN_STEP_CM}"));
        }
        if !(1..=MAX_BLOCKS).contains(&m.blocks) {
            return Err(format!("mlp.blocks must be 1 to {MAX_BLOCKS}"));
        }

        let r = &self.reconstruction;
        if r.voxels
            .iter()
            .any(|n| !(1..=MAX_VOXELS_PER_AXIS).contains(n))
        {
            return Err(format!(
                "reconstruction.voxels must be 1 to {MAX_VOXELS_PER_AXIS} along each axis"
            ));
        }
        if r.voxels.iter().map(|n| u64::from(*n)).product::<u64>() > MAX_VOXELS {
            return Err(format!(
                "reconstruction.voxels: more than {MAX_VOXELS} voxels"
            ));
        }
        if !r.voxel_size_cm.is_finite() || r.voxel_size_cm <= 0.0 {
            return Err("reconstruction.voxel_size_cm must be > 0".into());
        }
        finite("reconstruction.centre_y_cm", &[r.centre_y_cm])?;
        if !(1..=MAX_STEPS).contains(&r.steps) {
            return Err(format!("reconstruction.steps must be 1 to {MAX_STEPS}"));
        }
        if !(1..=MAX_ITERATIONS).contains(&r.iterations) {
            return Err(format!(
                "reconstruction.iterations must be 1 to {MAX_ITERATIONS}"
            ));
        }
        let bins = self.angles.turn().bins();
        if !(1..=bins).contains(&(r.subsets as usize)) {
            return Err(format!(
                "reconstruction.subsets must be 1 to {bins} (the projections of a turn)"
            ));
        }
        if !(r.relaxation > 0.0 && r.relaxation <= 2.0) {
            return Err("reconstruction.relaxation must be above 0 and at most 2".into());
        }
        if r.tv_steps > MAX_TV_STEPS {
            return Err(format!(
                "reconstruction.tv_steps must be 0 to {MAX_TV_STEPS}"
            ));
        }
        if !(r.tv_weight.is_finite() && r.tv_weight >= 0.0) {
            return Err("reconstruction.tv_weight must be 0 or more".into());
        }
        match r.report_slices[..] {
            [] => {}
            [first, last] if first <= last && last < r.voxels[1] => {}
            _ => {
                return Err(format!(
                    "reconstruction.report_slices must be [] or [first, last] with first <= last \
                     < {} (reconstruction.voxels in y)",
                    r.voxels[1]
                ));
            }
        }
        // The points of the paths are kept as 16-bit numbers; the grid has
        // to fit into what they can hold (`tracks::MAX_REACH_CM`).
        let (low, high) = self.box_cm();
        let reach = low.iter().chain(&high).fold(0.0f64, |m, v| m.max(v.abs()));
        if reach > crate::tracks::MAX_REACH_CM {
            return Err(format!(
                "the voxel grid reaches {reach:.1} cm from the rotation axis; at most {} cm \
                 can be reconstructed",
                crate::tracks::MAX_REACH_CM
            ));
        }

        let v = &self.volume;
        ctimage::check_slice_thickness(v.slice_thickness_mm)
            .map_err(|e| format!("volume.slice_thickness_mm {e}"))?;
        if !v.rescale_slope.is_finite() || v.rescale_slope <= 0.0 {
            return Err("volume.rescale_slope must be > 0".into());
        }
        ctimage::HuCurve::new(&v.hu_to_rsp).map_err(|e| format!("volume.hu_to_rsp {e}"))?;
        finite("volume.window", &v.window)?;
        if !matches!(v.window.len(), 0 | 2) {
            return Err("volume.window must be [] or [centre, width]".into());
        }
        ctimage::check_patient_axes(&v.patient_axes)
            .map_err(|e| format!("volume.patient_axes {e}"))?;

        self.study.validate()
    }

    /// Number of cut cells across and down the field, as `Filter.C` counts
    /// them: as many as cover it.
    pub fn cut_cells(&self) -> (u64, u64) {
        let n = |size: f64| {
            // The tiny allowance keeps a field that is a multiple of the
            // cell, such as 30 cm in cells of 0.15 cm, from gaining a cell
            // through the last binary digit.
            ((size / self.cuts.cell_size_cm) - 1e-9).ceil().max(1.0) as u64
        };
        let [x, y] = self.filter.field_size_cm;
        (n(x), n(y))
    }

    /// The cells of the cuts.
    pub fn cut_grid(&self) -> rds_pct_core::cuts::CutGrid {
        let (nx, ny) = self.cut_cells();
        rds_pct_core::cuts::CutGrid::new(nx, ny, self.cuts.cell_size_cm)
    }

    /// What the path calculation needs: the image plane and the middle of
    /// the slab are the rotation axis, as in `Filter.C`.
    pub fn setup(&self) -> physics::Setup {
        let z = self.angles.axis_z_cm;
        rds_pct_core::tracker::setup(&self.tracker, &self.beam, z, z)
    }

    /// Lower and upper corner of the voxel grid, cm, in the frame of the
    /// object (rotation axis at x = z = 0).
    pub fn box_cm(&self) -> ([f64; 3], [f64; 3]) {
        let r = &self.reconstruction;
        let size = r.voxels.map(|n| f64::from(n) * r.voxel_size_cm);
        let low = [
            -0.5 * size[0],
            r.centre_y_cm - 0.5 * size[1],
            -0.5 * size[2],
        ];
        (low, [low[0] + size[0], low[1] + size[1], low[2] + size[2]])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str, text: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pct-recon-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, text).unwrap();
        p
    }

    fn load(name: &str, text: &str) -> Result<Config, String> {
        Config::load(&temp(name, text)).and_then(|c| c.validate().map(|()| c))
    }

    #[test]
    fn the_built_in_defaults_parse_and_validate() {
        let cfg = Config::default_config();
        cfg.validate().unwrap();
        let r = &cfg.reconstruction;
        assert_eq!(r.voxels, [120, 120, 120]);
        // OS-SART with its constraints; the DV sequence keeps its steps.
        assert_eq!(
            (r.algorithm, r.iterations, r.steps),
            (Algorithm::Sart, 16, 5)
        );
        assert_eq!((r.subsets, r.relaxation), (12, 1.0));
        assert!(r.non_negative);
        assert_eq!((r.tv_steps, r.tv_weight), (10, 0.05));
        assert_eq!(cfg.reconstruction.device, Device::Gpu);
        assert_eq!(cfg.reconstruction.region, Region::Cylinder);
        assert_eq!(cfg.mlp.blocks, 8);
        assert!(!cfg.filter.simulation);
        assert!(cfg.output.every_step);
        // Hounsfield units, as a CT viewer takes every CT; water near 0 HU.
        assert_eq!(cfg.volume.output, Scale::Hu);
        let curve = ctimage::HuCurve::new(&cfg.volume.hu_to_rsp).unwrap();
        assert!(curve.hu(1.0).abs() < 5.0, "water {} HU", curve.hu(1.0));
        assert!(cfg.tracker.geometry_file.is_empty());
        // 12 cm in cells of 0.15 cm: 80 cells, as Filter.C counts them.
        assert_eq!(cfg.cut_cells(), (80, 80));
    }

    #[test]
    fn a_field_that_is_not_a_multiple_of_the_cell_gets_one_cell_more() {
        let mut cfg = Config::default_config();
        cfg.filter.field_size_cm = [30.0, 12.1];
        assert_eq!(cfg.cut_cells(), (200, 81));
    }

    #[test]
    fn the_grid_is_centred_on_the_axis_and_on_centre_y() {
        let mut cfg = Config::default_config();
        cfg.reconstruction.voxels = [150, 100, 50];
        cfg.reconstruction.voxel_size_cm = 0.2;
        cfg.reconstruction.centre_y_cm = 2.0;
        let (low, high) = cfg.box_cm();
        assert_eq!(low, [-15.0, -8.0, -5.0]);
        assert_eq!(high, [15.0, 12.0, 5.0]);
    }

    #[test]
    fn a_partial_file_overrides_only_its_keys() {
        let cfg = load(
            "partial.md",
            "# Mine\n\n## [reconstruction]\n\n| key | value |\n|---|---|\n\
             | `voxels` | [150, 150, 150] |\n| `device` | \"cpu\" |\n",
        )
        .unwrap();
        assert_eq!(cfg.reconstruction.voxels, [150, 150, 150]);
        assert_eq!(cfg.reconstruction.device, Device::Cpu);
        assert_eq!(cfg.reconstruction.voxel_size_cm, 0.1);
        assert_eq!(cfg.mlp.step_cm, 1.0);
    }

    #[test]
    fn unknown_keys_are_errors() {
        let err = load(
            "typo.md",
            "## [reconstruction]\n\n| key | value |\n|---|---|\n| nSteps | 5 |\n",
        )
        .unwrap_err();
        assert!(err.contains("unknown field"), "{err}");
    }

    #[test]
    fn numbers_that_cannot_work_are_rejected_by_name() {
        for (text, expected) in [
            (
                "## [angles]\n\n| key | value |\n|---|---|\n| step_deg | 0.0 |\n",
                "angles.step_deg",
            ),
            (
                "## [angles]\n\n| key | value |\n|---|---|\n| deg_per_time | 0.0 |\n",
                "angles.deg_per_time",
            ),
            (
                "## [angles]\n\n| key | value |\n|---|---|\n| axis_x_cm | nan |\n",
                "angles.axis_x_cm",
            ),
            (
                "## [filter]\n\n| key | value |\n|---|---|\n| field_size_cm | [0.0, 12.0] |\n",
                "filter.field_size_cm",
            ),
            (
                "## [mlp]\n\n| key | value |\n|---|---|\n| step_cm | 0.0 |\n",
                "mlp.step_cm",
            ),
            (
                "## [mlp]\n\n| key | value |\n|---|---|\n| blocks | 0 |\n",
                "mlp.blocks",
            ),
            (
                "## [reconstruction]\n\n| key | value |\n|---|---|\n| voxels | [0, 10, 10] |\n",
                "reconstruction.voxels",
            ),
            (
                "## [reconstruction]\n\n| key | value |\n|---|---|\n| voxel_size_cm | inf |\n",
                "reconstruction.voxel_size_cm",
            ),
            (
                "## [reconstruction]\n\n| key | value |\n|---|---|\n| steps | 0 |\n",
                "reconstruction.steps",
            ),
            (
                "## [reconstruction]\n\n| key | value |\n|---|---|\n| iterations | 0 |\n",
                "reconstruction.iterations",
            ),
            (
                "## [reconstruction]\n\n| key | value |\n|---|---|\n| report_slices | [10, 120] |\n",
                "reconstruction.report_slices",
            ),
            (
                "## [reconstruction]\n\n| key | value |\n|---|---|\n| voxels | [400, 120, 120] |\n| voxel_size_cm | 0.2 |\n",
                "reaches 40.0 cm",
            ),
            (
                "## [volume]\n\n| key | value |\n|---|---|\n| patient_axes | [\"L\", \"R\", \"S\"] |\n",
                "volume.patient_axes",
            ),
            (
                "## [volume]\n\n| key | value |\n|---|---|\n| hu_to_rsp | [[0.0, 1.0], [0.0, 1.1]] |\n",
                "volume.hu_to_rsp must rise",
            ),
            (
                "## [cuts]\n\n| key | value |\n|---|---|\n| sigma | -1.0 |\n",
                "cuts.sigma",
            ),
        ] {
            let err = load("bad.md", text).unwrap_err();
            assert!(err.contains(expected), "{expected}: {err}");
        }
    }

    #[test]
    fn the_setup_puts_plane_and_slab_on_the_rotation_axis() {
        let mut cfg = Config::default_config();
        cfg.angles.axis_z_cm = 1.5;
        let s = cfg.setup();
        assert_eq!((s.plane, s.object_centre), (1.5, 1.5));
        assert_eq!((s.upstream_zx, s.upstream_zy), (-28.6, -29.4));
    }
}
