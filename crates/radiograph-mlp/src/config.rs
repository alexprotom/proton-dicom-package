//! Configuration file (TOML). The commented template `radiograph-mlp.toml`
//! is compiled in and serves as the built-in defaults; a user file only
//! needs to contain the keys it wants to change.

use crate::physics;
use pdp_core::config::finite;
pub use pdp_core::config::{PatientCfg, RtGeometryCfg, StudyCfg, Unit};
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// The commented default configuration (also written by `--init-config`).
pub const DEFAULT_CONFIG: &str = include_str!("../radiograph-mlp.toml");
pub const CONFIG_FILE_NAME: &str = "radiograph-mlp.toml";

/// Largest image and largest grid of cut cells that are allocated: 2^26
/// pixels (8192 x 8192). Both come from numbers in a file.
pub const MAX_CELLS: u64 = 1 << 26;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub input: InputCfg,
    pub tracker: TrackerCfg,
    pub beam: BeamCfg,
    pub reconstruction: ReconstructionCfg,
    pub cuts: CutsCfg,
    pub image: ImageCfg,
    pub png: PngCfg,
    pub geometry: RtGeometryCfg,
    pub patient: PatientCfg,
    pub study: StudyCfg,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputCfg {
    pub ntuple: String,
    pub energy_column: String,
    pub upstream_x_column: String,
    pub upstream_y_column: String,
    pub downstream_x_column: String,
    pub downstream_y_column: String,
    pub wepl_column: String,
    pub chi2_column: String,
    pub time_column: String,
}

/// Beam source and trackers: the content of the macros' `Geometry.txt`.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TrackerCfg {
    pub source_distance_x_cm: f64,
    pub source_distance_y_cm: f64,
    pub upstream_z_cm: f64,
    pub downstream_z_cm: f64,
    pub upstream_xy_gap_cm: f64,
    pub downstream_xy_gap_cm: f64,
    pub upstream_offset_cm: [f64; 2],
    pub downstream_offset_cm: [f64; 2],
    pub fiber_width_cm: f64,
    pub channels: u32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BeamCfg {
    pub rest_energy_mev: f64,
    pub upstream_range_loss_cm: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReconstructionCfg {
    pub columns: u32,
    pub rows: u32,
    pub pixel_size_cm: f64,
    pub plane_cm: f64,
    pub object_centre_cm: f64,
    pub time: Vec<f64>,
    pub dither: bool,
    pub dither_seed: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CutsCfg {
    pub chi2_max: f64,
    pub wepl_range_cm: Vec<f64>,
    pub sigma: f64,
    pub cell_size_cm: f64,
    pub energy_layers: bool,
    pub min_residual_range_cm: f64,
    pub max_residual_range_cm: f64,
    pub min_events: u32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageCfg {
    pub output_unit: Unit,
    pub rescale_slope: f64,
    pub rescale_type: String,
    pub empty_value_cm: f64,
    pub y_axis_up: bool,
    pub x_axis_right: bool,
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
pub struct PngCfg {
    pub title: String,
    pub colorbar_label: String,
    pub window_cm: Vec<f64>,
    pub scale: u32,
    pub fill_holes: bool,
}

impl Config {
    /// Built-in defaults.
    pub fn default_config() -> Config {
        pdp_core::config::built_in(DEFAULT_CONFIG)
    }

    /// Load a config file and overlay it on the built-in defaults. The
    /// command line may still change it: [`Config::validate`] comes after.
    pub fn load(path: &Path) -> Result<Config, String> {
        pdp_core::config::load(DEFAULT_CONFIG, path)
    }

    /// Find the config file to use when none is given on the command line.
    pub fn locate() -> Option<PathBuf> {
        pdp_core::config::locate(CONFIG_FILE_NAME)
    }

    /// Everything a reconstruction relies on, checked once: TOML accepts
    /// `nan` and `inf`, and a geometry that divides by zero would not fail -
    /// it would put the particles somewhere.
    pub fn validate(&self) -> Result<(), String> {
        let i = &self.input;
        for (name, value) in [
            ("input.ntuple", &i.ntuple),
            ("input.energy_column", &i.energy_column),
            ("input.upstream_x_column", &i.upstream_x_column),
            ("input.upstream_y_column", &i.upstream_y_column),
            ("input.downstream_x_column", &i.downstream_x_column),
            ("input.downstream_y_column", &i.downstream_y_column),
            ("input.wepl_column", &i.wepl_column),
            ("input.chi2_column", &i.chi2_column),
            ("input.time_column", &i.time_column),
        ] {
            if value.is_empty() {
                return Err(format!("{name} must not be empty"));
            }
        }
        self.tracker.validate()?;

        let b = &self.beam;
        if !b.rest_energy_mev.is_finite() || b.rest_energy_mev <= 0.0 {
            return Err("beam.rest_energy_mev must be > 0".into());
        }
        if !b.upstream_range_loss_cm.is_finite() || b.upstream_range_loss_cm < 0.0 {
            return Err("beam.upstream_range_loss_cm must be 0 or more".into());
        }

        let r = &self.reconstruction;
        if !(1..=65535).contains(&r.columns) || !(1..=65535).contains(&r.rows) {
            return Err(
                "reconstruction.columns and reconstruction.rows must be 1..65535, \
                 the most a DICOM image has"
                    .into(),
            );
        }
        if u64::from(r.columns) * u64::from(r.rows) > MAX_CELLS {
            return Err(format!(
                "reconstruction.columns x reconstruction.rows is more than {MAX_CELLS} pixels"
            ));
        }
        if !r.pixel_size_cm.is_finite() || r.pixel_size_cm <= 0.0 {
            return Err("reconstruction.pixel_size_cm must be > 0".into());
        }
        finite("reconstruction.plane_cm", &[r.plane_cm])?;
        finite("reconstruction.object_centre_cm", &[r.object_centre_cm])?;
        finite("reconstruction.time", &r.time)?;

        let c = &self.cuts;
        finite("cuts.chi2_max", &[c.chi2_max])?;
        finite("cuts.wepl_range_cm", &c.wepl_range_cm)?;
        match c.wepl_range_cm[..] {
            [] => {}
            [low, high] if low < high => {}
            _ => return Err("cuts.wepl_range_cm must be [] or [low, high] with low < high".into()),
        }
        if !c.sigma.is_finite() || c.sigma < 0.0 {
            return Err("cuts.sigma must be 0 (no cut) or more".into());
        }
        if !c.cell_size_cm.is_finite() || c.cell_size_cm <= 0.0 {
            return Err("cuts.cell_size_cm must be > 0".into());
        }
        let (nx, ny) = self.cut_cells();
        if nx.saturating_mul(ny) > MAX_CELLS {
            return Err(format!(
                "cuts.cell_size_cm is too small for this image: more than {MAX_CELLS} cells"
            ));
        }
        if !c.min_residual_range_cm.is_finite()
            || !c.max_residual_range_cm.is_finite()
            || c.min_residual_range_cm < 0.0
            || c.max_residual_range_cm < c.min_residual_range_cm
        {
            return Err(
                "cuts.min_residual_range_cm must be 0 or more and not above \
                 cuts.max_residual_range_cm"
                    .into(),
            );
        }

        let im = &self.image;
        pdp_core::rtimage::validate(
            im.rescale_slope,
            &im.rt_image_position_mm,
            &im.window,
            &im.image_type,
        )?;
        finite("image.empty_value_cm", &[im.empty_value_cm])?;

        let p = &self.png;
        finite("png.window_cm", &p.window_cm)?;
        match p.window_cm[..] {
            [] => {}
            [low, high] if low < high => {}
            _ => return Err("png.window_cm must be [] or [low, high] with low < high".into()),
        }
        if p.scale > 64 {
            return Err("png.scale must be 0 (automatic) to 64".into());
        }

        self.geometry.validate()?;
        self.study.validate()
    }

    /// Half the width and half the height of the image, cm.
    pub fn half_size(&self) -> (f64, f64) {
        let r = &self.reconstruction;
        (
            0.5 * f64::from(r.columns) * r.pixel_size_cm,
            0.5 * f64::from(r.rows) * r.pixel_size_cm,
        )
    }

    /// Number of whole cut cells across and down the image, as
    /// `Radiograph_MLP.C` counts them. (The tiny allowance keeps a size
    /// that is a multiple of the cell, such as 20 cm in cells of 0.1 cm,
    /// from losing a cell to the last binary digit.)
    pub fn cut_cells(&self) -> (u64, u64) {
        let (hx, hy) = self.half_size();
        let n = |half: f64| {
            ((2.0 * half / self.cuts.cell_size_cm) + 1e-9)
                .floor()
                .max(0.0) as u64
        };
        (n(hx), n(hy))
    }

    /// What the path calculation needs of the configuration.
    pub fn setup(&self) -> physics::Setup {
        let t = &self.tracker;
        physics::Setup {
            source_x: t.source_distance_x_cm,
            source_y: t.source_distance_y_cm,
            upstream_zx: t.upstream_z_cm - 0.5 * t.upstream_xy_gap_cm,
            upstream_zy: t.upstream_z_cm + 0.5 * t.upstream_xy_gap_cm,
            downstream_zx: t.downstream_z_cm - 0.5 * t.downstream_xy_gap_cm,
            downstream_zy: t.downstream_z_cm + 0.5 * t.downstream_xy_gap_cm,
            rest_energy: self.beam.rest_energy_mev,
            plane: self.reconstruction.plane_cm,
            object_centre: self.reconstruction.object_centre_cm,
        }
    }
}

impl TrackerCfg {
    fn validate(&self) -> Result<(), String> {
        let numbers: [(&str, &[f64]); 9] = [
            ("tracker.source_distance_x_cm", &[self.source_distance_x_cm]),
            ("tracker.source_distance_y_cm", &[self.source_distance_y_cm]),
            ("tracker.upstream_z_cm", &[self.upstream_z_cm]),
            ("tracker.downstream_z_cm", &[self.downstream_z_cm]),
            ("tracker.upstream_xy_gap_cm", &[self.upstream_xy_gap_cm]),
            ("tracker.downstream_xy_gap_cm", &[self.downstream_xy_gap_cm]),
            ("tracker.upstream_offset_cm", &self.upstream_offset_cm),
            ("tracker.downstream_offset_cm", &self.downstream_offset_cm),
            ("tracker.fiber_width_cm", &[self.fiber_width_cm]),
        ];
        for (name, values) in numbers {
            finite(name, values)?;
        }
        if self.fiber_width_cm <= 0.0 {
            return Err("tracker.fiber_width_cm must be > 0".into());
        }
        if self.channels == 0 {
            return Err("tracker.channels must be at least 1".into());
        }
        // The order along the beam: source, upstream tracker, downstream
        // tracker - for the x layers and for the y layers. Anything else
        // divides by zero or turns a direction around.
        let half_u = 0.5 * self.upstream_xy_gap_cm.abs();
        let half_d = 0.5 * self.downstream_xy_gap_cm.abs();
        let nearest_source = self.source_distance_x_cm.min(self.source_distance_y_cm);
        if nearest_source + self.upstream_z_cm - half_u <= 0.0 {
            return Err(
                "tracker: the upstream tracker (upstream_z_cm) must be downstream of the \
                 beam source (source_distance_x_cm, source_distance_y_cm before the isocentre)"
                    .into(),
            );
        }
        if self.downstream_z_cm - half_d <= self.upstream_z_cm + half_u {
            return Err(
                "tracker.downstream_z_cm must be larger than tracker.upstream_z_cm, by more \
                 than the gaps between the x and y layers"
                    .into(),
            );
        }
        Ok(())
    }

    /// Position of the middle of a channel, before the offset of its tracker.
    pub fn channel_position(&self, channel: f64) -> f64 {
        (channel - 0.5 * (f64::from(self.channels) - 1.0)) * 0.5 * self.fiber_width_cm
    }

    /// Read a `Geometry.txt` of the reconstruction macros: eleven lines of
    /// `value unit`, multiplied, in the order of `Get_Geometry.C`. The
    /// number of channels is not in that file and stays as it is.
    pub fn with_geometry_txt(&self, path: &Path) -> Result<TrackerCfg, String> {
        const NAMES: [&str; 11] = [
            "source distance x",
            "source distance y",
            "upstream tracker z",
            "downstream tracker z",
            "upstream x-y gap",
            "downstream x-y gap",
            "upstream offset x",
            "upstream offset y",
            "downstream offset x",
            "downstream offset y",
            "fibre width",
        ];
        // Eleven short lines: anything large is not a geometry file, and is
        // not read into memory to find that out.
        let size = std::fs::metadata(path)
            .map_err(|e| format!("{}: {e}", path.display()))?
            .len();
        if size > 64 * 1024 {
            return Err(format!(
                "{}: {size} bytes is too large for a Geometry.txt (eleven lines of 'value unit')",
                path.display()
            ));
        }
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut numbers = Vec::new();
        for word in text.split_whitespace() {
            let v: f64 = word
                .parse()
                .ok()
                .filter(|v: &f64| v.is_finite())
                .ok_or_else(|| format!("{}: '{word}' is not a number", path.display()))?;
            numbers.push(v);
        }
        if numbers.len() != 2 * NAMES.len() {
            return Err(format!(
                "{}: {} numbers, but a Geometry.txt has {} lines of 'value unit' ({})",
                path.display(),
                numbers.len(),
                NAMES.len(),
                NAMES.join(", ")
            ));
        }
        let v: Vec<f64> = numbers.chunks_exact(2).map(|p| p[0] * p[1]).collect();
        Ok(TrackerCfg {
            source_distance_x_cm: v[0],
            source_distance_y_cm: v[1],
            upstream_z_cm: v[2],
            downstream_z_cm: v[3],
            upstream_xy_gap_cm: v[4],
            downstream_xy_gap_cm: v[5],
            upstream_offset_cm: [v[6], v[7]],
            downstream_offset_cm: [v[8], v[9]],
            fiber_width_cm: v[10],
            channels: self.channels,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str, text: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("radiograph-mlp-cfg-{}", std::process::id()));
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
        assert_eq!(cfg.reconstruction.columns, 400);
        assert_eq!(cfg.image.output_unit, Unit::Mm);
        assert!(cfg.cuts.energy_layers);
        assert!(cfg.reconstruction.time.is_empty());
        // 40 cm in cells of 0.15 cm: 266 whole cells, as the macro counts.
        assert_eq!(cfg.cut_cells(), (266, 266));
    }

    #[test]
    fn a_partial_file_overrides_only_its_keys() {
        let cfg = load("partial.toml", "[reconstruction]\ncolumns = 120\n").unwrap();
        assert_eq!(cfg.reconstruction.columns, 120);
        assert_eq!(cfg.reconstruction.rows, 400);
        assert_eq!(cfg.tracker.fiber_width_cm, 0.101);
    }

    #[test]
    fn unknown_keys_are_errors() {
        let err = load("typo.toml", "[cuts]\nsigma_cut = 3\n").unwrap_err();
        assert!(err.contains("unknown field"), "{err}");
    }

    #[test]
    fn numbers_that_cannot_work_are_rejected_by_name() {
        for (file, text, expected) in [
            (
                "nan.toml",
                "[tracker]\nupstream_z_cm = nan\n",
                "tracker.upstream_z_cm",
            ),
            (
                "inf.toml",
                "[reconstruction]\nplane_cm = inf\n",
                "reconstruction.plane_cm",
            ),
            (
                "pixel.toml",
                "[reconstruction]\npixel_size_cm = 0.0\n",
                "reconstruction.pixel_size_cm",
            ),
            (
                "columns.toml",
                "[reconstruction]\ncolumns = 0\n",
                "reconstruction.columns",
            ),
            (
                "huge.toml",
                "[reconstruction]\ncolumns = 65535\nrows = 65535\n",
                "pixels",
            ),
            (
                "cells.toml",
                "[cuts]\ncell_size_cm = 1e-9\n",
                "cuts.cell_size_cm",
            ),
            ("sigma.toml", "[cuts]\nsigma = -1.0\n", "cuts.sigma"),
            (
                "range.toml",
                "[cuts]\nwepl_range_cm = [5.0, 1.0]\n",
                "cuts.wepl_range_cm",
            ),
            (
                "rr.toml",
                "[cuts]\nmin_residual_range_cm = 12.0\n",
                "cuts.min_residual_range_cm",
            ),
            (
                "time.toml",
                "[reconstruction]\ntime = [nan]\n",
                "reconstruction.time",
            ),
            (
                "empty.toml",
                "[image]\nempty_value_cm = nan\n",
                "image.empty_value_cm",
            ),
            (
                "slope.toml",
                "[image]\nrescale_slope = 0.0\n",
                "image.rescale_slope",
            ),
            ("window.toml", "[png]\nwindow_cm = [3.0]\n", "png.window_cm"),
            ("scale.toml", "[png]\nscale = 1000\n", "png.scale"),
            (
                "rest.toml",
                "[beam]\nrest_energy_mev = 0.0\n",
                "beam.rest_energy_mev",
            ),
            (
                "fibre.toml",
                "[tracker]\nfiber_width_cm = 0.0\n",
                "tracker.fiber_width_cm",
            ),
            (
                "column.toml",
                "[input]\nwepl_column = \"\"\n",
                "input.wepl_column",
            ),
            (
                "uid.toml",
                "[study]\nstudy_instance_uid = \"1.02\"\n",
                "study.study_instance_uid",
            ),
            (
                "gantry.toml",
                "[geometry]\ngantry_angle_deg = nan\n",
                "geometry.gantry_angle_deg",
            ),
        ] {
            let err = load(file, text).unwrap_err();
            assert!(err.contains(expected), "{file}: {err}");
        }
    }

    #[test]
    fn trackers_out_of_order_along_the_beam_are_rejected() {
        let err = load(
            "order.toml",
            "[tracker]\nupstream_z_cm = 29.0\ndownstream_z_cm = -29.0\n",
        )
        .unwrap_err();
        assert!(err.contains("tracker.downstream_z_cm"), "{err}");
        let err = load("source.toml", "[tracker]\nupstream_z_cm = -700.0\n").unwrap_err();
        assert!(err.contains("beam source"), "{err}");
    }

    #[test]
    fn a_channel_is_half_a_fibre_and_the_tracker_is_centred() {
        let t = Config::default_config().tracker;
        // 768 channels: the middle is between channels 383 and 384, and
        // channel 0 is where the macro's `half_width` puts it.
        assert!((t.channel_position(383.5)).abs() < 1e-12);
        assert!((t.channel_position(0.0) - (-192.0 * 0.101 + 0.25 * 0.101)).abs() < 1e-12);
        assert!((t.channel_position(384.0) - t.channel_position(383.0) - 0.0505).abs() < 1e-12);
    }

    #[test]
    fn the_layers_of_a_tracker_sit_half_a_gap_from_its_position() {
        let s = Config::default_config().setup();
        assert_eq!((s.upstream_zx, s.upstream_zy), (-28.6, -29.4));
        assert_eq!((s.downstream_zx, s.downstream_zy), (29.1, 28.9));
        assert_eq!((s.source_x, s.source_y), (660.0, 730.0));
    }

    #[test]
    fn a_geometry_txt_of_the_macros_is_read() {
        let base = Config::default_config().tracker;
        // As the simulation writes it: a sign, no decimals, no final newline.
        let p = temp(
            "Geometry.txt",
            "660.0 1\n730.0 1\n-20.2 1\n21.7 1\n-8 0.1\n-2.0 0.1\n-1.1 1\n0.5 1\n+0.7 1\n0.3 1\n1.01 0.1",
        );
        let t = base.with_geometry_txt(&p).unwrap();
        assert_eq!(t.source_distance_x_cm, 660.0);
        assert_eq!(t.source_distance_y_cm, 730.0);
        assert_eq!((t.upstream_z_cm, t.downstream_z_cm), (-20.2, 21.7));
        assert!((t.upstream_xy_gap_cm + 0.8).abs() < 1e-12);
        assert!((t.downstream_xy_gap_cm + 0.2).abs() < 1e-12);
        assert_eq!(t.upstream_offset_cm, [-1.1, 0.5]);
        assert_eq!(t.downstream_offset_cm, [0.7, 0.3]);
        assert!((t.fiber_width_cm - 0.101).abs() < 1e-12);
        assert_eq!(t.channels, base.channels);
    }

    #[test]
    fn a_file_that_is_not_a_geometry_txt_is_refused() {
        let base = Config::default_config().tracker;
        let short = temp("short.txt", "660.0 1\n730.0 1\n");
        let err = base.with_geometry_txt(&short).unwrap_err();
        assert!(
            err.contains("4 numbers") && err.contains("fibre width"),
            "{err}"
        );
        let words = temp("words.txt", "660.0 cm\n");
        let err = base.with_geometry_txt(&words).unwrap_err();
        assert!(err.contains("'cm' is not a number"), "{err}");
        let nan = temp("nan.txt", &"nan 1\n".repeat(11));
        assert!(base.with_geometry_txt(&nan).is_err());
        let big = temp("big.txt", &"1 1\n".repeat(20_000));
        let err = base.with_geometry_txt(&big).unwrap_err();
        assert!(err.contains("too large"), "{err}");
    }
}
