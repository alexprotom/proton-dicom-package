//! radiograph-mlp - reconstruct proton radiographs from the list of
//! measured particles that WEPLator writes (a ROOT ntuple), placing every
//! particle where its most likely path crosses the image plane, and write
//! them as DICOM RT Images, PNG pictures, or both. A port of the ROOT macros
//! `Radiograph_MLP.C` (one radiograph) and `RotatingMovie.C` (one per angle
//! of a turning object) that uses every processor.
//!
//! Usage:
//!   radiograph-mlp WEPLator.root                   -> WEPLator.dcm next to the input
//!   radiograph-mlp WEPLator.root --png             -> WEPLator.dcm and WEPLator.png
//!   radiograph-mlp scan.root --angle-step 10 --deg-per-time 10
//!                                                  -> scan\scan_a000.dcm, scan_a010.dcm, ...
//!   radiograph-mlp scans\*.root -o out             -> one radiograph per file
//!   radiograph-mlp a.root b.root --merge lungs     -> all particles in one image, lungs.dcm
//!   radiograph-mlp W.root --geometry Geometry.md   -> beam and trackers from that file
//!   radiograph-mlp --convert-geometry Geometry.txt -> Geometry.md next to it
//!   radiograph-mlp --init-config                   -> write the radiograph-mlp.md template

mod config;
mod events;
mod font;
mod image;
mod png;

use clap::Parser;
use config::{Config, DicomAngle};
use events::{Counts, Input};
use image::{Axis, Grid, Radiograph};
use rds_pct_core::cuts;
use rds_pct_core::dicom::{self, Identity, SeriesContext};
use rds_pct_core::parallel;
use rds_pct_core::rtimage::{self, RtImage};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

/// This tool, as it names itself in the objects it writes.
const PRODUCT: dicom::Product = dicom::Product {
    name: env!("CARGO_PKG_NAME"),
    version: env!("CARGO_PKG_VERSION"),
    tag: "RADMLP",
};

#[derive(Parser)]
#[command(
    version,
    about = "Reconstruct proton radiographs from lists of measured particles (ROOT ntuples written \
             by WEPLator): every particle is placed where its most likely path crosses the image \
             plane. One radiograph per file, or one per angle of a turning object. Writes DICOM \
             RT Images and, on request, PNG pictures"
)]
struct Cli {
    /// Input .root files and/or folders (folders: all *.root files inside)
    #[arg(required_unless_present_any = ["init_config", "convert_geometry"])]
    inputs: Vec<PathBuf>,

    /// Output folder (default: next to each input file). Projections go
    /// into a folder of their own inside it, named after the input
    #[arg(short, long)]
    out_dir: Option<PathBuf>,

    /// Also write a PNG picture of each radiograph (axes in cm, grey scale)
    #[arg(long)]
    png: bool,

    /// Also write each image as ROOT scan text (the RG_Output.txt of the macro)
    #[arg(long)]
    txt: bool,

    /// Do not write the DICOM RT Images (with --png and/or --txt)
    #[arg(long)]
    no_dicom: bool,

    /// Put the particles of all input files into one image (or one set of
    /// projections), named NAME (several beam energies of one scan, each in
    /// a file of its own)
    #[arg(long, value_name = "NAME")]
    merge: Option<String>,

    /// Beam and tracker geometry from a Geometry.md, or a Geometry.txt of the
    /// reconstruction macros, instead of the [tracker] section of the configuration
    #[arg(long, value_name = "FILE")]
    geometry: Option<PathBuf>,

    /// Image width in pixels (default: reconstruction.columns)
    #[arg(long, value_name = "N")]
    columns: Option<u32>,

    /// Image height in pixels (default: reconstruction.rows)
    #[arg(long, value_name = "N")]
    rows: Option<u32>,

    /// Pixel size in cm (default: reconstruction.pixel_size_cm)
    #[arg(long, value_name = "CM")]
    pixel_size: Option<f64>,

    /// z of the image plane in cm (default: reconstruction.plane_cm)
    #[arg(long, value_name = "CM", allow_negative_numbers = true)]
    plane: Option<f64>,

    /// z of the middle of the object in cm (default: reconstruction.object_centre_cm)
    #[arg(long, value_name = "CM", allow_negative_numbers = true)]
    object_centre: Option<f64>,

    /// Use only the particles of this projection (value of the time column);
    /// may be given several times (default: reconstruction.time, which is all)
    #[arg(long, value_name = "T", allow_negative_numbers = true)]
    time: Vec<f64>,

    /// One radiograph per angle bin of DEG degrees; 0 = one radiograph of
    /// all particles (default: projections.step_deg)
    #[arg(long, value_name = "DEG")]
    angle_step: Option<f64>,

    /// Degrees per unit of the time column: angle = time x this - start
    /// (default: projections.deg_per_time)
    #[arg(long, value_name = "DEG", allow_negative_numbers = true)]
    deg_per_time: Option<f64>,

    /// Angle subtracted before the binning (default: projections.start_deg)
    #[arg(long, value_name = "DEG", allow_negative_numbers = true)]
    start_angle: Option<f64>,

    /// Statistical cut in standard deviations, 0 = none (default: cuts.sigma)
    #[arg(long, value_name = "SIGMA")]
    sigma_cut: Option<f64>,

    /// Size in cm of the cells of the cuts (default: cuts.cell_size_cm)
    #[arg(long, value_name = "CM")]
    cut_cell_size: Option<f64>,

    /// Choose the beam energies per cell: true or false (default: cuts.energy_layers)
    #[arg(long, value_name = "BOOL")]
    energy_layers: Option<bool>,

    /// Largest chi2 of a particle that is used (default: cuts.chi2_max)
    #[arg(long, value_name = "CHI2")]
    chi2_max: Option<f64>,

    /// Spread each hit over its tracker channel (see reconstruction.dither)
    #[arg(long)]
    dither: bool,

    /// Number of threads; 0 = all processors but two (default: reconstruction.threads)
    #[arg(long, value_name = "N")]
    threads: Option<u32>,

    /// Configuration file, Markdown (.md) or TOML (default: radiograph-mlp.md,
    /// config/radiograph-mlp.md, then the same as .toml, in the current
    /// folder, then next to the executable)
    #[arg(short, long)]
    config: Option<PathBuf>,

    /// Write the commented default configuration (Markdown) and exit
    #[arg(long, value_name = "FILE", num_args = 0..=1, default_missing_value = config::CONFIG_FILE_NAME)]
    init_config: Option<PathBuf>,

    /// Convert a Geometry.txt of the reconstruction macros into a
    /// Geometry.md (next to it, or in --out-dir) and exit
    #[arg(long, value_name = "FILE")]
    convert_geometry: Option<PathBuf>,

    /// Overwrite existing output files
    #[arg(short, long)]
    force: bool,
}

impl Cli {
    /// Lay the options over the configuration. What comes out is checked
    /// as a whole afterwards, whatever its source.
    fn apply(&self, cfg: &mut Config) -> Result<(), String> {
        if let Some(path) = &self.geometry {
            cfg.tracker = cfg
                .tracker
                .with_geometry_file(path)
                .map_err(|e| format!("--geometry: {e}"))?;
        }
        let r = &mut cfg.reconstruction;
        if let Some(v) = self.columns {
            r.columns = v;
        }
        if let Some(v) = self.rows {
            r.rows = v;
        }
        if let Some(v) = self.pixel_size {
            r.pixel_size_cm = v;
        }
        if let Some(v) = self.plane {
            r.plane_cm = v;
        }
        if let Some(v) = self.object_centre {
            r.object_centre_cm = v;
        }
        if !self.time.is_empty() {
            r.time = self.time.clone();
        }
        if self.dither {
            r.dither = true;
        }
        if let Some(v) = self.threads {
            r.threads = v;
        }
        let p = &mut cfg.projections;
        if let Some(v) = self.angle_step {
            p.step_deg = v;
        }
        if let Some(v) = self.deg_per_time {
            p.deg_per_time = v;
        }
        if let Some(v) = self.start_angle {
            p.start_deg = v;
        }
        let c = &mut cfg.cuts;
        if let Some(v) = self.sigma_cut {
            c.sigma = v;
        }
        if let Some(v) = self.cut_cell_size {
            c.cell_size_cm = v;
        }
        if let Some(v) = self.energy_layers {
            c.energy_layers = v;
        }
        if let Some(v) = self.chi2_max {
            c.chi2_max = v;
        }
        Ok(())
    }

    /// The kinds of file that are written, by extension.
    fn kinds(&self) -> Vec<&'static str> {
        let mut kinds = Vec::new();
        if !self.no_dicom {
            kinds.push("dcm");
        }
        if self.png {
            kinds.push("png");
        }
        if self.txt {
            kinds.push("txt");
        }
        kinds
    }
}

/// One job: its input files and where its radiographs go.
struct Job {
    inputs: Vec<PathBuf>,
    /// Output folder and name without extension.
    dir: PathBuf,
    stem: String,
}

impl Job {
    /// The file of the one radiograph of a job without projections.
    fn output(&self, extension: &str) -> PathBuf {
        self.dir.join(format!("{}.{extension}", self.stem))
    }

    /// The folder of the projections: named after the job.
    fn folder(&self) -> PathBuf {
        self.dir.join(&self.stem)
    }

    /// The name of the projection at `angle`, without extension.
    fn projection_stem(&self, angle: f64) -> String {
        format!("{}_a{}", self.stem, angle_text(angle))
    }

    /// What is shown for the inputs: the file, or the first and how many more.
    fn source(&self) -> String {
        match &self.inputs[..] {
            [one] => one.display().to_string(),
            [first, rest @ ..] => format!("{} and {} more", first.display(), rest.len()),
            [] => String::new(),
        }
    }
}

/// An angle as part of a file name: whole degrees with three digits, so
/// that the files sort by angle (`000`, `010`, `350`), and the decimals of
/// a step that is not whole (`002.5`).
fn angle_text(angle: f64) -> String {
    let rounded = (angle * 1e6).round() / 1e6;
    let text = format!("{rounded}");
    match text.split_once('.') {
        Some((whole, decimals)) => format!("{whole:0>3}.{decimals}"),
        None => format!("{text:0>3}"),
    }
}

/// Whether `name` is a file of a projection of `stem` with extension `kind`,
/// as [`Job::projection_stem`] names them.
fn is_projection_file(stem: &str, name: &str, kind: &str) -> bool {
    let Some(angle) = name
        .strip_prefix(stem)
        .and_then(|rest| rest.strip_prefix("_a"))
        .and_then(|rest| rest.strip_suffix(kind))
        .and_then(|rest| rest.strip_suffix('.'))
    else {
        return false;
    };
    let (whole, decimals) = angle.split_once('.').unwrap_or((angle, "0"));
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    digits(whole) && digits(decimals)
}

/// `_t0`, `_t0-1`: the selected projections as part of a file name, so
/// that the radiographs of several projections of one file do not
/// overwrite each other. Empty when all particles are used.
fn time_suffix(times: &[f64]) -> String {
    if times.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = times.iter().map(|t| format!("{t}")).collect();
    format!("_t{}", parts.join("-"))
}

/// The jobs of a run: one per input file, or one of all with `--merge`.
fn jobs(files: &[PathBuf], cli: &Cli, cfg: &Config) -> Result<Vec<Job>, String> {
    let folder = |input: &Path| match &cli.out_dir {
        Some(d) => d.clone(),
        None => match input.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => PathBuf::from("."),
        },
    };
    if let Some(name) = &cli.merge {
        // A name, not a path: where the file goes is --out-dir's business.
        if name.is_empty() || name.contains(['/', '\\']) || name == "." || name == ".." {
            return Err(format!(
                "--merge takes a file name without folder, not '{name}' (use --out-dir for the folder)"
            ));
        }
        return Ok(vec![Job {
            inputs: files.to_vec(),
            dir: folder(&files[0]),
            stem: name.clone(),
        }]);
    }
    let suffix = time_suffix(&cfg.reconstruction.time);
    Ok(files
        .iter()
        .map(|f| Job {
            inputs: vec![f.clone()],
            dir: folder(f),
            stem: format!(
                "{}{suffix}",
                f.file_stem().unwrap_or_default().to_string_lossy()
            ),
        })
        .collect())
}

/// One radiograph of a job: all its particles, or those of one angle bin.
struct Shot {
    /// Angle bin and its angle; `None` without projections.
    angle: Option<(u16, f64)>,
    /// Output name without extension.
    stem: String,
    radiograph: Radiograph,
    /// Particles of this radiograph in the image, before and after the cuts.
    before: usize,
    used: usize,
    energies: usize,
}

/// What was written of one radiograph, for the report.
struct Written {
    angle: Option<f64>,
    before: usize,
    used: usize,
    energies: usize,
    filled: usize,
    range_cm: (f64, f64),
    dicom: Option<rtimage::Summary>,
    picture: Option<png::Drawn>,
}

/// What a job was made of and what was written, for the report.
struct Done {
    counts: Counts,
    in_image: usize,
    written: Vec<Written>,
    /// Angle bins without particles, and with none left after the cuts.
    empty_bins: usize,
    emptied_by_cuts: usize,
    axis: Option<Axis>,
    /// Files of an earlier run that were removed (projections, --force).
    replaced: usize,
    seconds: f64,
}

/// The DICOM series of a job.
struct Series<'a> {
    context: &'a SeriesContext,
    number: i32,
}

/// Everything that is the same for all jobs of a run.
struct Run<'a> {
    cfg: &'a Config,
    cli: &'a Cli,
    threads: usize,
}

impl Run<'_> {
    fn projections(&self) -> bool {
        self.cfg.projections.enabled()
    }

    /// The output files of `job` that are already there.
    fn existing(&self, job: &Job) -> Result<Vec<PathBuf>, String> {
        let kinds = self.cli.kinds();
        if !self.projections() {
            return Ok(kinds
                .iter()
                .map(|k| job.output(k))
                .filter(|p| p.exists())
                .collect());
        }
        let folder = job.folder();
        if !folder.is_dir() {
            return Ok(Vec::new());
        }
        let mut found: Vec<PathBuf> = std::fs::read_dir(&folder)
            .map_err(|e| format!("{}: {e}", folder.display()))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.is_file()
                    && p.file_name().is_some_and(|n| {
                        let n = n.to_string_lossy();
                        kinds.iter().any(|k| is_projection_file(&job.stem, &n, k))
                    })
            })
            .collect();
        found.sort();
        Ok(found)
    }

    fn reconstruct(
        &self,
        job: &Job,
        instance_number: u32,
        series: &Series,
    ) -> Result<Done, String> {
        let cfg = self.cfg;
        let p = &cfg.projections;
        let started = Instant::now();

        let inputs = job
            .inputs
            .iter()
            .map(|p| Input::open(p, cfg).map_err(|e| format!("{}: {e}", p.display())))
            .collect::<Result<Vec<_>, _>>()?;
        let (events, counts) = events::trace(&inputs, cfg, self.threads)?;
        let in_image = events.len();

        // One group of particles per radiograph.
        let groups = if p.enabled() {
            events.by_bin(p.bins())
        } else {
            vec![(0, (0..events.len() as u32).collect())]
        };
        let empty_bins = if p.enabled() {
            p.bins() - groups.len()
        } else {
            0
        };

        // The cuts and the image of each radiograph. Many radiographs share
        // the threads among them; a single one gets them all.
        let grid = Grid::new(cfg);
        let n = groups.len();
        let (outer, inner) = if n > 1 {
            (self.threads.min(n), (self.threads / n).max(1))
        } else {
            (1, self.threads)
        };
        let cut_grid = cfg.cut_grid();
        let shots = parallel::run(
            n,
            outer,
            || (),
            |(), k| -> Result<Shot, String> {
                let (bin, subset) = &groups[k];
                let (selected, energies) =
                    cuts::select(&events.particles(), subset, &cut_grid, &cfg.cuts, inner)?;
                let angle = p.enabled().then(|| (*bin, p.angle_of(*bin)));
                Ok(Shot {
                    angle,
                    stem: match angle {
                        Some((_, a)) => job.projection_stem(a),
                        None => job.stem.clone(),
                    },
                    radiograph: Radiograph::from_events(&events, &selected, &grid),
                    before: subset.len(),
                    used: selected.len(),
                    energies,
                })
            },
        )?;
        // A scan can be gigabytes of particles: not kept while writing.
        drop(groups);
        drop(events);

        // A radiograph without a single particle is not a radiograph of
        // anything: the geometry, the projection or the cuts do not fit
        // the file. Say so instead of writing an empty image.
        let total = shots.len();
        let shots: Vec<Shot> = shots
            .into_iter()
            .filter(|s| s.radiograph.range().is_some())
            .collect();
        if shots.is_empty() {
            return Err(format!(
                "no particle is left for {}: {} read, {} in the image before the cuts ({})",
                if p.enabled() {
                    "any projection"
                } else {
                    "the image"
                },
                counts.read,
                in_image,
                dropped(&counts, in_image, 0)
            ));
        }
        let emptied_by_cuts = total - shots.len();

        // Projections are compared with each other: one grey scale for all.
        let png_window = match cfg.png.window_cm[..] {
            [low, high] => Some((low, high)),
            _ if p.enabled() => shots
                .iter()
                .filter_map(|s| s.radiograph.range())
                .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))),
            _ => None,
        };

        // The files of an earlier run go only now that the new ones are
        // ready: a set of projections must not keep angles of an old one.
        let mut replaced = 0;
        if p.enabled() {
            for old in self.existing(job)? {
                std::fs::remove_file(&old).map_err(|e| format!("{}: {e}", old.display()))?;
                replaced += 1;
            }
            let folder = job.folder();
            std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        }

        let files = parallel::run(
            shots.len(),
            self.threads,
            || (),
            |(), k| self.write(job, &shots[k], instance_number, series, png_window),
        )?;

        let axis = if p.enabled() && shots.len() > 1 {
            let radiographs: Vec<&Radiograph> = shots.iter().map(|s| &s.radiograph).collect();
            let rows = match p.axis_rows[..] {
                [first, last] => Some((first as usize, last as usize)),
                _ => None,
            };
            image::rotation_axis(&radiographs, rows)
        } else {
            None
        };

        let written = shots
            .iter()
            .zip(files)
            .map(|(s, (dicom, picture))| Written {
                angle: s.angle.map(|(_, a)| a),
                before: s.before,
                used: s.used,
                energies: s.energies,
                filled: s.radiograph.filled(),
                range_cm: s
                    .radiograph
                    .range()
                    .expect("only radiographs with particles"),
                dicom,
                picture,
            })
            .collect();
        Ok(Done {
            counts,
            in_image,
            written,
            empty_bins,
            emptied_by_cuts,
            axis,
            replaced,
            seconds: started.elapsed().as_secs_f64(),
        })
    }

    /// Write the files of one radiograph.
    fn write(
        &self,
        job: &Job,
        shot: &Shot,
        instance_number: u32,
        series: &Series,
        png_window: Option<(f64, f64)>,
    ) -> Result<(Option<rtimage::Summary>, Option<png::Drawn>), String> {
        let cfg = self.cfg;
        let ic = &cfg.image;
        let radiograph = &shot.radiograph;
        let path = |kind: &str| match shot.angle {
            Some(_) => job.folder().join(format!("{}.{kind}", shot.stem)),
            None => job.output(kind),
        };

        let mut dicom = None;
        if !self.cli.no_dicom {
            let factor = config::Unit::Cm.to_mm() / ic.output_unit.to_mm();
            let values =
                radiograph.dicom_values(ic.empty_value_cm, factor, ic.y_axis_up, ic.x_axis_right);
            let pixel_mm = radiograph.pixel_cm * config::Unit::Cm.to_mm();
            let base_label = if ic.rt_image_label.is_empty() {
                &job.stem
            } else {
                &ic.rt_image_label
            };
            // The label is 16 characters: the angle goes first, so that it
            // is not the part that is cut off.
            let label = match shot.angle {
                Some((_, a)) => format!("a{} {base_label}", angle_text(a)),
                None => base_label.clone(),
            };
            let mut geometry = cfg.geometry.clone();
            let mut derivation = format!(
                "WET map reconstructed by radiograph-mlp from the particles of {} ({} of the {} \
                 particles in the image used): most likely path, image plane at z = {} cm, \
                 {} x {} pixels of {} mm",
                describe_sources(&job.inputs),
                shot.used,
                shot.before,
                dicom::ds(cfg.reconstruction.plane_cm),
                radiograph.cols,
                radiograph.rows,
                dicom::ds(pixel_mm),
            );
            let instance = match shot.angle {
                Some((bin, angle)) => {
                    let p = &cfg.projections;
                    derivation.push_str(&format!(
                        "; projection at {} deg (angle = time x {} - {}, bins of {} deg)",
                        dicom::ds(angle),
                        dicom::ds(p.deg_per_time),
                        dicom::ds(p.start_deg),
                        dicom::ds(p.step_deg)
                    ));
                    let turned = |base: f64| (base + angle).rem_euclid(360.0);
                    match p.dicom_angle {
                        DicomAngle::PatientSupport => {
                            geometry.patient_support_angle_deg =
                                turned(geometry.patient_support_angle_deg);
                        }
                        DicomAngle::Gantry => {
                            geometry.gantry_angle_deg = turned(geometry.gantry_angle_deg);
                        }
                        DicomAngle::None => {}
                    }
                    u32::from(bin) + 1
                }
                None => instance_number,
            };
            dicom = Some(rtimage::write_rt_image(
                &RtImage {
                    rows: radiograph.rows,
                    cols: radiograph.cols,
                    values: &values,
                    unit: ic.output_unit,
                    rescale_slope: ic.rescale_slope,
                    rescale_type: &ic.rescale_type,
                    pixel_spacing_mm: [pixel_mm, pixel_mm],
                    position_mm: &ic.rt_image_position_mm,
                    window: &ic.window,
                    image_type: &ic.image_type,
                    conversion_type: &ic.conversion_type,
                    label: &label,
                    name: &ic.rt_image_name,
                    description: &ic.rt_image_description,
                    derivation: &derivation,
                    instance_number: instance,
                    series_number: series.number,
                    series_description: &cfg.study.series_description,
                    operator: &cfg.study.operator,
                    geometry: &geometry,
                },
                &Identity {
                    patient: &cfg.patient,
                    study: &cfg.study,
                    product: PRODUCT,
                },
                series.context,
                &path("dcm"),
            )?);
        }

        let mut picture = None;
        if self.cli.png {
            let p = &cfg.png;
            let title = match (p.title.is_empty(), shot.angle) {
                (true, _) => shot.stem.clone(),
                (false, Some((_, a))) => format!("{}, {} deg", p.title, dicom::ds(a)),
                (false, None) => p.title.clone(),
            };
            picture = Some(
                png::Figure {
                    radiograph,
                    title: &title,
                    colorbar_label: &p.colorbar_label,
                    window: png_window,
                    scale: p.scale as usize,
                    fill_holes: p.fill_holes,
                }
                .write(&path("png"))?,
            );
        }

        if self.cli.txt {
            let txt = path("txt");
            std::fs::write(&txt, radiograph.scan_text(ic.empty_value_cm))
                .map_err(|e| format!("writing {}: {e}", txt.display()))?;
        }
        Ok((dicom, picture))
    }
}

/// The input files by name, for the Derivation Description: a short text,
/// so only the first few.
fn describe_sources(inputs: &[PathBuf]) -> String {
    let name = |p: &PathBuf| {
        format!(
            "'{}'",
            p.file_name()
                .map(|f| f.to_string_lossy())
                .unwrap_or_default()
        )
    };
    let mut names: Vec<String> = inputs.iter().take(3).map(name).collect();
    if inputs.len() > 3 {
        names.push(format!("{} more files", inputs.len() - 3));
    }
    names.join(", ")
}

/// Why particles were dropped, the reasons that occurred.
fn dropped(n: &Counts, in_image: usize, used: usize) -> String {
    let reasons = [
        (n.chi2, "chi2"),
        (n.time, "of other projections"),
        (n.angle, "at angles no projection covers"),
        (n.wepl_range, "outside the WEPL range"),
        (n.beyond_range, "with a WEPL beyond their range"),
        (n.not_finite, "not finite"),
        (n.outside, "outside the image"),
        (
            in_image.saturating_sub(used) as u64,
            "by the statistical and energy cuts",
        ),
    ];
    let parts: Vec<String> = reasons
        .iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, why)| format!("{count} {why}"))
        .collect();
    if parts.is_empty() {
        "none dropped".into()
    } else {
        format!("dropped: {}", parts.join(", "))
    }
}

fn energies_text(n: usize) -> String {
    match n {
        0 => String::new(),
        1 => ", 1 beam energy".into(),
        n => format!(", {n} beam energies"),
    }
}

fn report(done: &Done, cfg: &Config) {
    let r = &cfg.reconstruction;
    let used: usize = done.written.iter().map(|w| w.used).sum();
    println!(
        "OK ({:.1} s)\n        {} particles read, {} used; {}",
        done.seconds,
        done.counts.read,
        used,
        dropped(&done.counts, done.in_image, used)
    );
    let range = done
        .written
        .iter()
        .map(|w| w.range_cm)
        .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
        .expect("a job writes at least one radiograph");
    let energies = done.written.iter().map(|w| w.energies).max().unwrap_or(0);
    let projections = cfg.projections.enabled();
    if projections {
        println!(
            "        {} projections in steps of {} deg, {} x {} px of {} mm, WET {:.3}..{:.3} cm{}",
            done.written.len(),
            cfg.projections.step_deg,
            r.columns,
            r.rows,
            r.pixel_size_cm * 10.0,
            range.0,
            range.1,
            energies_text(energies)
        );
        for w in &done.written {
            println!(
                "          a{}: {} of {} particles used, {} px with particles, WET {:.3}..{:.3} cm",
                angle_text(w.angle.unwrap_or(0.0)),
                w.used,
                w.before,
                w.filled,
                w.range_cm.0,
                w.range_cm.1
            );
        }
    } else {
        let w = &done.written[0];
        println!(
            "        {} x {} px of {} mm, {} of them with particles, WET {:.3}..{:.3} cm{}",
            r.columns,
            r.rows,
            r.pixel_size_cm * 10.0,
            w.filled,
            w.range_cm.0,
            w.range_cm.1,
            energies_text(w.energies)
        );
    }

    let summaries: Vec<&rtimage::Summary> = done
        .written
        .iter()
        .filter_map(|w| w.dicom.as_ref())
        .collect();
    if !summaries.is_empty() {
        let u = cfg.image.output_unit.name();
        let min = summaries
            .iter()
            .map(|s| s.min)
            .fold(f64::INFINITY, f64::min);
        let max = summaries
            .iter()
            .map(|s| s.max)
            .fold(f64::NEG_INFINITY, f64::max);
        let slope = summaries.iter().map(|s| s.slope).fold(0.0, f64::max);
        println!(
            "        DICOM: {}WET {min:.3}..{max:.3} {u}, {slope} {u} per pixel value",
            if projections {
                format!("{} RT Images, ", summaries.len())
            } else {
                String::new()
            }
        );
        if summaries.iter().any(|s| s.slope_increased) {
            println!("        warning: rescale_slope raised to {slope} {u} to fit 16 bits");
        }
        let clipped: usize = summaries.iter().map(|s| s.clipped_negative).sum();
        if clipped > 0 {
            println!("        warning: {clipped} negative values clipped to 0");
        }
    }
    let pictures: Vec<&png::Drawn> = done
        .written
        .iter()
        .filter_map(|w| w.picture.as_ref())
        .collect();
    if let Some(p) = pictures.first() {
        let holes: usize = pictures.iter().map(|p| p.holes_filled).sum();
        println!(
            "        picture{}: {} x {} px, black {:.3} cm to white {:.3} cm{}{}",
            if pictures.len() > 1 { "s" } else { "" },
            p.width,
            p.height,
            p.window.0,
            p.window.1,
            if pictures.len() > 1 {
                ", the same for all"
            } else {
                ""
            },
            match holes {
                0 => String::new(),
                1 => ", 1 empty pixel shown as the mean of its neighbours".into(),
                n => format!(", {n} empty pixels shown as the mean of their neighbours"),
            }
        );
    }
    if let Some(a) = &done.axis {
        println!(
            "        rotation axis at x = {:.4} cm: mean over {} rows, single rows {:.4}..{:.4} cm",
            a.x_cm, a.rows, a.spread_cm.0, a.spread_cm.1
        );
    }
    if done.empty_bins > 0 {
        println!(
            "        note: {} of {} angle bins have no particles and are not written",
            done.empty_bins,
            cfg.projections.bins()
        );
    }
    if done.emptied_by_cuts > 0 {
        println!(
            "        note: {} projections have no particle left after the cuts and are not written",
            done.emptied_by_cuts
        );
    }
    if done.replaced > 0 {
        println!(
            "        note: {} files of an earlier run replaced",
            done.replaced
        );
    }
}

/// `--init-config`: the Markdown template.
fn init_config(path: &Path, force: bool) -> Result<(), String> {
    if rds_pct_core::config::Format::of(path) != rds_pct_core::config::Format::Markdown {
        return Err(format!(
            "the template is Markdown: give --init-config a name ending in .md, not {}",
            path.display()
        ));
    }
    if path.exists() && !force {
        return Err(format!(
            "{} already exists (use --force to overwrite)",
            path.display()
        ));
    }
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(path, config::DEFAULT_CONFIG).map_err(|e| format!("{}: {e}", path.display()))?;
    println!("Wrote default configuration to {}", path.display());
    Ok(())
}

/// `--convert-geometry`: a Geometry.txt as Geometry.md.
fn convert_geometry(source: &Path, out_dir: Option<&Path>, force: bool) -> Result<PathBuf, String> {
    if rds_pct_core::config::Format::of(source) == rds_pct_core::config::Format::Markdown {
        return Err(format!(
            "{} is Markdown already; --convert-geometry reads a Geometry.txt",
            source.display()
        ));
    }
    let tracker = Config::default_config().tracker.with_geometry_txt(source)?;
    let out = match out_dir {
        Some(d) => {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
            d.join("Geometry.md")
        }
        None => source.with_file_name("Geometry.md"),
    };
    if out.exists() && !force {
        return Err(format!(
            "{} already exists (use --force to overwrite)",
            out.display()
        ));
    }
    let name = source
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default();
    let text = config::geometry_markdown(
        &tracker,
        &format!("`{name}` (converted by radiograph-mlp)"),
        "radiograph-mlp",
    );
    std::fs::write(&out, text).map_err(|e| format!("{}: {e}", out.display()))?;
    println!("Wrote {} from {}", out.display(), source.display());
    Ok(out)
}

fn run(cli: Cli) -> Result<usize, String> {
    if let Some(path) = &cli.init_config {
        init_config(path, cli.force)?;
        return Ok(0);
    }
    if let Some(source) = &cli.convert_geometry {
        convert_geometry(source, cli.out_dir.as_deref(), cli.force)?;
        return Ok(0);
    }
    if cli.no_dicom && !cli.png && !cli.txt {
        return Err("--no-dicom leaves nothing to write: add --png and/or --txt".into());
    }

    let (mut cfg, source, base) = match cli.config.clone().or_else(Config::locate) {
        Some(p) => {
            println!("Config : {}", p.display());
            let base = match p.parent() {
                Some(d) if !d.as_os_str().is_empty() => d.to_path_buf(),
                _ => PathBuf::from("."),
            };
            (Config::load(&p)?, format!("config {}", p.display()), base)
        }
        None => {
            println!("Config : built-in defaults (run with --init-config to create a file)");
            (
                Config::default_config(),
                "options".to_string(),
                PathBuf::from("."),
            )
        }
    };
    let geometry_from = cfg
        .apply_geometry_file(&base)
        .map_err(|e| format!("{source}: {e}"))?;
    cli.apply(&mut cfg)?;
    let geometry_from = cli.geometry.clone().or(geometry_from);
    cfg.validate().map_err(|e| format!("{source}: {e}"))?;

    let files = rds_pct_core::inputs::collect(&cli.inputs, &["root"])?;
    if files.is_empty() {
        return Err("no input files".into());
    }
    let threads = parallel::thread_count(cfg.reconstruction.threads as usize);
    let (r, t, c, p) = (
        &cfg.reconstruction,
        &cfg.tracker,
        &cfg.cuts,
        &cfg.projections,
    );
    println!(
        "         Image: {} x {} px of {} cm, plane at z = {} cm, object centred at z = {} cm{}",
        r.columns,
        r.rows,
        r.pixel_size_cm,
        r.plane_cm,
        r.object_centre_cm,
        match r.time[..] {
            [] => String::new(),
            _ => format!(" | projections t = {:?}", r.time),
        }
    );
    if p.enabled() {
        println!(
            "         Projections: {} bins of {} deg, angle = time x {} - {} deg | DICOM angle: {}",
            p.bins(),
            p.step_deg,
            p.deg_per_time,
            p.start_deg,
            match p.dicom_angle {
                DicomAngle::PatientSupport => "patient support",
                DicomAngle::Gantry => "gantry",
                DicomAngle::None => "none",
            }
        );
    }
    println!(
        "         Trackers at z = {} and {} cm, offsets {:?} and {:?} cm | source at {} (x) and {} (y) cm{}",
        t.upstream_z_cm,
        t.downstream_z_cm,
        t.upstream_offset_cm,
        t.downstream_offset_cm,
        t.source_distance_x_cm,
        t.source_distance_y_cm,
        match &geometry_from {
            Some(p) => format!(" | from {}", p.display()),
            None => String::new(),
        }
    );
    println!(
        "         Cuts: chi2 <= {}, {}, energy layers {} | {} thread{}",
        c.chi2_max,
        if c.sigma > 0.0 {
            format!("{} sigma in cells of {} cm", c.sigma, c.cell_size_cm)
        } else {
            "no statistical cut".into()
        },
        if c.energy_layers { "on" } else { "off" },
        threads,
        if threads == 1 { "" } else { "s" }
    );

    let jobs = jobs(&files, &cli, &cfg)?;
    if let Some(d) = &cli.out_dir {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let ctx = SeriesContext::new(&cfg.study);
    let run = Run {
        cfg: &cfg,
        cli: &cli,
        threads,
    };
    let kinds: Vec<String> = cli.kinds().iter().map(|k| format!(".{k}")).collect();

    let mut ok = 0;
    let mut failed = 0;
    let mut instance_number = 0;
    for (i, job) in jobs.iter().enumerate() {
        let target = if run.projections() {
            format!(
                "{}{} ({}, one per angle)",
                job.folder().display(),
                std::path::MAIN_SEPARATOR,
                kinds.join(", ")
            )
        } else {
            let outputs: Vec<String> = cli
                .kinds()
                .iter()
                .map(|k| job.output(k).display().to_string())
                .collect();
            outputs.join(", ")
        };
        print!(
            "[{}/{}] {} -> {target} ... ",
            i + 1,
            jobs.len(),
            job.source()
        );
        let _ = std::io::stdout().flush();
        // The instance number counts the radiographs of the run, written
        // or not, so that a run over the same files numbers them alike.
        // Projections are a series per job, numbered by angle.
        instance_number += 1;
        let job_series;
        let series = if run.projections() {
            job_series = SeriesContext {
                study_uid: ctx.study_uid.clone(),
                series_uid: if i == 0 {
                    ctx.series_uid.clone()
                } else {
                    dicom::new_uid()
                },
                frame_of_reference_uid: ctx.frame_of_reference_uid.clone(),
                date: ctx.date.clone(),
                time: ctx.time.clone(),
            };
            Series {
                context: &job_series,
                number: cfg.study.series_number.saturating_add(i as i32),
            }
        } else {
            Series {
                context: &ctx,
                number: cfg.study.series_number,
            }
        };
        let existing = match run.existing(job) {
            Ok(e) => e,
            Err(e) => {
                failed += 1;
                println!("FAILED\n        {e}");
                continue;
            }
        };
        if let Some(first) = existing.first().filter(|_| !cli.force) {
            println!(
                "skipped ({} exists{}, use --force)",
                first.display(),
                match existing.len() {
                    1 => String::new(),
                    n => format!(" and {} more", n - 1),
                }
            );
            continue;
        }
        match run.reconstruct(job, instance_number, &series) {
            Ok(done) => {
                ok += 1;
                report(&done, &cfg);
                if run.projections() && !cli.no_dicom {
                    println!(
                        "        series {}: {}",
                        series.number, series.context.series_uid
                    );
                }
            }
            Err(e) => {
                failed += 1;
                println!("FAILED\n        {e}");
            }
        }
    }
    println!(
        "\nDone: {ok} written, {failed} failed. Study UID {}",
        ctx.study_uid
    );
    if !cli.no_dicom && !run.projections() {
        println!(
            "                                Series UID {}",
            ctx.series_uid
        );
    }
    if failed > 0 {
        return Err(format!("{failed} job(s) failed"));
    }
    Ok(ok)
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(_) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cli(args: &[&str]) -> Cli {
        Cli::try_parse_from(std::iter::once("radiograph-mlp").chain(args.iter().copied())).unwrap()
    }

    #[test]
    fn the_cli_definition_is_consistent() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }

    #[test]
    fn options_override_the_configuration_and_are_checked_with_it() {
        let mut cfg = Config::default_config();
        cli(&[
            "a.root",
            "--columns",
            "120",
            "--rows",
            "80",
            "--pixel-size",
            "0.2",
            "--plane",
            "-3.5",
            "--object-centre",
            "-1",
            "--time",
            "0",
            "--time",
            "2",
            "--sigma-cut",
            "2.5",
            "--cut-cell-size",
            "0.3",
            "--energy-layers",
            "false",
            "--chi2-max",
            "4",
            "--dither",
            "--angle-step",
            "10",
            "--deg-per-time",
            "-10",
            "--start-angle",
            "-5",
            "--threads",
            "6",
        ])
        .apply(&mut cfg)
        .unwrap();
        let (r, c, p) = (&cfg.reconstruction, &cfg.cuts, &cfg.projections);
        assert_eq!((r.columns, r.rows, r.pixel_size_cm), (120, 80, 0.2));
        assert_eq!((r.plane_cm, r.object_centre_cm), (-3.5, -1.0));
        assert_eq!(r.time, [0.0, 2.0]);
        assert!(r.dither);
        assert_eq!(r.threads, 6);
        assert_eq!((c.sigma, c.cell_size_cm, c.chi2_max), (2.5, 0.3, 4.0));
        assert!(!c.energy_layers);
        assert_eq!(
            (p.step_deg, p.deg_per_time, p.start_deg),
            (10.0, -10.0, -5.0)
        );
        cfg.validate().unwrap();

        // Nothing given: the configuration stays as it is.
        let mut same = Config::default_config();
        cli(&["a.root"]).apply(&mut same).unwrap();
        assert_eq!(same.reconstruction.columns, 400);
        assert!(same.cuts.energy_layers && !same.reconstruction.dither);
        assert_eq!(same.reconstruction.threads, 0);
        assert!(!same.projections.enabled());

        // An option is checked like the key it stands for.
        let mut bad = Config::default_config();
        cli(&["a.root", "--pixel-size", "0"])
            .apply(&mut bad)
            .unwrap();
        assert!(
            bad.validate()
                .unwrap_err()
                .contains("reconstruction.pixel_size_cm")
        );
    }

    #[test]
    fn every_file_gets_a_radiograph_named_after_it() {
        let cfg = Config::default_config();
        let files = [Path::new("data").join("a.root"), PathBuf::from("b.root")];
        let j = jobs(&files, &cli(&["x"]), &cfg).unwrap();
        assert_eq!(j.len(), 2);
        assert_eq!(j[0].output("dcm"), Path::new("data").join("a.dcm"));
        assert_eq!(j[1].output("png"), Path::new(".").join("b.png"));
        assert_eq!(j[0].inputs, [files[0].clone()]);

        let j = jobs(&files, &cli(&["x", "-o", "out"]), &cfg).unwrap();
        assert_eq!(j[0].output("dcm"), Path::new("out").join("a.dcm"));
        assert_eq!(j[1].output("txt"), Path::new("out").join("b.txt"));
    }

    #[test]
    fn projections_go_into_a_folder_named_after_the_file_with_the_angle_in_their_name() {
        let cfg = Config::default_config();
        let files = [Path::new("data").join("scan.root")];
        let j = &jobs(&files, &cli(&["x", "-o", "out"]), &cfg).unwrap()[0];
        assert_eq!(j.folder(), Path::new("out").join("scan"));
        assert_eq!(j.projection_stem(0.0), "scan_a000");
        assert_eq!(j.projection_stem(90.0), "scan_a090");
        assert_eq!(j.projection_stem(350.0), "scan_a350");
        assert_eq!(j.projection_stem(2.5), "scan_a002.5");
        // 0.1 x 3 is not 0.3 in binary; the name is.
        assert_eq!(j.projection_stem(0.1 * 3.0), "scan_a000.3");
    }

    #[test]
    fn files_of_projections_are_recognised_by_their_name() {
        for name in ["scan_a000.dcm", "scan_a350.dcm", "scan_a002.5.dcm"] {
            assert!(is_projection_file("scan", name, "dcm"), "{name}");
        }
        for name in [
            "scan_a000.png",
            "scan_a.dcm",
            "scan_a0x0.dcm",
            "scan_b000.dcm",
            "scan.dcm",
            "scan_a002..dcm",
            "other_a000.dcm",
            "scan_a000_t1.dcm",
        ] {
            assert!(!is_projection_file("scan", name, "dcm"), "{name}");
        }
        // The stem of a file whose name has a number of its own.
        assert!(is_projection_file(
            "WEPLator_10deg_rotation",
            "WEPLator_10deg_rotation_a010.png",
            "png"
        ));
    }

    #[test]
    fn a_selected_projection_is_part_of_the_file_name() {
        let mut cfg = Config::default_config();
        cfg.reconstruction.time = vec![3.0];
        let files = [PathBuf::from("W.root")];
        let j = jobs(&files, &cli(&["x"]), &cfg).unwrap();
        assert_eq!(j[0].stem, "W_t3");
        assert_eq!(time_suffix(&[0.0, 1.0]), "_t0-1");
        assert_eq!(time_suffix(&[1.5]), "_t1.5");
        assert_eq!(time_suffix(&[]), "");
    }

    #[test]
    fn merged_files_make_one_radiograph_with_the_given_name() {
        let cfg = Config::default_config();
        let files = [
            Path::new("scan").join("175mev.root"),
            Path::new("scan").join("190mev.root"),
        ];
        let j = jobs(&files, &cli(&["x", "--merge", "lungs"]), &cfg).unwrap();
        assert_eq!(j.len(), 1);
        assert_eq!(j[0].inputs.len(), 2);
        assert_eq!(j[0].output("dcm"), Path::new("scan").join("lungs.dcm"));
        assert!(j[0].source().contains("175mev.root") && j[0].source().contains("1 more"));

        for bad in ["", "a/b", "..\\b", ".."] {
            let err = jobs(&files, &cli(&["x", "--merge", bad]), &cfg)
                .err()
                .unwrap();
            assert!(err.contains("--merge"), "{bad}: {err}");
        }
    }

    #[test]
    fn the_report_names_only_the_reasons_that_occurred() {
        let n = Counts {
            read: 100,
            chi2: 3,
            angle: 2,
            outside: 7,
            ..Counts::default()
        };
        assert_eq!(
            dropped(&n, 90, 80),
            "dropped: 3 chi2, 2 at angles no projection covers, 7 outside the image, \
             10 by the statistical and energy cuts"
        );
        assert_eq!(dropped(&Counts::default(), 5, 5), "none dropped");
    }

    #[test]
    fn the_derivation_names_a_few_files_and_counts_the_rest() {
        let files: Vec<PathBuf> = (0..5)
            .map(|i| PathBuf::from(format!("d/f{i}.root")))
            .collect();
        assert_eq!(describe_sources(&files[..1]), "'f0.root'");
        assert_eq!(
            describe_sources(&files),
            "'f0.root', 'f1.root', 'f2.root', 2 more files"
        );
    }
}
