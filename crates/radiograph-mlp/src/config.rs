//! Configuration file: Markdown with the values in tables
//! (`pdp_core::config::parse_markdown`), or TOML. The Markdown template
//! `radiograph-mlp.md` is compiled in and serves as the built-in defaults; a
//! user file only needs to contain the keys it wants to change.

use crate::physics;
use pdp_core::config::{Format, finite};
pub use pdp_core::config::{PatientCfg, RtGeometryCfg, StudyCfg, Unit};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The default configuration, a Markdown document (also written by
/// `--init-config`).
pub const DEFAULT_CONFIG: &str = include_str!("../radiograph-mlp.md");
pub const CONFIG_FILE_NAME: &str = "radiograph-mlp.md";
/// Where a configuration is looked for, in this order, in the working
/// directory and then next to the executable. The TOML names are those of
/// version 0.3.
const CONFIG_LOCATIONS: [&str; 4] = [
    "radiograph-mlp.md",
    "config/radiograph-mlp.md",
    "radiograph-mlp.toml",
    "config/radiograph-mlp.toml",
];

/// Smallest angle step of projections: 36000 projections of a turn, which
/// also keeps the number of a projection within 16 bits.
pub const MIN_STEP_DEG: f64 = 0.01;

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
    pub projections: ProjectionsCfg,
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
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TrackerCfg {
    /// A Geometry.md or Geometry.txt whose numbers replace the ones here;
    /// relative to the folder of the configuration file. Empty: none.
    pub geometry_file: String,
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
    /// 0: all processors but two.
    pub threads: u32,
}

/// One radiograph per angle of the object, as `RotatingMovie.C` makes them.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectionsCfg {
    /// Width of an angle bin; 0: all particles in one radiograph.
    pub step_deg: f64,
    /// Angle = time x this - start_deg (the macro's `aV`; its 0 is 1 here).
    pub deg_per_time: f64,
    pub start_deg: f64,
    /// `[first, last]` image row (from the bottom) of the estimate of the
    /// rotation axis; empty: every row with particles.
    pub axis_rows: Vec<u32>,
    /// The DICOM angle that gets the angle of the projection.
    pub dicom_angle: DicomAngle,
}

/// Where the angle of a projection goes in its RT Image.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum DicomAngle {
    /// Patient Support Angle (300A,0122): a rotation about the vertical axis.
    PatientSupport,
    /// Gantry Angle (300A,011E): a rotation about the horizontal axis.
    Gantry,
    /// Not written: every projection keeps the angles of [geometry].
    None,
}

impl ProjectionsCfg {
    pub fn enabled(&self) -> bool {
        self.step_deg > 0.0
    }

    /// Number of angle bins in a turn, as the macro counts them: a step
    /// that does not divide 360 degrees leaves the rest of the turn out.
    pub fn bins(&self) -> usize {
        if self.enabled() {
            ((360.0 + 1e-3) / self.step_deg).floor() as usize
        } else {
            1
        }
    }

    /// The angle bin of a particle with time `t`; `None` in the rest of
    /// the turn that no bin covers.
    pub fn bin_of(&self, t: f64) -> Option<u16> {
        if !self.enabled() {
            return Some(0);
        }
        let mut angle = (t * self.deg_per_time - self.start_deg).rem_euclid(360.0);
        // A turn that ends a hair below 360 is the start of the next.
        if 360.0 - angle < 1e-9 {
            angle = 0.0;
        }
        // The same hair upwards: an angle that is a multiple of the step,
        // as computed, belongs to the bin that starts there.
        let bin = (angle / self.step_deg + 1e-9).floor();
        (bin >= 0.0 && (bin as usize) < self.bins()).then_some(bin as u16)
    }

    /// Angle at the start of bin `bin`, degrees.
    pub fn angle_of(&self, bin: u16) -> f64 {
        f64::from(bin) * self.step_deg
    }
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
        pdp_core::config::built_in(DEFAULT_CONFIG, Format::Markdown)
    }

    /// Load a config file and overlay it on the built-in defaults. The
    /// command line may still change it: [`Config::validate`] comes after.
    pub fn load(path: &Path) -> Result<Config, String> {
        pdp_core::config::load(DEFAULT_CONFIG, Format::Markdown, path)
    }

    /// Find the config file to use when none is given on the command line.
    pub fn locate() -> Option<PathBuf> {
        pdp_core::config::locate(&CONFIG_LOCATIONS)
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

        let p = &self.projections;
        if !p.step_deg.is_finite()
            || (p.step_deg != 0.0 && !(MIN_STEP_DEG..=360.0).contains(&p.step_deg))
        {
            return Err(format!(
                "projections.step_deg must be 0 (one radiograph of all particles) or \
                 {MIN_STEP_DEG} to 360 degrees"
            ));
        }
        if !p.deg_per_time.is_finite() || p.deg_per_time == 0.0 {
            return Err(
                "projections.deg_per_time must be a number other than 0 (1: the time column \
                 holds the angle in degrees)"
                    .into(),
            );
        }
        finite("projections.start_deg", &[p.start_deg])?;
        match p.axis_rows[..] {
            [] => {}
            [first, last] if first <= last && last < r.rows => {}
            _ => {
                return Err(format!(
                    "projections.axis_rows must be [] or [first, last] with first <= last < {} \
                     (reconstruction.rows)",
                    r.rows
                ));
            }
        }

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
    /// The numbers of a geometry file laid over these: a Geometry.md
    /// (Markdown, the `[tracker]` keys) or a Geometry.txt of the macros.
    pub fn with_geometry_file(&self, path: &Path) -> Result<TrackerCfg, String> {
        if Format::of(path) == Format::Toml {
            return self.with_geometry_txt(path);
        }
        let mut file = pdp_core::config::read(path)?;
        let at = |e: String| format!("{}: {e}", path.display());
        let tracker = match file.remove("tracker") {
            Some(toml::Value::Table(t)) => t,
            _ => {
                return Err(at(
                    "no [tracker] section (a heading '## [tracker]' and a table)".into(),
                ));
            }
        };
        if let Some(other) = file.keys().next() {
            return Err(at(format!(
                "[{other}]: a geometry file holds the [tracker] section only"
            )));
        }
        if tracker.contains_key("geometry_file") {
            return Err(at(
                "a geometry file cannot name another geometry file".into()
            ));
        }
        let mut merged = match toml::Value::try_from(self) {
            Ok(toml::Value::Table(t)) => t,
            _ => unreachable!("the tracker section is a table"),
        };
        pdp_core::config::merge(&mut merged, tracker);
        toml::Value::Table(merged)
            .try_into()
            .map_err(|e: toml::de::Error| at(e.to_string()))
    }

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
            geometry_file: self.geometry_file.clone(),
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

/// A number for a configuration file: the shortest text that reads back
/// as the number, after the last binary digits of a multiplication such as
/// `1.01 x 0.1` are rounded away.
fn number(v: f64) -> String {
    let rounded: f64 = format!("{v:.10}").parse().unwrap_or(v);
    let text = format!("{rounded}");
    if text.contains(['.', 'e', 'E']) || !rounded.is_finite() {
        text
    } else {
        format!("{text}.0")
    }
}

/// `t` as a Geometry.md: the `[tracker]` numbers in a Markdown table, in the
/// order of the lines of a Geometry.txt. `source` says where they come from.
pub fn geometry_markdown(t: &TrackerCfg, source: &str) -> String {
    let rows: [(&str, &str, String, &str); 11] = [
        (
            "1",
            "source_distance_x_cm",
            number(t.source_distance_x_cm),
            "distance of the virtual source of the horizontal (x) scanning magnet from the isocentre",
        ),
        (
            "2",
            "source_distance_y_cm",
            number(t.source_distance_y_cm),
            "distance of the virtual source of the vertical (y) scanning magnet from the isocentre",
        ),
        (
            "3",
            "upstream_z_cm",
            number(t.upstream_z_cm),
            "z of the tracker in front of the object",
        ),
        (
            "4",
            "downstream_z_cm",
            number(t.downstream_z_cm),
            "z of the tracker behind the object",
        ),
        (
            "5",
            "upstream_xy_gap_cm",
            number(t.upstream_xy_gap_cm),
            "z of the y layer minus z of the x layer, upstream tracker",
        ),
        (
            "6",
            "downstream_xy_gap_cm",
            number(t.downstream_xy_gap_cm),
            "z of the y layer minus z of the x layer, downstream tracker",
        ),
        (
            "7, 8",
            "upstream_offset_cm",
            format!(
                "[{}, {}]",
                number(t.upstream_offset_cm[0]),
                number(t.upstream_offset_cm[1])
            ),
            "position [x, y] of the centre of the upstream tracker",
        ),
        (
            "9, 10",
            "downstream_offset_cm",
            format!(
                "[{}, {}]",
                number(t.downstream_offset_cm[0]),
                number(t.downstream_offset_cm[1])
            ),
            "position [x, y] of the centre of the downstream tracker",
        ),
        (
            "11",
            "fiber_width_cm",
            number(t.fiber_width_cm),
            "width of a fibre; a channel is half a fibre",
        ),
        (
            "",
            "channels",
            t.channels.to_string(),
            "channels of a tracker layer (not in a Geometry.txt)",
        ),
        ("", "", String::new(), ""),
    ];
    let mut out = format!(
        "# Geometry\n\n\
         Beam source and trackers for `radiograph-mlp`, from {source}.\n\n\
         Lengths in cm. z runs along the beam, 0 at the isocentre. A hit is at\n\
         `(channel - (channels - 1) / 2) x fiber_width_cm / 2 + offset`.\n\n\
         Use it with `radiograph-mlp --geometry Geometry.md`, or name it in the\n\
         configuration: `geometry_file = \"Geometry.md\"` in its `[tracker]` table.\n\
         Only the `value` column is read; change the numbers there.\n\n\
         **These numbers decide where the particles land.** A wrong offset moves or\n\
         smears the image and it still looks like a radiograph.\n\n\
         ## [tracker]\n\n\
         | Geometry.txt line | key | value | unit | meaning |\n\
         |---|---|---|---|---|\n"
    );
    for (line, key, value, meaning) in rows.iter().filter(|r| !r.1.is_empty()) {
        let unit = if key.ends_with("_cm") { "cm" } else { "" };
        out.push_str(&format!(
            "| {line} | `{key}` | {value} | {unit} | {meaning} |\n"
        ));
    }
    out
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
        assert!(!cfg.projections.enabled());
        assert_eq!(cfg.reconstruction.threads, 0);
        assert_eq!(cfg.projections.dicom_angle, DicomAngle::PatientSupport);
        assert!(cfg.tracker.geometry_file.is_empty());
    }

    #[test]
    fn a_configuration_may_be_markdown_or_toml() {
        let md = load(
            "partial.md",
            "# Mine\n\n## [reconstruction]\n\n| key | value | why |\n|---|---|---|\n\
             | `columns` | 120 | smaller |\n\n## [projections]\n\n| key | value |\n|---|---|\n\
             | step_deg | 10.0 |\n| deg_per_time | 10 |\n| dicom_angle | \"gantry\" |\n",
        )
        .unwrap();
        assert_eq!(md.reconstruction.columns, 120);
        assert_eq!(md.reconstruction.rows, 400);
        assert_eq!(md.projections.step_deg, 10.0);
        assert_eq!(md.projections.deg_per_time, 10.0);
        assert_eq!(md.projections.dicom_angle, DicomAngle::Gantry);
        let toml = load(
            "partial.toml",
            "[reconstruction]\ncolumns = 120\n[projections]\nstep_deg = 10.0\n",
        )
        .unwrap();
        assert_eq!(toml.reconstruction.columns, 120);
        assert_eq!(toml.projections.step_deg, 10.0);
        let err = load("typo.md", "## [projection]\n").unwrap_err();
        assert!(
            err.contains("unknown field") && err.contains("projection"),
            "{err}"
        );
    }

    #[test]
    fn particles_are_binned_by_angle_as_the_macro_bins_them() {
        let mut p = Config::default_config().projections;
        // Off: one radiograph, whatever the time.
        assert_eq!((p.bins(), p.bin_of(17.0)), (1, Some(0)));

        // The rotation file: t = 0..35, 10 degrees per step.
        p.step_deg = 10.0;
        p.deg_per_time = 10.0;
        assert_eq!(p.bins(), 36);
        for t in 0..36 {
            assert_eq!(p.bin_of(f64::from(t)), Some(t as u16), "t = {t}");
        }
        // A whole turn further is the same angle, and so is a turn back.
        assert_eq!(p.bin_of(36.0), Some(0));
        assert_eq!(p.bin_of(-1.0), Some(35));
        assert_eq!(p.angle_of(9), 90.0);

        // The time is the angle; a start angle shifts the turn.
        p.deg_per_time = 1.0;
        p.start_deg = 5.0;
        assert_eq!(p.bin_of(5.0), Some(0));
        assert_eq!(p.bin_of(4.9), Some(35));
        assert_eq!(p.bin_of(15.0), Some(1));

        // 7 degrees: 51 bins up to 357, the rest of the turn is in none.
        p.start_deg = 0.0;
        p.step_deg = 7.0;
        assert_eq!(p.bins(), 51);
        assert_eq!(p.bin_of(356.9), Some(50));
        assert_eq!(p.bin_of(358.0), None);

        // Steps that are not exact in binary still put a multiple of the
        // step into the bin that starts there.
        p.step_deg = 0.1;
        p.deg_per_time = 0.1;
        assert_eq!(p.bins(), 3600);
        for t in [3.0, 7.0, 10.0, 3599.0] {
            assert_eq!(p.bin_of(t), Some(t as u16), "t = {t}");
        }
        // A negative angle per time turns the other way.
        p.step_deg = 90.0;
        p.deg_per_time = -90.0;
        assert_eq!(p.bin_of(1.0), Some(3));
        assert_eq!(p.bin_of(f64::NAN), None);
    }

    #[test]
    fn the_projection_keys_are_checked() {
        for (file, text, expected) in [
            (
                "step.toml",
                "[projections]\nstep_deg = -10.0\n",
                "projections.step_deg",
            ),
            (
                "tiny.toml",
                "[projections]\nstep_deg = 0.001\n",
                "projections.step_deg",
            ),
            (
                "big.toml",
                "[projections]\nstep_deg = 400.0\n",
                "projections.step_deg",
            ),
            (
                "per.toml",
                "[projections]\ndeg_per_time = 0.0\n",
                "projections.deg_per_time",
            ),
            (
                "start.toml",
                "[projections]\nstart_deg = nan\n",
                "projections.start_deg",
            ),
            (
                "rows.toml",
                "[projections]\naxis_rows = [10, 5]\n",
                "projections.axis_rows",
            ),
            (
                "rows2.toml",
                "[projections]\naxis_rows = [10, 400]\n",
                "projections.axis_rows",
            ),
            (
                "tag.toml",
                "[projections]\ndicom_angle = \"couch\"\n",
                "unknown variant",
            ),
        ] {
            let err = load(file, text).unwrap_err();
            assert!(err.contains(expected), "{file}: {err}");
        }
    }

    #[test]
    fn a_geometry_txt_converted_to_markdown_reads_back_the_same() {
        let base = Config::default_config().tracker;
        let txt = temp(
            "Geometry-convert.txt",
            "660.0 1\n730.0 1\n-29.0 1\n29.0 1\n-8 0.1\n-2 0.1\n-1.1 1\n0.5 1\n+0.7 1\n0.3 1\n1.01 0.1",
        );
        let from_txt = base.with_geometry_txt(&txt).unwrap();
        let md_text = geometry_markdown(&from_txt, "`Geometry.txt`");
        assert!(
            md_text.contains("| 11 | `fiber_width_cm` | 0.101 | cm |"),
            "{md_text}"
        );
        assert!(
            md_text.contains("| 5 | `upstream_xy_gap_cm` | -0.8 | cm |"),
            "{md_text}"
        );
        assert!(
            md_text.contains("| 7, 8 | `upstream_offset_cm` | [-1.1, 0.5] | cm |"),
            "{md_text}"
        );
        let md = temp("Geometry-convert.md", &md_text);
        // Read over other numbers: every one of them is replaced.
        let mut other = base.clone();
        other.upstream_offset_cm = [9.0, 9.0];
        other.fiber_width_cm = 1.0;
        let from_md = other.with_geometry_file(&md).unwrap();
        assert_eq!(from_md.upstream_offset_cm, [-1.1, 0.5]);
        assert_eq!(from_md.downstream_offset_cm, [0.7, 0.3]);
        assert!((from_md.fiber_width_cm - 0.101).abs() < 1e-15);
        assert!((from_md.upstream_xy_gap_cm + 0.8).abs() < 1e-15);
        assert_eq!(from_md.channels, 768);
        // A .txt given as geometry file is read as the macros' format.
        assert_eq!(base.with_geometry_file(&txt).unwrap(), from_txt);
    }

    #[test]
    fn a_geometry_md_holds_the_tracker_and_nothing_else() {
        let base = Config::default_config().tracker;
        let part = temp(
            "Geometry-part.md",
            "## [tracker]\n\n| key | value |\n|---|---|\n| upstream_z_cm | -20.0 |\n",
        );
        let t = base.with_geometry_file(&part).unwrap();
        assert_eq!((t.upstream_z_cm, t.downstream_z_cm), (-20.0, 29.0));
        for (name, text, expected) in [
            ("g-none.md", "# nothing\n", "no [tracker] section"),
            (
                "g-more.md",
                "## [tracker]\n## [cuts]\n",
                "[cuts]: a geometry file holds the [tracker] section only",
            ),
            (
                "g-self.md",
                "## [tracker]\n| key | value |\n|---|---|\n| geometry_file | \"x.md\" |\n",
                "cannot name another",
            ),
            (
                "g-typo.md",
                "## [tracker]\n| key | value |\n|---|---|\n| upstream_z | 1.0 |\n",
                "unknown field",
            ),
        ] {
            let err = base.with_geometry_file(&temp(name, text)).unwrap_err();
            assert!(err.contains(expected), "{name}: {err}");
        }
    }

    #[test]
    fn the_geometry_file_of_a_configuration_is_found_next_to_it() {
        let dir =
            std::env::temp_dir().join(format!("radiograph-mlp-cfgdir-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("G.md"),
            "## [tracker]\n| key | value |\n|---|---|\n| downstream_offset_cm | [0.25, -0.5] |\n",
        )
        .unwrap();
        let mut cfg = Config::default_config();
        assert_eq!(cfg.apply_geometry_file(&dir).unwrap(), None);
        cfg.tracker.geometry_file = "G.md".into();
        assert_eq!(
            cfg.apply_geometry_file(&dir).unwrap(),
            Some(dir.join("G.md"))
        );
        assert_eq!(cfg.tracker.downstream_offset_cm, [0.25, -0.5]);
        cfg.tracker.geometry_file = "missing.md".into();
        let err = cfg.apply_geometry_file(&dir).unwrap_err();
        assert!(
            err.contains("tracker.geometry_file") && err.contains("missing.md"),
            "{err}"
        );
    }

    #[test]
    fn numbers_are_written_as_they_were_meant() {
        assert_eq!(number(1.01 * 0.1), "0.101");
        assert_eq!(number(-8.0 * 0.1), "-0.8");
        assert_eq!(number(660.0), "660.0");
        assert_eq!(number(-0.15), "-0.15");
        assert_eq!(number(0.0), "0.0");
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
