//! The tools the window runs: what each one reads, its configuration
//! template, and the command-line options that are not configuration keys.

use rds_pct_core::config::Format;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// One tool of the package, as the window knows it.
pub struct Tool {
    /// Name of the executable, of the tab and of the configuration file.
    pub name: &'static str,
    /// One line under the tabs: what goes in and what comes out.
    pub summary: &'static str,
    /// The configuration template the tool has compiled in: its keys, their
    /// defaults and what they mean. The same file, so that the window never
    /// offers a key the tool does not read.
    pub template: &'static str,
    pub format: Format,
    /// Extensions of the input files, for the file dialog.
    pub extensions: &'static [&'static str],
    /// What the output folder is when none is given.
    pub out_default: &'static str,
    /// Sections shown unfolded the first time: the ones a run is set up in.
    /// The DICOM details and the column names stay folded.
    pub open: &'static [&'static str],
    /// Command-line options that are not keys of the configuration.
    pub options: &'static [Opt],
}

/// A command-line option of a tool.
pub struct Opt {
    pub flag: &'static str,
    pub label: &'static str,
    pub tip: &'static str,
    /// `true`: the option takes a text (`--merge NAME`); `false`: a switch.
    pub takes_text: bool,
}

const FORCE: Opt = Opt {
    flag: "--force",
    label: "Overwrite existing output",
    tip: "Write over the files of an earlier run. Without it a tool leaves existing \
          output alone and says so.",
    takes_text: false,
};

pub const TOOLS: [Tool; 3] = [
    Tool {
        name: "prad-rti-gen",
        summary: "WEPL maps (*.txt) to RT Images, proton CT volumes (*.root) to CT series",
        template: include_str!("../../prad-rti-gen/prad-rti-gen.toml"),
        format: Format::Toml,
        extensions: &["txt", "root"],
        out_default: "next to each input",
        open: &["input", "image", "volume"],
        options: &[FORCE],
    },
    Tool {
        name: "radiograph-mlp",
        summary: "Particles of WEPLator ntuples (*.root) to proton radiographs: RT Images, PNG",
        template: include_str!("../../radiograph-mlp/radiograph-mlp.md"),
        format: Format::Markdown,
        extensions: &["root"],
        out_default: "next to each input",
        open: &["reconstruction", "projections", "cuts"],
        options: &[
            Opt {
                flag: "--png",
                label: "PNG picture",
                tip: "Also write a PNG picture of each radiograph (axes in cm, grey scale)",
                takes_text: false,
            },
            Opt {
                flag: "--txt",
                label: "Scan text",
                tip: "Also write each image as ROOT scan text (the RG_Output.txt of the macro)",
                takes_text: false,
            },
            Opt {
                flag: "--no-dicom",
                label: "No DICOM",
                tip: "Do not write the DICOM RT Images (with PNG and/or scan text)",
                takes_text: false,
            },
            Opt {
                flag: "--merge",
                label: "Merge into one, named",
                tip: "Put the particles of all input files into one image (or one set of \
                      projections) of this name: several beam energies of one scan, each in a \
                      file of its own. Empty: one image per file.",
                takes_text: true,
            },
            FORCE,
        ],
    },
    Tool {
        name: "pct-recon",
        summary: "Particles of WEPLator ntuples (*.root) to a proton CT volume as CT series",
        template: include_str!("../../pct-recon/pct-recon.md"),
        format: Format::Markdown,
        extensions: &["root"],
        out_default: "next to the first input",
        open: &["angles", "filter", "reconstruction"],
        options: &[Opt {
            label: "Replace earlier series",
            tip: "Replace the series of an earlier run into the same folder",
            ..FORCE
        }],
    },
];

/// Keys whose value is one of a few words: the tools read them into an
/// enum, and anything else is an error. The window offers just these.
pub const CHOICES: &[(&str, &str, &[&str])] = &[
    ("input", "wepl_unit", &["cm", "mm"]),
    ("image", "output_unit", &["mm", "cm"]),
    ("volume", "length_unit", &["cm", "mm"]),
    ("volume", "slice_axis", &["x", "y", "z"]),
    ("volume", "output", &["hu", "rsp"]),
    ("reconstruction", "algorithm", &["sart", "dv"]),
    ("reconstruction", "device", &["gpu", "cpu"]),
    ("reconstruction", "region", &["cylinder", "all"]),
    (
        "projections",
        "dicom_angle",
        &["patient_support", "gantry", "none"],
    ),
];

/// The words `[section] key` may be, if it is one of [`CHOICES`].
pub fn choices(section: &str, key: &str) -> Option<&'static [&'static str]> {
    CHOICES
        .iter()
        .find(|(s, k, _)| *s == section && *k == key)
        .map(|(_, _, c)| *c)
}

/// Keys that name a file, with the extensions of the file dialog.
pub fn file_key(section: &str, key: &str) -> Option<&'static [&'static str]> {
    (section == "tracker" && key == "geometry_file").then_some(&["md", "txt"][..])
}

impl Tool {
    /// The configuration file the window writes for a run, in the tool's
    /// own format.
    pub fn config_file_name(&self) -> String {
        match self.format {
            Format::Markdown => format!("{}.md", self.name),
            Format::Toml => format!("{}.toml", self.name),
        }
    }

    /// The arguments of a run: the settings file, the output folder, the
    /// options, then the inputs.
    pub fn args(&self, config: &Path, files: &Files) -> Vec<OsString> {
        let mut args: Vec<OsString> = vec!["--config".into(), config.into()];
        let out = files.out_dir.trim();
        if !out.is_empty() {
            args.push("--out-dir".into());
            args.push(out.into());
        }
        for opt in self.options {
            if opt.takes_text {
                let text = files.texts.get(opt.flag).map_or("", |t| t.trim());
                if !text.is_empty() {
                    args.push(opt.flag.into());
                    args.push(text.into());
                }
            } else if files.switches.get(opt.flag).copied().unwrap_or(false) {
                args.push(opt.flag.into());
            }
        }
        args.extend(files.inputs.iter().map(OsString::from));
        args
    }
}

/// What a run reads and where it writes, as the tab holds it.
#[derive(Debug, Default, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Files {
    pub inputs: Vec<PathBuf>,
    /// The output folder; empty: the tool's default.
    pub out_dir: String,
    /// Switches by flag.
    pub switches: std::collections::BTreeMap<String, bool>,
    /// Options with a text, by flag.
    pub texts: std::collections::BTreeMap<String, String>,
}

/// The executable of a tool: next to this program first - the installation
/// folder, cargo's target folder and the snap's `bin` all hold the tools
/// together - then on the `PATH`.
pub fn executable(name: &str) -> Option<PathBuf> {
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let beside = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(&file)));
    if let Some(p) = beside.filter(|p| p.is_file()) {
        return Some(p);
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(&file))
        .find(|p| p.is_file())
}

/// A command line to read and to paste into a shell: arguments with spaces
/// or quotes are quoted.
pub fn command_line(exe: &Path, args: &[OsString]) -> String {
    std::iter::once(exe.as_os_str())
        .chain(args.iter().map(OsString::as_os_str))
        .map(|a| {
            let a = a.to_string_lossy();
            if a.is_empty() || a.contains([' ', '\t', '"', '\'']) {
                format!("\"{}\"", a.replace('"', "\\\""))
            } else {
                a.into_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(name: &str) -> &'static Tool {
        TOOLS.iter().find(|t| t.name == name).unwrap()
    }

    #[test]
    fn the_command_line_has_the_settings_file_the_options_and_then_the_inputs() {
        let mut files = Files {
            inputs: vec![PathBuf::from("/data/scan 1.root"), "/data/b.root".into()],
            out_dir: "  /out  ".into(),
            ..Files::default()
        };
        files.switches.insert("--png".into(), true);
        files.switches.insert("--txt".into(), false);
        files.texts.insert("--merge".into(), " all ".into());
        let args = tool("radiograph-mlp").args(Path::new("/cfg/radiograph-mlp.md"), &files);
        let args: Vec<String> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            [
                "--config",
                "/cfg/radiograph-mlp.md",
                "--out-dir",
                "/out",
                "--png",
                "--merge",
                "all",
                "/data/scan 1.root",
                "/data/b.root"
            ]
        );
    }

    #[test]
    fn an_empty_output_folder_and_an_empty_text_option_are_left_out() {
        let files = Files {
            inputs: vec!["a.root".into()],
            texts: [("--merge".to_string(), "  ".to_string())].into(),
            ..Files::default()
        };
        let args = tool("radiograph-mlp").args(Path::new("c.md"), &files);
        assert_eq!(args, ["--config", "c.md", "a.root"].map(OsString::from));
    }

    #[test]
    fn an_argument_with_a_space_is_quoted_in_the_command_line() {
        let line = command_line(
            Path::new("pct-recon"),
            &["--config".into(), "C:\\My Data\\p.md".into(), "".into()],
        );
        assert_eq!(line, "pct-recon --config \"C:\\My Data\\p.md\" \"\"");
    }

    /// A choice list must hold the template's own value, or the window
    /// could not show the default; and it must name a key some tool has.
    #[test]
    fn every_choice_holds_the_default_of_its_key() {
        for (section, key, words) in CHOICES {
            let mut found = false;
            for t in &TOOLS {
                let table = rds_pct_core::config::parse(t.template, t.format).unwrap();
                let value = table
                    .get(*section)
                    .and_then(|s| s.get(*key))
                    .and_then(|v| v.as_str());
                if let Some(v) = value {
                    found = true;
                    assert!(
                        words.contains(&v),
                        "{}: [{section}] {key} = {v:?} is not among {words:?}",
                        t.name
                    );
                }
            }
            assert!(found, "no tool has [{section}] {key}");
        }
    }
}
