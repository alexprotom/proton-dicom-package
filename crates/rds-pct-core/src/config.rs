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

/// How a configuration file is written: TOML, or Markdown with the values
/// in tables ([`parse_markdown`]). Decided by the extension of the file.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Format {
    Toml,
    Markdown,
}

impl Format {
    /// `.md` and `.markdown` are Markdown, everything else TOML.
    pub fn of(path: &Path) -> Format {
        if crate::inputs::has_extension(path, &["md", "markdown"]) {
            Format::Markdown
        } else {
            Format::Toml
        }
    }
}

/// Recursively overlay `user` on top of `base` (tables are merged, everything else replaced).
pub fn merge(base: &mut toml::Table, user: toml::Table) {
    for (k, v) in user {
        match (base.get_mut(&k), v) {
            (Some(toml::Value::Table(b)), toml::Value::Table(u)) => merge(b, u),
            (_, v) => {
                base.insert(k, v);
            }
        }
    }
}

/// The keys and values of a configuration text.
pub fn parse(text: &str, format: Format) -> Result<toml::Table, String> {
    match format {
        Format::Toml => toml::from_str(text).map_err(|e| e.to_string()),
        Format::Markdown => parse_markdown(text),
    }
}

/// The keys and values of a configuration file, in the format its
/// extension says.
pub fn read(path: &Path) -> Result<toml::Table, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read config {}: {e}", path.display()))?;
    parse(&text, Format::of(path)).map_err(|e| format!("config {}: {e}", path.display()))
}

/// The defaults a tool has compiled in.
pub fn built_in<T: DeserializeOwned>(default_text: &str, format: Format) -> T {
    let table = parse(default_text, format).expect("built-in default config must parse");
    toml::Value::Table(table)
        .try_into()
        .expect("built-in default config must be valid")
}

/// Read the configuration file `path` and lay it over the built-in
/// defaults. The caller validates the result.
pub fn load<T: DeserializeOwned>(
    default_text: &str,
    default_format: Format,
    path: &Path,
) -> Result<T, String> {
    let mut base = parse(default_text, default_format).expect("valid default config");
    merge(&mut base, read(path)?);
    toml::Value::Table(base)
        .try_into()
        .map_err(|e| format!("config {}: {e}", path.display()))
}

/// The configuration file to use when none is given on the command line:
/// the first of `names` (paths relative to a folder) that is in the
/// working directory, then the first that is next to the executable.
pub fn locate(names: &[&str]) -> Option<PathBuf> {
    if let Some(p) = names.iter().map(PathBuf::from).find(|p| p.is_file()) {
        return Some(p);
    }
    let exe_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    names.iter().map(|n| exe_dir.join(n)).find(|p| p.is_file())
}

/// Read a configuration written as Markdown: a document for people, whose
/// values are in tables.
///
/// * A heading that starts with a section name in brackets - `## [tracker]`,
///   `### [png] The picture` - opens that section. Other headings do not
///   change the section.
/// * A table with a column headed `key` and one headed `value` holds
///   settings of the current section, one per row. Its other columns
///   (meaning, unit, ...) are for the reader. Tables without these two
///   columns are ignored, and so is everything outside tables and inside
///   fenced code blocks.
/// * A key may be written as code (`` `pixel_size_cm` ``). A value is a TOML
///   value: `0.1`, `true`, `"text"`, `[0.0, 0.5]`; it may be written as code
///   too. A `|` inside a cell is written `\|`.
///
/// What comes out is the same table a TOML file gives, so the same checks
/// apply: an unknown key is an error, and so is a key given twice.
pub fn parse_markdown(text: &str) -> Result<toml::Table, String> {
    let mut root = toml::Table::new();
    let mut section: Option<Vec<String>> = None;
    let mut fence: Option<&str> = None;
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i].trim();
        let line_no = i + 1;
        i += 1;

        if let Some(f) = fence {
            if line.starts_with(f) {
                fence = None;
            }
            continue;
        }
        if let Some(f) = ["```", "~~~"].into_iter().find(|f| line.starts_with(f)) {
            fence = Some(f);
            continue;
        }

        if line.starts_with('#') {
            let title = line.trim_start_matches('#').trim();
            if let Some((name, _)) = title.strip_prefix('[').and_then(|t| t.split_once(']')) {
                let at = |e: String| format!("line {line_no}: {e}");
                let path = section_path(name.trim()).map_err(at)?;
                // The section exists from its heading on, with or without
                // keys: a misspelt section name is then an unknown field.
                section_table(&mut root, &path).map_err(at)?;
                section = Some(path);
            }
            continue;
        }

        // A table: a header row, a separator row, then its rows.
        if !line.starts_with('|') || !lines.get(i).is_some_and(|l| is_separator(l)) {
            continue;
        }
        let header: Vec<String> = cells(line).iter().map(|c| code(c).to_lowercase()).collect();
        let key_col = header.iter().position(|h| h == "key");
        let value_col = header.iter().position(|h| h == "value");
        i += 1; // the separator
        while i < lines.len() && lines[i].trim().starts_with('|') {
            let row_no = i + 1;
            let row = cells(lines[i].trim());
            i += 1;
            let (Some(k), Some(v)) = (key_col, value_col) else {
                continue;
            };
            let at = |e: String| format!("line {row_no}: {e}");
            let (Some(key), Some(value)) = (row.get(k), row.get(v)) else {
                return Err(at(format!(
                    "the row has {} cells, the table has a key and a value column",
                    row.len()
                )));
            };
            let (key, value) = (code(key), code(value));
            if key.is_empty() && value.is_empty() {
                continue; // an empty row
            }
            if key.is_empty()
                || !key
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                return Err(at(format!("'{key}' is not a key")));
            }
            if value.is_empty() {
                return Err(at(format!(
                    "{key} has no value (write \"\" for an empty text, [] for an empty list)"
                )));
            }
            let Some(path) = &section else {
                return Err(at(format!(
                    "{key} comes before any section heading such as '## [tracker]'"
                )));
            };
            let value = toml::from_str::<toml::Table>(&format!("value = {value}"))
                .ok()
                .and_then(|mut t| t.remove("value"))
                .ok_or_else(|| {
                    at(format!(
                        "the value of {key}, {value}, is not a TOML value \
                         (a number, true or false, \"text\" or [a, list])"
                    ))
                })?;
            let table = section_table(&mut root, path).map_err(at)?;
            if table.insert(key.to_string(), value).is_some() {
                return Err(at(format!("[{}] {key} is given twice", path.join("."))));
            }
        }
    }
    Ok(root)
}

/// `tracker`, `a.b`: the names of a section.
fn section_path(name: &str) -> Result<Vec<String>, String> {
    let parts: Vec<String> = name.split('.').map(|p| p.trim().to_string()).collect();
    let valid = |p: &String| {
        !p.is_empty()
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    };
    if parts.iter().all(valid) {
        Ok(parts)
    } else {
        Err(format!("'[{name}]' is not a section name"))
    }
}

/// The table of a section, made where it is not there yet.
fn section_table<'a>(
    root: &'a mut toml::Table,
    path: &[String],
) -> Result<&'a mut toml::Table, String> {
    let mut table = root;
    for name in path {
        let entry = table
            .entry(name.clone())
            .or_insert_with(|| toml::Value::Table(toml::Table::new()));
        table = entry
            .as_table_mut()
            .ok_or_else(|| format!("{name} is a value and a section"))?;
    }
    Ok(table)
}

/// `|---|:---:|`: the row under the header of a table.
///
/// This and [`cells`] and [`code`] are public for rds-pct-gui, which shows the
/// tables of a template with the explanations that [`parse_markdown`]
/// leaves out, and must split them exactly as it does.
pub fn is_separator(line: &str) -> bool {
    let line = line.trim();
    line.starts_with('|')
        && line.contains('-')
        && line
            .chars()
            .all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
}

/// The cells of a table row, `\|` read as `|`.
pub fn cells(row: &str) -> Vec<String> {
    let row = row.trim();
    let row = row.strip_prefix('|').unwrap_or(row);
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut chars = row.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                cell.push('|');
                chars.next();
            }
            '|' => cells.push(std::mem::take(&mut cell)),
            _ => cell.push(c),
        }
    }
    // Text after the last `|` is a cell only when the row is not closed.
    if !cell.trim().is_empty() {
        cells.push(cell);
    }
    cells
}

/// A cell without its spaces and, if it is written as code, its backticks.
pub fn code(cell: &str) -> &str {
    let cell = cell.trim();
    match cell.strip_prefix('`').and_then(|c| c.strip_suffix('`')) {
        Some(inner) => inner.trim(),
        None => cell,
    }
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
        let dir = std::env::temp_dir().join(format!("rds-pct-core-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("partial.toml");
        std::fs::write(&p, "[a]\ny = 5.0\n").unwrap();
        let cfg: Sample = load(SAMPLE, Format::Toml, &p).unwrap();
        assert_eq!((cfg.top, cfg.a.x, cfg.a.y), (1, 1.0, 5.0));
        let defaults: Sample = built_in(SAMPLE, Format::Toml);
        assert_eq!(defaults.a.y, 2.0);

        std::fs::write(&p, "[a]\nz = 5.0\n").unwrap();
        let err = load::<Sample>(SAMPLE, Format::Toml, &p).unwrap_err();
        assert!(err.contains("unknown field"), "{err}");
    }

    /// SAMPLE as Markdown.
    const SAMPLE_MD: &str = "# Sample\n\nSome text | with a bar.\n\ntop is not in a table: \
top = 7\n\n## [a] The first section\n\n| key | value | meaning |\n|---|---|---|\n\
| `x` | `1.0` | first |\n| y | 2.0 | second \\| with a bar |\n\n### Not a section\n\n\
| name | what |\n|---|---|\n| x | 99 |\n\n```text\n| key | value |\n|---|---|\n| x | 5.0 |\n```\n\n\
## [top-level]\n\n";

    #[test]
    fn a_markdown_file_gives_the_values_of_its_tables() {
        let t = parse_markdown(SAMPLE_MD).unwrap();
        let a = t["a"].as_table().unwrap();
        assert_eq!(a["x"].as_float(), Some(1.0));
        assert_eq!(a["y"].as_float(), Some(2.0));
        assert_eq!(a.len(), 2);
        // A section heading without a table is an empty section.
        assert!(t["top-level"].as_table().unwrap().is_empty());
        assert!(!t.contains_key("top"));
    }

    #[test]
    fn markdown_values_are_toml_values_of_every_kind() {
        let text = "## [s]\n\n| value | key |\n|:--|--:|\n| \"a \\| b\" | text |\n| [1, 2] | list |\n\
| true | flag |\n| `\"\"` | empty |\n| -3 | int |\n\n## [s.sub]\n\n| key | value |\n|---|---|\n| z | 0.5 |\n";
        let t = parse_markdown(text).unwrap();
        let s = t["s"].as_table().unwrap();
        assert_eq!(s["text"].as_str(), Some("a | b"));
        assert_eq!(s["list"].as_array().unwrap().len(), 2);
        assert_eq!(s["flag"].as_bool(), Some(true));
        assert_eq!(s["empty"].as_str(), Some(""));
        assert_eq!(s["int"].as_integer(), Some(-3));
        assert_eq!(s["sub"]["z"].as_float(), Some(0.5));
    }

    #[test]
    fn mistakes_in_a_markdown_file_are_named_with_their_line() {
        for (text, expected) in [
            (
                "| key | value |\n|---|---|\n| x | 1 |\n",
                "line 3: x comes before any section",
            ),
            (
                "## [a]\n| key | value |\n|---|---|\n| x | |\n",
                "line 4: x has no value",
            ),
            (
                "## [a]\n| key | value |\n|---|---|\n| x | 1 |\n| x | 2 |\n",
                "line 5: [a] x is given twice",
            ),
            (
                "## [a]\n| key | value |\n|---|---|\n| x | one |\n",
                "line 4: the value of x, one, is not a TOML value",
            ),
            (
                "## [a]\n| key | value |\n|---|---|\n| two words | 1 |\n",
                "line 4: 'two words' is not a key",
            ),
            ("## [a b]\n", "line 1: '[a b]' is not a section name"),
            (
                "## [a]\n| key | value |\n|---|---|\n| x |\n",
                "line 4: the row has 1 cells",
            ),
        ] {
            let err = parse_markdown(text).unwrap_err();
            assert!(err.contains(expected), "{text:?}: {err}");
        }
    }

    #[test]
    fn the_format_of_a_file_is_its_extension() {
        assert_eq!(
            Format::of(Path::new("config/radiograph-mlp.md")),
            Format::Markdown
        );
        assert_eq!(Format::of(Path::new("Geometry.MD")), Format::Markdown);
        assert_eq!(Format::of(Path::new("a.markdown")), Format::Markdown);
        assert_eq!(Format::of(Path::new("prad-rti-gen.toml")), Format::Toml);
        assert_eq!(Format::of(Path::new("settings")), Format::Toml);
    }

    #[test]
    fn a_markdown_file_is_laid_over_markdown_defaults() {
        let dir = std::env::temp_dir().join(format!("rds-pct-core-cfg-md-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("partial.md");
        std::fs::write(
            &p,
            "# Mine\n\n## [a]\n\n| key | value |\n|---|---|\n| y | 5.0 |\n",
        )
        .unwrap();
        let md_defaults =
            "top = 1\n\n## [a]\n\n| key | value |\n|---|---|\n| x | 1.0 |\n| y | 2.0 |\n";
        // `top = 1` is not in a table: the Markdown defaults lack it.
        assert!(load::<Sample>(md_defaults, Format::Markdown, &p).is_err());
        let cfg: Sample = load(SAMPLE, Format::Toml, &p).unwrap();
        assert_eq!((cfg.top, cfg.a.x, cfg.a.y), (1, 1.0, 5.0));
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
