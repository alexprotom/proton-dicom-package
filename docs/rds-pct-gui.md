# rds-pct-gui

A window for the tools of the package. It does nothing a tool does not do
on the command line: it holds what a run needs - the input files, the
options and the settings of the configuration file - writes the settings to
a configuration file, starts the tool with it, and shows what the tool
prints.

```text
rds-pct-gui              # opens the window
rds-pct-gui --version
```

Without a prompt: on Windows the installer puts the window on the Start
menu and the desktop as *Rust DICOM Station - pCT package*; the snap puts
it in the applications menu as *Rust DICOM Station: pCT package*.

It looks like Rust DICOM Station: the same toolkit (egui), dark by default
(*View ▸ Appearance* for light), the same folding sections and forms.

## The window

```text
 File  View  Help
 [ prad-rti-gen ] [ radiograph-mlp ] [ pct-recon ]       <- a tab per tool
 ▾ Files            inputs, output folder, options
 Settings  from …   📂 Load…  💾 Save as…  ⟲ Defaults
 ▾ Angles           every key of the tool's configuration,
 ▾ Filter           one folding section per [section]
 ▸ Volume
 ─────────────────────────────────────────────────────
 Log                what the tool prints
 ─────────────────────────────────────────────────────
 ✔ Finished in 0:42                    [ ▶ Run pct-recon ]
```

**Files.** The input files and folders (a folder gives every input file in
it, as on the command line): *Add files…*, *Add folder…*, or drop them onto
the window. The output folder: empty is the tool's own default (next to
each input; for pct-recon next to the first). The options are the
command-line switches that are not configuration keys: `--force` for every
tool; `--png`, `--txt`, `--no-dicom` and `--merge NAME` for radiograph-mlp.

**Settings.** Every key of the tool's configuration file, section by
section, in the order of the file. They are read from the template the tool
itself has compiled in (the file `--init-config` writes), so the window
always offers exactly the keys of the tool it runs, at its defaults. Hover a
name for its explanation from the template and its default; hover a section
title for the text that introduces the section.

| value | edited as |
|---|---|
| a number | a field: click and type, or drag; the value shown is the value written |
| `true` / `false` | a tick box |
| one of a few words (`algorithm`, `device`, `output`, `slice_axis`, the units, …) | a list of those words |
| a text | a text field |
| a file (`geometry_file`) | a text field and 📂 to choose it |
| a list (`voxels`, `field_size_cm`, `hu_to_rsp`, …) | its TOML text, `[120, 120, 120]`, `[]` for none; ⚠ beside it when it is not TOML |

A value that is not the default has its name marked; ⟲ beside it puts the
default back, *⟲ Defaults* all of them.

The window checks no value itself - not a range, not a combination. The
tool does, when it starts, exactly as it checks a configuration file, and
says what is wrong in the log. Two things the window does refuse before a
run, because it cannot write them correctly: a list that is not TOML, and a
file or output folder written as a relative path (relative to what?).

**Load…** reads a configuration file of the tool - Markdown or TOML, by its
extension - over the defaults: a file only needs the keys it changes, as
for the tool. A key the tool does not have, or a value of the wrong type, is
left out and said in the log. A `geometry_file` the file names by a relative
path is taken from the folder of that file, as the tool would take it, and
shown as a full path.

**Save as…** writes the settings as a configuration file of the tool: every
key, with the explanations of the template. `.md` gives Markdown, anything
else TOML; the tools read both. `<tool> --config <that file>` runs the
same.

## Running

**▶ Run** (or F5) writes the settings to a configuration file, starts the
tool with it - the log's first line is the command - and shows what it
prints: standard error in amber, the progress line of pct-recon updated in
place. The bar at the bottom says why Run is not possible when it is not
(no input, a tool not found, a value that cannot be written), how long the
run takes, and how it ended. **⏹ Stop** ends the tool; what it has written
so far stays. *📋 Command* copies the command line of the next run, to run
it from a prompt or a script.

One tool runs at a time: a tool takes all processors but two, or the
graphics card. Closing the window while a tool runs asks first, and stops
the tool.

The tools are looked for next to `rds-pct-gui` - the installation folder,
cargo's `target/` folder and the snap hold them together - then on the
`PATH`.

## What the window keeps

Between two sessions the window keeps, in a folder of its own, the
settings, input files, output folder and options of every tab, the tab on
screen and the appearance:

| system | folder |
|---|---|
| Windows | `%LOCALAPPDATA%\RDS.pCT-package` |
| Linux | `~/.config/rust-dicom-station-pct-package` (`$XDG_CONFIG_HOME`; in the snap, the snap's own) |
| macOS | `~/Library/Application Support/RDS.pCT-package` |

`pct-recon.md`, `radiograph-mlp.md` and `prad-rti-gen.toml` there are the
settings of the tabs, in the tools' own formats, and the configuration file
the last run of each tool was given; `rds-pct-gui.toml` holds the rest.
*Help* names the folder. (Up to 0.6.0, as `pdp-gui`, the window kept them
in `ProtonDicomPackage` / `proton-dicom-package`; those are not read any
more - to keep them, copy the files across and rename `pdp-gui.toml` to
`rds-pct-gui.toml`.)
