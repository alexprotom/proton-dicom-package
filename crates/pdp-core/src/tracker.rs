//! The scanner: the list of measured particles (`[input]`, the columns of
//! the WEPLator ntuple), the beam source and the trackers (`[tracker]`, the
//! numbers of the macros' `Geometry.txt`) and the beam (`[beam]`) - what
//! radiograph-mlp and pct-recon both read a scan with - and where a
//! particle hit a tracker.

use crate::config::{Format, finite};
use crate::physics;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The `[input]` section: the TNtuple with one entry per particle, as
/// WEPLator writes it, and the names of its columns.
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

impl InputCfg {
    pub fn validate(&self) -> Result<(), String> {
        for (name, value) in [
            ("input.ntuple", &self.ntuple),
            ("input.energy_column", &self.energy_column),
            ("input.upstream_x_column", &self.upstream_x_column),
            ("input.upstream_y_column", &self.upstream_y_column),
            ("input.downstream_x_column", &self.downstream_x_column),
            ("input.downstream_y_column", &self.downstream_y_column),
            ("input.wepl_column", &self.wepl_column),
            ("input.chi2_column", &self.chi2_column),
            ("input.time_column", &self.time_column),
        ] {
            if value.is_empty() {
                return Err(format!("{name} must not be empty"));
            }
        }
        Ok(())
    }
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

/// The `[beam]` section.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BeamCfg {
    pub rest_energy_mev: f64,
    pub upstream_range_loss_cm: f64,
}

impl BeamCfg {
    pub fn validate(&self) -> Result<(), String> {
        if !self.rest_energy_mev.is_finite() || self.rest_energy_mev <= 0.0 {
            return Err("beam.rest_energy_mev must be > 0".into());
        }
        if !self.upstream_range_loss_cm.is_finite() || self.upstream_range_loss_cm < 0.0 {
            return Err("beam.upstream_range_loss_cm must be 0 or more".into());
        }
        Ok(())
    }
}

impl TrackerCfg {
    /// The numbers of a geometry file laid over these: a Geometry.md
    /// (Markdown, the `[tracker]` keys) or a Geometry.txt of the macros.
    pub fn with_geometry_file(&self, path: &Path) -> Result<TrackerCfg, String> {
        if Format::of(path) == Format::Toml {
            return self.with_geometry_txt(path);
        }
        let mut file = crate::config::read(path)?;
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
        crate::config::merge(&mut merged, tracker);
        toml::Value::Table(merged)
            .try_into()
            .map_err(|e: toml::de::Error| at(e.to_string()))
    }

    pub fn validate(&self) -> Result<(), String> {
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

/// What the path calculation needs: the source and the tracker layers of
/// `tracker`, the particle of `beam`, the image plane and the middle of the
/// object (z, cm).
pub fn setup(
    tracker: &TrackerCfg,
    beam: &BeamCfg,
    plane: f64,
    object_centre: f64,
) -> physics::Setup {
    let t = tracker;
    physics::Setup {
        source_x: t.source_distance_x_cm,
        source_y: t.source_distance_y_cm,
        upstream_zx: t.upstream_z_cm - 0.5 * t.upstream_xy_gap_cm,
        upstream_zy: t.upstream_z_cm + 0.5 * t.upstream_xy_gap_cm,
        downstream_zx: t.downstream_z_cm - 0.5 * t.downstream_xy_gap_cm,
        downstream_zy: t.downstream_z_cm + 0.5 * t.downstream_xy_gap_cm,
        rest_energy: beam.rest_energy_mev,
        plane,
        object_centre,
    }
}

impl TrackerCfg {
    /// Where a particle hit the trackers, from its channels `[xu, yu, xd,
    /// yd]`: the middle of each channel - spread evenly over the channel
    /// when a `dither` is given - plus the offset of its tracker.
    pub fn hits(&self, channels: [f64; 4], dither: Option<&mut Dither>) -> physics::Hits {
        let mut hits = physics::Hits {
            xu: self.channel_position(channels[0]),
            yu: self.channel_position(channels[1]),
            xd: self.channel_position(channels[2]),
            yd: self.channel_position(channels[3]),
        };
        if let Some(d) = dither {
            let half_channel = 0.25 * self.fiber_width_cm;
            hits.xu += d.uniform(half_channel);
            hits.yu += d.uniform(half_channel);
            hits.xd += d.uniform(half_channel);
            hits.yd += d.uniform(half_channel);
        }
        hits.xu += self.upstream_offset_cm[0];
        hits.yu += self.upstream_offset_cm[1];
        hits.xd += self.downstream_offset_cm[0];
        hits.yd += self.downstream_offset_cm[1];
        hits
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
pub fn geometry_markdown(t: &TrackerCfg, source: &str, tool: &str) -> String {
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
         Beam source and trackers for `{tool}`, from {source}.\n\n\
         Lengths in cm. z runs along the beam, 0 at the isocentre. A hit is at\n\
         `(channel - (channels - 1) / 2) x fiber_width_cm / 2 + offset`.\n\n\
         Use it with `{tool} --geometry Geometry.md`, or name it in the\n\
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

/// Uniform numbers in [0, 1) for the dither of one particle: SplitMix64
/// started from the seed, the file and the entry. Which thread traces the
/// particle, and in what order, does not enter. The same particle gets the
/// same dither in every tool.
pub struct Dither(u64);

impl Dither {
    pub fn new(seed: u64, input: usize, entry: u64) -> Dither {
        let mut d = Dither(seed ^ (input as u64).wrapping_mul(0xD6E8_FEB8_6659_FD93));
        d.0 = d.next_u64() ^ entry;
        d
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in [-half, half).
    pub fn uniform(&mut self, half: f64) -> f64 {
        let unit = (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64;
        (2.0 * unit - 1.0) * half
    }
}

/// How the angle of a turning object follows from the time column, and
/// the angle bins of its projections (the macros' `aV`, `startAngle`,
/// `A_step`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Turn {
    /// Width of an angle bin, degrees; more than 0.
    pub step_deg: f64,
    /// Degrees per unit of the time column; not 0.
    pub deg_per_time: f64,
    /// Angle subtracted before the binning.
    pub start_deg: f64,
}

impl Turn {
    /// Number of angle bins in a turn, as the macros count them: a step
    /// that does not divide 360 degrees leaves the rest of the turn out.
    pub fn bins(&self) -> usize {
        ((360.0 + 1e-3) / self.step_deg).floor() as usize
    }

    /// The angle of a particle with time `t`, degrees, from 0 up to 360.
    pub fn angle(&self, t: f64) -> f64 {
        let angle = (t * self.deg_per_time - self.start_deg).rem_euclid(360.0);
        // A turn that ends a hair below 360 is the start of the next.
        if 360.0 - angle < 1e-9 { 0.0 } else { angle }
    }

    /// The bin of an angle from [`Turn::angle`]; `None` in the rest of the
    /// turn that no bin covers.
    pub fn bin(&self, angle: f64) -> Option<u16> {
        // The same hair upwards: an angle that is a multiple of the step,
        // as computed, belongs to the bin that starts there.
        let bin = (angle / self.step_deg + 1e-9).floor();
        (bin >= 0.0 && (bin as usize) < self.bins()).then_some(bin as u16)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_is_cut_into_bins_from_the_start_angle() {
        let turn = Turn {
            step_deg: 10.0,
            deg_per_time: 10.0,
            start_deg: 0.0,
        };
        assert_eq!(turn.bins(), 36);
        assert_eq!(turn.angle(3.0), 30.0);
        assert_eq!(turn.angle(36.0), 0.0);
        assert_eq!(turn.angle(-1.0), 350.0);
        assert_eq!(turn.bin(turn.angle(3.0)), Some(3));
        assert_eq!(turn.bin(359.99), Some(35));
        // 0.1 x 3 is 0.30000000000000004: still the bin that starts at 0.3.
        let fine = Turn {
            step_deg: 0.1,
            deg_per_time: 0.1,
            start_deg: 0.0,
        };
        assert_eq!(fine.bin(fine.angle(3.0)), Some(3));
        // A step that does not divide the turn leaves its rest out.
        let odd = Turn {
            step_deg: 7.0,
            deg_per_time: 1.0,
            start_deg: 0.0,
        };
        assert_eq!(odd.bins(), 51);
        assert_eq!(odd.bin(357.5), None);
    }

    #[test]
    fn numbers_are_written_as_they_were_meant() {
        assert_eq!(number(1.01 * 0.1), "0.101");
        assert_eq!(number(-8.0 * 0.1), "-0.8");
        assert_eq!(number(660.0), "660.0");
        assert_eq!(number(-0.15), "-0.15");
        assert_eq!(number(0.0), "0.0");
    }
}
