//! A tool's settings as the window shows them: the sections and keys of its
//! configuration in the order of its template, each with the text that
//! explains it there, the template's value as the default, and the value
//! being edited.
//!
//! The values of the template are read by `rds_pct_core::config::parse`, the
//! reader the tool itself uses; the template is only scanned here for what
//! that reader leaves out, the order and the explanations. Every key the
//! reader finds must have been found by the scan, and the other way round:
//! otherwise the template is refused (a test reads all three).

use crate::tools;
use rds_pct_core::config::{self, Format};
use std::path::Path;

/// The settings of one tool.
#[derive(Debug, Clone)]
pub struct Settings {
    pub sections: Vec<Section>,
}

#[derive(Debug, Clone)]
pub struct Section {
    pub name: String,
    /// The text between the heading and the table (Markdown), or the
    /// comments right above the `[section]` line (TOML), as written there.
    pub intro: String,
    pub fields: Vec<Field>,
}

#[derive(Debug, Clone)]
pub struct Field {
    pub key: String,
    /// The explanation of the template, as written there.
    pub doc: String,
    /// The template's value.
    pub default: toml::Value,
    pub value: Value,
}

/// A value being edited, in the form its widget edits.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    /// One of a few words ([`tools::CHOICES`]).
    Choice(String, &'static [&'static str]),
    /// A file, chosen with a dialog of these extensions.
    File(String, &'static [&'static str]),
    /// A list (or anything else), as TOML text: `[0.0, 0.5]`, `[]`.
    Toml(String),
}

impl Value {
    fn of(section: &str, key: &str, v: &toml::Value) -> Value {
        match v {
            toml::Value::Boolean(b) => Value::Bool(*b),
            toml::Value::Integer(i) => Value::Int(*i),
            toml::Value::Float(f) => Value::Float(*f),
            toml::Value::String(s) => {
                if let Some(words) = tools::choices(section, key) {
                    Value::Choice(s.clone(), words)
                } else if let Some(ext) = tools::file_key(section, key) {
                    Value::File(s.clone(), ext)
                } else {
                    Value::Text(s.clone())
                }
            }
            other => Value::Toml(other.to_string()),
        }
    }
}

/// A TOML value written as text, alone: `0.5`, `"text"`, `[1, 2]`.
pub fn parse_value(text: &str) -> Result<toml::Value, String> {
    toml::from_str::<toml::Table>(&format!("value = {text}"))
        .ok()
        // `1\nother = 2` would be a table of two keys, not a value.
        .filter(|t| t.len() == 1)
        .and_then(|mut t| t.remove("value"))
        .ok_or_else(|| {
            format!(
                "{} is not a TOML value (a number, true or false, \"text\" or [a, list])",
                text.trim()
            )
        })
}

impl Field {
    /// The value as the configuration file gets it.
    pub fn to_value(&self) -> Result<toml::Value, String> {
        Ok(match &self.value {
            Value::Bool(b) => toml::Value::Boolean(*b),
            Value::Int(i) => toml::Value::Integer(*i),
            Value::Float(f) => toml::Value::Float(*f),
            Value::Text(s) | Value::Choice(s, _) | Value::File(s, _) => {
                toml::Value::String(s.clone())
            }
            Value::Toml(t) => parse_value(t)?,
        })
    }

    /// Take a value read from a file. A value of another type is refused
    /// with what was expected, as the tool would refuse it.
    pub fn set(&mut self, v: &toml::Value) -> Result<(), String> {
        use toml::Value as T;
        match (&mut self.value, v) {
            (Value::Bool(b), T::Boolean(n)) => *b = *n,
            (Value::Int(i), T::Integer(n)) => *i = *n,
            (Value::Float(f), T::Float(n)) => *f = *n,
            // TOML readers take a whole number where a number is asked for.
            (Value::Float(f), T::Integer(n)) => *f = *n as f64,
            (Value::Text(s) | Value::Choice(s, _) | Value::File(s, _), T::String(n)) => {
                s.clone_from(n)
            }
            (Value::Toml(t), n) => *t = n.to_string(),
            (expected, n) => {
                let what = match expected {
                    Value::Bool(_) => "true or false",
                    Value::Int(_) => "a whole number",
                    Value::Float(_) => "a number",
                    _ => "a text in quotes",
                };
                return Err(format!("{n} is not {what}"));
            }
        }
        Ok(())
    }

    pub fn reset(&mut self) {
        let d = self.default.clone();
        self.set(&d).expect("a field takes its own default");
    }

    pub fn is_default(&self) -> bool {
        self.to_value().is_ok_and(|v| v == self.default)
    }
}

impl Settings {
    /// The settings of a template, all at their defaults.
    pub fn from_template(text: &str, format: Format) -> Result<Settings, String> {
        let table = config::parse(text, format)?;
        let scanned = match format {
            Format::Markdown => scan_markdown(text),
            Format::Toml => scan_toml(text),
        };
        let mut sections = Vec::new();
        for s in scanned {
            let values = table
                .get(&s.name)
                .and_then(toml::Value::as_table)
                .ok_or_else(|| format!("[{}] has no values", s.name))?;
            let mut fields = Vec::new();
            for (key, doc) in s.keys {
                let default = values
                    .get(&key)
                    .ok_or_else(|| format!("[{}] {key} was not read", s.name))?
                    .clone();
                fields.push(Field {
                    value: Value::of(&s.name, &key, &default),
                    key,
                    doc,
                    default,
                });
            }
            sections.push(Section {
                name: s.name,
                intro: s.intro,
                fields,
            });
        }
        let settings = Settings { sections };
        // The other way round: nothing the tool reads is missing.
        for (name, section) in &table {
            let keys = section
                .as_table()
                .ok_or_else(|| format!("{name} is a value outside any section"))?;
            for key in keys.keys() {
                if settings.field(name, key).is_none() {
                    return Err(format!("[{name}] {key} was not found in the tables"));
                }
            }
        }
        Ok(settings)
    }

    pub fn field(&self, section: &str, key: &str) -> Option<&Field> {
        self.sections
            .iter()
            .find(|s| s.name == section)?
            .fields
            .iter()
            .find(|f| f.key == key)
    }

    pub fn reset(&mut self) {
        for f in self.sections.iter_mut().flat_map(|s| &mut s.fields) {
            f.reset();
        }
    }

    /// How many values differ from the template's.
    pub fn changed(&self) -> usize {
        self.sections
            .iter()
            .flat_map(|s| &s.fields)
            .filter(|f| !f.is_default())
            .count()
    }

    /// What keeps the settings from being written for a run: values that
    /// are not TOML, and files named by a relative path - relative to what
    /// the window cannot say, and the tool would take it from the folder
    /// of a settings file the user never sees.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        for s in &self.sections {
            for f in &s.fields {
                match &f.value {
                    Value::Toml(_) => {
                        if let Err(e) = f.to_value() {
                            out.push(format!("[{}] {}: {e}", s.name, f.key));
                        }
                    }
                    Value::File(p, _) if !p.is_empty() && Path::new(p).is_relative() => {
                        out.push(format!(
                            "[{}] {}: {p} is not a full path; choose the file with the folder \
                             button",
                            s.name, f.key
                        ));
                    }
                    _ => {}
                }
            }
        }
        out
    }

    /// All values, as the tool reads them.
    pub fn to_table(&self) -> Result<toml::Table, String> {
        let mut root = toml::Table::new();
        for s in &self.sections {
            let mut t = toml::Table::new();
            for f in &s.fields {
                let v = f
                    .to_value()
                    .map_err(|e| format!("[{}] {}: {e}", s.name, f.key))?;
                t.insert(f.key.clone(), v);
            }
            root.insert(s.name.clone(), toml::Value::Table(t));
        }
        Ok(root)
    }

    /// Lay the values of a configuration over these. What the tool would
    /// refuse - a key it does not have, a value of the wrong type - is left
    /// out and said, one line each. A file named by a relative path is
    /// taken from `base`, the folder of the file it was read from, as the
    /// tool would take it.
    pub fn overlay(&mut self, table: toml::Table, base: Option<&Path>) -> Vec<String> {
        let mut notes = Vec::new();
        for (name, section) in table {
            let Some(s) = self.sections.iter_mut().find(|s| s.name == name) else {
                notes.push(format!("[{name}] is not a section of this tool: left out"));
                continue;
            };
            let toml::Value::Table(values) = section else {
                notes.push(format!("{name} is a value outside any section: left out"));
                continue;
            };
            for (key, mut v) in values {
                let Some(f) = s.fields.iter_mut().find(|f| f.key == key) else {
                    notes.push(format!(
                        "[{name}] {key} is not a key of this tool: left out"
                    ));
                    continue;
                };
                if let (Value::File(..), toml::Value::String(p), Some(dir)) = (&f.value, &v, base)
                    && !p.is_empty()
                    && Path::new(p).is_relative()
                {
                    let full = std::path::absolute(dir.join(p)).unwrap_or_else(|_| dir.join(p));
                    v = toml::Value::String(full.display().to_string());
                }
                if let Err(e) = f.set(&v) {
                    notes.push(format!("[{name}] {key}: {e}; left at {}", f.default));
                }
            }
        }
        notes
    }

    /// Read a configuration file over the defaults: a file only needs the
    /// keys it changes, as for the tool.
    pub fn load(&mut self, path: &Path) -> Result<Vec<String>, String> {
        let table = config::read(path)?;
        self.reset();
        Ok(self.overlay(table, path.parent()))
    }

    /// The settings as a configuration file of `format`, every key with its
    /// value and the template's explanation.
    pub fn render(&self, tool: &str, format: Format) -> Result<String, String> {
        // Checked first, so that nothing half-written comes out.
        self.to_table()?;
        let version = env!("CARGO_PKG_VERSION");
        let mut out = String::new();
        match format {
            Format::Markdown => {
                out.push_str(&format!(
                    "# {tool} configuration\n\n\
                     Written by rds-pct-gui {version}. Only the **value** column is read; the \
                     *meaning* column\nis the explanation of {tool}'s own template. Run it \
                     with `{tool} --config <this file>`.\n"
                ));
                for s in &self.sections {
                    out.push_str(&format!("\n## [{}]\n\n", s.name));
                    if !s.intro.is_empty() {
                        out.push_str(&s.intro);
                        out.push_str("\n\n");
                    }
                    out.push_str("| key | value | meaning |\n|---|---|---|\n");
                    for f in &s.fields {
                        let v = f.to_value()?;
                        out.push_str(&format!(
                            "| `{}` | {} | {} |\n",
                            f.key,
                            cell(&v.to_string()),
                            cell(&f.doc)
                        ));
                    }
                }
            }
            Format::Toml => {
                out.push_str(&format!(
                    "# {tool} configuration, written by rds-pct-gui {version}.\n\
                     # Run it with:  {tool} --config <this file>\n"
                ));
                for s in &self.sections {
                    out.push('\n');
                    out.push_str(&comment(&s.intro));
                    out.push_str(&format!("[{}]\n", s.name));
                    let mut last_doc = "";
                    for f in &s.fields {
                        if f.doc != last_doc {
                            out.push_str(&comment(&f.doc));
                            last_doc = &f.doc;
                        }
                        out.push_str(&format!("{} = {}\n", f.key, f.to_value()?));
                    }
                }
            }
        }
        Ok(out)
    }
}

/// A text as one cell of a Markdown table.
fn cell(text: &str) -> String {
    text.replace('|', "\\|").replace(['\r', '\n'], " ")
}

/// A text as TOML comment lines.
fn comment(text: &str) -> String {
    text.lines()
        .map(|l| {
            if l.is_empty() {
                "#\n".to_string()
            } else {
                format!("# {l}\n")
            }
        })
        .collect()
}

/// What the scan of a template finds in one section.
struct Scanned {
    name: String,
    intro: String,
    /// Keys and their explanations, in the order of the template.
    keys: Vec<(String, String)>,
}

/// The sections, tables and texts of a Markdown template, read as
/// `rds_pct_core::config::parse_markdown` reads them.
fn scan_markdown(text: &str) -> Vec<Scanned> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<Scanned> = Vec::new();
    let mut fence: Option<&str> = None;
    let mut i = 0;
    while i < lines.len() {
        let raw = lines[i];
        let line = raw.trim();
        i += 1;
        let intro = |out: &mut Vec<Scanned>| {
            if let Some(s) = out.last_mut() {
                s.intro.push_str(raw);
                s.intro.push('\n');
            }
        };
        if let Some(f) = fence {
            if line.starts_with(f) {
                fence = None;
            }
            intro(&mut out);
            continue;
        }
        if let Some(f) = ["```", "~~~"].into_iter().find(|f| line.starts_with(f)) {
            fence = Some(f);
            intro(&mut out);
            continue;
        }
        if line.starts_with('#') {
            let title = line.trim_start_matches('#').trim();
            if let Some((name, _)) = title.strip_prefix('[').and_then(|t| t.split_once(']')) {
                out.push(Scanned {
                    name: name.trim().to_string(),
                    intro: String::new(),
                    keys: Vec::new(),
                });
            }
            continue;
        }
        if line.starts_with('|') && lines.get(i).is_some_and(|l| config::is_separator(l)) {
            let header: Vec<String> = config::cells(line)
                .iter()
                .map(|c| config::code(c).to_lowercase())
                .collect();
            let key_col = header.iter().position(|h| h == "key");
            let value_col = header.iter().position(|h| h == "value");
            i += 1; // the separator
            while i < lines.len() && lines[i].trim().starts_with('|') {
                let row = config::cells(lines[i].trim());
                i += 1;
                let (Some(k), Some(v)) = (key_col, value_col) else {
                    continue;
                };
                let Some(key) = row.get(k).map(|c| config::code(c)) else {
                    continue;
                };
                if key.is_empty() {
                    continue;
                }
                // Every other column explains the key.
                let doc: Vec<&str> = row
                    .iter()
                    .enumerate()
                    .filter(|(n, c)| *n != k && *n != v && !c.trim().is_empty())
                    .map(|(_, c)| c.trim())
                    .collect();
                if let Some(s) = out.last_mut() {
                    s.keys.push((key.to_string(), doc.join(" - ")));
                }
            }
            continue;
        }
        intro(&mut out);
    }
    for s in &mut out {
        s.intro = s.intro.trim_matches('\n').to_string();
    }
    out
}

/// The sections, keys and comments of a TOML template.
///
/// A comment block explains the keys under it. Which ones: the template
/// writes the keys of one explanation as a group with their `=` lined up
/// (`x_column     = "x.x"` / `value_column = "WEPL.WEPL"`), and a key
/// whose `=` is elsewhere starts a group with no explanation. A blank line
/// ends a group. A comment block right above `[section]` introduces it.
fn scan_toml(text: &str) -> Vec<Scanned> {
    let mut out: Vec<Scanned> = Vec::new();
    let mut block: Vec<String> = Vec::new();
    // The explanation of the current group and the column of its `=`.
    let mut group: Option<(String, usize)> = None;
    for raw in text.lines() {
        let line = raw.trim();
        if let Some(c) = line.strip_prefix('#') {
            block.push(c.strip_prefix(' ').unwrap_or(c).trim_end().to_string());
            continue;
        }
        if line.is_empty() {
            block.clear();
            group = None;
            continue;
        }
        if let Some(rest) = line.strip_prefix('[') {
            let name = rest.split(']').next().unwrap_or("").trim().to_string();
            // `# ------` rules separate parts of the file; they say nothing.
            let intro: Vec<&str> = block
                .iter()
                .map(String::as_str)
                .filter(|l| !l.chars().all(|c| c == '-'))
                .collect();
            out.push(Scanned {
                name,
                intro: intro.join("\n").trim_matches('\n').to_string(),
                keys: Vec::new(),
            });
            block.clear();
            group = None;
            continue;
        }
        let Some(eq) = raw.find('=') else {
            continue;
        };
        let key = raw[..eq].trim().to_string();
        if !block.is_empty() {
            group = Some((block.join("\n"), eq));
            block.clear();
        } else if group.as_ref().is_some_and(|(_, col)| *col != eq) {
            group = None;
        }
        let mut doc = group.as_ref().map(|(d, _)| d.clone()).unwrap_or_default();
        if let Some(t) = trailing_comment(&raw[eq + 1..]) {
            if !doc.is_empty() {
                doc.push('\n');
            }
            doc.push_str(t);
        }
        if let Some(s) = out.last_mut() {
            s.keys.push((key, doc));
        }
    }
    out
}

/// The comment after a TOML value on its line: from the first `#` that is
/// not inside a string.
fn trailing_comment(value: &str) -> Option<&str> {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (i, c) in value.char_indices() {
        match quote {
            Some('"') if escaped => escaped = false,
            Some('"') if c == '\\' => escaped = true,
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '#' => return Some(value[i + 1..].trim()),
            None => {}
        }
    }
    None
}

/// A template's text for a tooltip: without the Markdown marks, the lines
/// of a paragraph or a list item joined, code and aligned lines kept as
/// they are.
pub fn prose(raw: &str) -> String {
    let mut out = String::new();
    // What the last line was: prose that the next prose line continues, a
    // list item that an indented line continues, or something kept as is.
    #[derive(PartialEq)]
    enum Last {
        Nothing,
        Prose,
        Item,
        Kept,
    }
    let mut last = Last::Nothing;
    let new_line = |out: &mut String| {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
    };
    for line in raw.lines() {
        let line = line.trim_end();
        let body = line.trim_start();
        let indent = line.len() - body.len();
        let item = body.strip_prefix("* ").or_else(|| body.strip_prefix("- "));
        let clean = |s: &str| s.replace("**", "").replace(['`', '*'], "");
        if body.is_empty() {
            if !out.is_empty() && !out.ends_with("\n\n") {
                new_line(&mut out);
                out.push('\n');
            }
            last = Last::Nothing;
        } else if let Some(item) = item {
            new_line(&mut out);
            out.push_str("• ");
            out.push_str(&clean(item.trim_start()));
            last = Last::Item;
        } else if (2..4).contains(&indent) && last == Last::Item {
            out.push(' ');
            out.push_str(&clean(body));
        } else if indent >= 2 {
            new_line(&mut out);
            out.push_str(&" ".repeat(indent));
            out.push_str(&clean(body));
            last = Last::Kept;
        } else if last == Last::Prose {
            out.push(' ');
            out.push_str(&clean(body));
        } else {
            new_line(&mut out);
            out.push_str(&clean(body));
            last = Last::Prose;
        }
    }
    out.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::TOOLS;

    fn settings(name: &str) -> Settings {
        let t = TOOLS.iter().find(|t| t.name == name).unwrap();
        Settings::from_template(t.template, t.format).unwrap()
    }

    /// The window offers every key the tool reads, at the value the tool
    /// has compiled in, and nothing else.
    #[test]
    fn every_template_reads_as_the_tool_reads_it() {
        for t in &TOOLS {
            let s = Settings::from_template(t.template, t.format)
                .unwrap_or_else(|e| panic!("{}: {e}", t.name));
            let expected = config::parse(t.template, t.format).unwrap();
            assert_eq!(s.to_table().unwrap(), expected, "{}", t.name);
            assert_eq!(s.changed(), 0, "{}", t.name);
            assert!(s.problems().is_empty(), "{}", t.name);
        }
    }

    /// What the window writes for a run is read back by the tool's reader
    /// as exactly the values on screen, in either format.
    #[test]
    fn the_settings_written_for_a_run_read_back_unchanged() {
        for t in &TOOLS {
            let mut s = Settings::from_template(t.template, t.format).unwrap();
            // A few values the writers have to escape or keep apart.
            if let Some(f) = s.sections[0]
                .fields
                .iter_mut()
                .find(|f| matches!(f.value, Value::Text(_)))
            {
                f.value = Value::Text(r#"a|b "c" \d # e"#.into());
            }
            for format in [Format::Markdown, Format::Toml] {
                let text = s.render(t.name, format).unwrap();
                let back = config::parse(&text, format)
                    .unwrap_or_else(|e| panic!("{} {format:?}: {e}\n{text}", t.name));
                assert_eq!(back, s.to_table().unwrap(), "{} {format:?}", t.name);
                // And the window reads it again as it was.
                let mut again = Settings::from_template(t.template, t.format).unwrap();
                assert!(again.overlay(back, None).is_empty());
                assert_eq!(again.to_table(), s.to_table());
            }
        }
    }

    #[test]
    fn the_markdown_template_gives_each_key_its_meaning() {
        let s = settings("pct-recon");
        let f = s.field("reconstruction", "iterations").unwrap();
        assert!(f.doc.starts_with("iterations (`nIt`)"), "{}", f.doc);
        assert_eq!(f.value, Value::Int(16));
        let tracker = s.sections.iter().find(|s| s.name == "tracker").unwrap();
        assert!(tracker.intro.contains("These numbers decide"));
        assert!(!tracker.intro.contains('|'), "the table is not intro");
    }

    #[test]
    fn a_toml_comment_explains_the_keys_lined_up_under_it() {
        let s = settings("prad-rti-gen");
        let doc = |sec: &str, key: &str| s.field(sec, key).unwrap().doc.clone();
        assert_eq!(
            doc("input", "value_column"),
            "Column names in the ROOT TTree::Scan header line"
        );
        assert!(doc("geometry", "rt_image_sid_mm").starts_with("Source-axis distance"));
        // Lined up differently: a group of its own, with no comment.
        assert_eq!(doc("geometry", "gantry_angle_deg"), "");
        assert_eq!(doc("study", "study_id"), "");
        assert_eq!(doc("patient", "name"), "DICOM PN format: Family^Given");
        let volume = s.sections.iter().find(|s| s.name == "volume").unwrap();
        assert!(volume.intro.starts_with("Reconstructed volumes"));
        assert!(!volume.intro.contains("---"));
    }

    #[test]
    fn keys_with_a_few_possible_words_are_choices_and_lists_are_toml_text() {
        let s = settings("pct-recon");
        assert!(matches!(
            s.field("reconstruction", "algorithm").unwrap().value,
            Value::Choice(ref v, w) if v == "sart" && w.contains(&"dv")
        ));
        assert_eq!(
            s.field("reconstruction", "voxels").unwrap().value,
            Value::Toml("[120, 120, 120]".into())
        );
        assert!(matches!(
            s.field("tracker", "geometry_file").unwrap().value,
            Value::File(..)
        ));
    }

    #[test]
    fn a_file_that_names_some_keys_leaves_the_others_at_their_defaults() {
        let dir = std::env::temp_dir().join(format!("rds-pct-gui-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pct-recon.md");
        std::fs::write(
            &path,
            "## [reconstruction]\n\n| key | value |\n|---|---|\n| iterations | 7 |\n\
             | voxel_size_cm | 1 |\n",
        )
        .unwrap();
        let mut s = settings("pct-recon");
        s.sections[0].fields[0].value = Value::Text("changed".into());
        let notes = s.load(&path).unwrap();
        std::fs::remove_dir_all(&dir).ok();
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(s.changed(), 2, "loading starts from the defaults");
        assert_eq!(
            s.field("reconstruction", "iterations").unwrap().value,
            Value::Int(7)
        );
        // A whole number where a number is asked for, as TOML allows.
        assert_eq!(
            s.field("reconstruction", "voxel_size_cm").unwrap().value,
            Value::Float(1.0)
        );
    }

    #[test]
    fn a_relative_geometry_file_is_taken_from_the_folder_of_the_file_that_names_it() {
        let mut s = settings("radiograph-mlp");
        let mut table = toml::Table::new();
        table.insert(
            "tracker".into(),
            toml::Value::Table(toml::Table::from_iter([(
                "geometry_file".to_string(),
                toml::Value::String("Geometry.md".into()),
            )])),
        );
        let base = std::env::temp_dir().join("config");
        assert!(s.overlay(table, Some(&base)).is_empty());
        let Value::File(p, _) = &s.field("tracker", "geometry_file").unwrap().value else {
            panic!("geometry_file is a file");
        };
        assert_eq!(Path::new(p), base.join("Geometry.md"));
        assert!(s.problems().is_empty());
    }

    #[test]
    fn a_relative_file_typed_in_keeps_the_run_from_starting() {
        let mut s = settings("pct-recon");
        for f in s.sections.iter_mut().flat_map(|s| &mut s.fields) {
            if let Value::File(p, _) = &mut f.value {
                *p = "Geometry.md".into();
            }
        }
        let problems = s.problems();
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("not a full path"), "{problems:?}");
    }

    #[test]
    fn what_the_tool_would_refuse_in_a_loaded_file_is_left_out_and_said() {
        let mut s = settings("pct-recon");
        let table: toml::Table = toml::from_str(
            "[reconstruction]\niterations = 2.5\nno_such_key = 1\n[nowhere]\nx = 1\n",
        )
        .unwrap();
        let notes = s.overlay(table, None);
        assert_eq!(notes.len(), 3, "{notes:?}");
        assert!(
            notes
                .iter()
                .any(|n| n.contains("2.5 is not a whole number"))
        );
        assert!(notes.iter().any(|n| n.contains("no_such_key")));
        assert!(notes.iter().any(|n| n.contains("[nowhere]")));
        assert_eq!(s.changed(), 0);
    }

    #[test]
    fn a_list_that_is_not_toml_is_a_problem_and_is_not_written() {
        let mut s = settings("pct-recon");
        for f in s.sections.iter_mut().flat_map(|s| &mut s.fields) {
            if f.key == "voxels" {
                f.value = Value::Toml("[120, 120".into());
            }
        }
        assert_eq!(s.problems().len(), 1);
        assert!(s.render("pct-recon", Format::Markdown).is_err());
        assert!(parse_value("1\nother = 2").is_err());
        assert_eq!(parse_value(" [] ").unwrap(), toml::Value::Array(vec![]));
    }

    #[test]
    fn a_tooltip_joins_the_lines_of_a_paragraph_and_keeps_code_and_lists() {
        let raw = "The angle is\n\n    angle = time x step\n\nand every `bin` is\n\
                   **one** image.\n* A first item\n  that goes on.\n* Second";
        assert_eq!(
            prose(raw),
            "The angle is\n\n    angle = time x step\n\nand every bin is one image.\n\
             • A first item that goes on.\n• Second"
        );
    }
}
