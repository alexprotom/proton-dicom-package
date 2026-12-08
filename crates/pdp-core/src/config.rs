//! Configuration that is the same in every tool: the `[patient]`, `[study]`
//! and `[geometry]` sections, the length unit, and how a configuration file
//! is found and laid over the defaults that are compiled into a tool.
//!
//! Each tool has a commented TOML template that is both its built-in
//! defaults and what `--init-config` writes; a user file only needs the keys
//! it changes.

use serde::Deserialize;
use serde::de::DeserializeOwned;
use std::path::{Path, PathBuf};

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

impl StudyCfg {
    /// The UIDs are empty (a new one is generated) or valid.
    pub fn validate(&self) -> Result<(), String> {
        for (name, uid) in [
            ("study.study_instance_uid", &self.study_instance_uid),
            ("study.series_instance_uid", &self.series_instance_uid),
            ("study.frame_of_reference_uid", &self.frame_of_reference_uid),
        ] {
            if !uid.is_empty() && !is_valid_uid(uid) {
                return Err(format!("{name} is not a valid DICOM UID: {uid}"));
            }
        }
        Ok(())
    }
}

/// The treatment machine and the image receptor of an RT Image.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RtGeometryCfg {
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

impl RtGeometryCfg {
    pub fn validate(&self) -> Result<(), String> {
        let numbers: [(&str, &[f64]); 7] = [
            (
                "geometry.radiation_machine_sad_mm",
                &[self.radiation_machine_sad_mm],
            ),
            ("geometry.rt_image_sid_mm", &[self.rt_image_sid_mm]),
            ("geometry.gantry_angle_deg", &[self.gantry_angle_deg]),
            (
                "geometry.beam_limiting_device_angle_deg",
                &[self.beam_limiting_device_angle_deg],
            ),
            (
                "geometry.patient_support_angle_deg",
                &[self.patient_support_angle_deg],
            ),
            (
                "geometry.x_ray_image_receptor_angle_deg",
                &[self.x_ray_image_receptor_angle_deg],
            ),
            (
                "geometry.x_ray_image_receptor_translation_mm",
                &self.x_ray_image_receptor_translation_mm,
            ),
        ];
        for (name, values) in numbers {
            finite(name, values)?;
        }
        if !matches!(self.x_ray_image_receptor_translation_mm.len(), 0 | 3) {
            return Err(
                "geometry.x_ray_image_receptor_translation_mm must be [] or [x, y, z]".into(),
            );
        }
        Ok(())
    }
}

/// TOML has `nan` and `inf`; DICOM has neither - not as a pixel and not as
/// a Decimal String. Every number of a configuration goes through here or
/// through a stricter check.
pub fn finite(name: &str, values: &[f64]) -> Result<(), String> {
    if values.iter().any(|v| !v.is_finite()) {
        return Err(format!("{name} must be finite (no nan or inf)"));
    }
    Ok(())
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

/// The defaults a tool has compiled in.
pub fn built_in<T: DeserializeOwned>(default_text: &str) -> T {
    toml::from_str(default_text).expect("built-in default config must be valid")
}

/// Read the configuration file `path` and lay it over the built-in
/// defaults. The caller validates the result.
pub fn load<T: DeserializeOwned>(default_text: &str, path: &Path) -> Result<T, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read config {}: {e}", path.display()))?;
    let mut base: toml::Table = toml::from_str(default_text).expect("valid default config");
    let user: toml::Table =
        toml::from_str(&text).map_err(|e| format!("config {}: {e}", path.display()))?;
    merge(&mut base, user);
    toml::Value::Table(base)
        .try_into()
        .map_err(|e| format!("config {}: {e}", path.display()))
}

/// The configuration file to use when none is given on the command line:
/// `file_name` in the working directory, then next to the executable.
pub fn locate(file_name: &str) -> Option<PathBuf> {
    let cwd = PathBuf::from(file_name);
    if cwd.is_file() {
        return Some(cwd);
    }
    let exe_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let p = exe_dir.join(file_name);
    p.is_file().then_some(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uid_syntax() {
        assert!(is_valid_uid("1.2.840.10008.5.1.4.1.1.481.1"));
        assert!(!is_valid_uid("1.02.3"));
        assert!(!is_valid_uid("1..2"));
        assert!(!is_valid_uid("1.2.a"));
    }

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Sample {
        a: A,
        top: i64,
    }

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct A {
        x: f64,
        y: f64,
    }

    const SAMPLE: &str = "top = 1\n[a]\nx = 1.0\ny = 2.0\n";

    #[test]
    fn a_user_file_replaces_single_keys_inside_a_section() {
        let dir = std::env::temp_dir().join(format!("pdp-core-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("partial.toml");
        std::fs::write(&p, "[a]\ny = 5.0\n").unwrap();
        let cfg: Sample = load(SAMPLE, &p).unwrap();
        assert_eq!((cfg.top, cfg.a.x, cfg.a.y), (1, 1.0, 5.0));
        let defaults: Sample = built_in(SAMPLE);
        assert_eq!(defaults.a.y, 2.0);

        std::fs::write(&p, "[a]\nz = 5.0\n").unwrap();
        let err = load::<Sample>(SAMPLE, &p).unwrap_err();
        assert!(err.contains("unknown field"), "{err}");
    }

    #[test]
    fn numbers_that_dicom_cannot_hold_are_named() {
        assert!(finite("a.b", &[1.0, -2.5]).is_ok());
        for bad in [f64::NAN, f64::INFINITY] {
            let err = finite("a.b", &[0.0, bad]).unwrap_err();
            assert!(err.contains("a.b"), "{err}");
        }
    }
}
