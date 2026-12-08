//! radiograph-mlp - reconstruct a proton radiograph from the list of
//! measured particles that WEPLator writes (a ROOT ntuple), placing every
//! particle where its most likely path crosses the image plane, and write
//! it as a DICOM RT Image, a PNG picture, or both. A port of the ROOT macro
//! `Radiograph_MLP.C` that uses every processor.
//!
//! Usage:
//!   radiograph-mlp WEPLator.root                   -> WEPLator.dcm next to the input
//!   radiograph-mlp WEPLator.root --png             -> WEPLator.dcm and WEPLator.png
//!   radiograph-mlp scans\*.root -o out             -> one radiograph per file
//!   radiograph-mlp a.root b.root --merge lungs     -> all particles in one image, lungs.dcm
//!   radiograph-mlp W.root --geometry Geometry.txt  -> beam and trackers from the macros' file
//!   radiograph-mlp --init-config                   -> write radiograph-mlp.toml template

mod config;
mod cuts;
mod events;
mod font;
mod image;
mod parallel;
mod physics;
mod png;
mod range_table;

use clap::Parser;
use config::Config;
use events::{Counts, Input};
use image::{Grid, Radiograph};
use pdp_core::dicom::{self, Identity, SeriesContext};
use pdp_core::rtimage::{self, RtImage};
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
             plane. Writes a DICOM RT Image and, on request, a PNG picture"
)]
struct Cli {
    /// Input .root files and/or folders (folders: all *.root files inside)
    #[arg(required_unless_present = "init_config")]
    inputs: Vec<PathBuf>,

    /// Output folder (default: next to each input file)
    #[arg(short, long)]
    out_dir: Option<PathBuf>,

    /// Also write a PNG picture of the radiograph (axes in cm, grey scale)
    #[arg(long)]
    png: bool,

    /// Also write the image as ROOT scan text (the RG_Output.txt of the macro)
    #[arg(long)]
    txt: bool,

    /// Do not write the DICOM RT Image (with --png and/or --txt)
    #[arg(long)]
    no_dicom: bool,

    /// Put the particles of all input files into one image, written as NAME.dcm
    /// (several beam energies of one scan, each in a file of its own)
    #[arg(long, value_name = "NAME")]
    merge: Option<String>,

    /// Beam and tracker geometry from a Geometry.txt of the reconstruction
    /// macros, instead of the [tracker] section of the configuration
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

    /// Number of threads; 0 = one per processor
    #[arg(long, value_name = "N", default_value_t = 0)]
    threads: usize,

    /// Configuration file (default: ./radiograph-mlp.toml, then next to the executable)
    #[arg(short, long)]
    config: Option<PathBuf>,

    /// Write a commented default configuration file and exit
    #[arg(long, value_name = "FILE", num_args = 0..=1, default_missing_value = config::CONFIG_FILE_NAME)]
    init_config: Option<PathBuf>,

    /// Overwrite existing output files
    #[arg(short, long)]
    force: bool,
}

impl Cli {
    /// Lay the options over the configuration. What comes out is checked
    /// as a whole afterwards, whatever its source.
    fn apply(&self, cfg: &mut Config) -> Result<(), String> {
        if let Some(path) = &self.geometry {
            cfg.tracker = cfg.tracker.with_geometry_txt(path)?;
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
}

/// One radiograph to make: its input files and where it goes.
struct Job {
    inputs: Vec<PathBuf>,
    /// Output folder and file name without extension.
    dir: PathBuf,
    stem: String,
}

impl Job {
    fn output(&self, extension: &str) -> PathBuf {
        self.dir.join(format!("{}.{extension}", self.stem))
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

/// The radiographs of a run: one per input file, or one of all with `--merge`.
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

/// What a radiograph was made of and what was written, for the report.
struct Done {
    counts: Counts,
    in_image: usize,
    used: usize,
    energies: usize,
    filled: usize,
    range_cm: (f64, f64),
    dicom: Option<rtimage::Summary>,
    picture: Option<png::Drawn>,
    seconds: f64,
}

/// Everything that is the same for all radiographs of a run.
struct Run<'a> {
    cfg: &'a Config,
    ctx: &'a SeriesContext,
    cli: &'a Cli,
    threads: usize,
}

impl Run<'_> {
    /// The output files of `job`, in the order they are written.
    fn outputs(&self, job: &Job) -> Vec<PathBuf> {
        let mut out = Vec::new();
        if !self.cli.no_dicom {
            out.push(job.output("dcm"));
        }
        if self.cli.png {
            out.push(job.output("png"));
        }
        if self.cli.txt {
            out.push(job.output("txt"));
        }
        out
    }

    fn reconstruct(&self, job: &Job, instance_number: u32) -> Result<Done, String> {
        let cfg = self.cfg;
        let started = Instant::now();

        let inputs = job
            .inputs
            .iter()
            .map(|p| Input::open(p, cfg).map_err(|e| format!("{}: {e}", p.display())))
            .collect::<Result<Vec<_>, _>>()?;
        let (events, counts) = events::trace(&inputs, cfg, self.threads)?;
        let (selected, energies) = cuts::select(&events, cfg, self.threads)?;
        let radiograph = Radiograph::from_events(&events, &selected, &Grid::new(cfg));

        // An image without a single particle is not a radiograph of
        // anything: the geometry, the projection or the cuts do not fit
        // the file. Say so instead of writing an empty image.
        let Some(range_cm) = radiograph.range() else {
            return Err(format!(
                "no particle is left for the image: {} read, {} in the image before the cuts \
                 ({})",
                counts.read,
                events.len(),
                dropped(&counts, events.len(), selected.len())
            ));
        };

        let ic = &cfg.image;
        let mut dicom = None;
        if !self.cli.no_dicom {
            let factor = config::Unit::Cm.to_mm() / ic.output_unit.to_mm();
            let values =
                radiograph.dicom_values(ic.empty_value_cm, factor, ic.y_axis_up, ic.x_axis_right);
            let pixel_mm = radiograph.pixel_cm * config::Unit::Cm.to_mm();
            let label = if ic.rt_image_label.is_empty() {
                &job.stem
            } else {
                &ic.rt_image_label
            };
            let derivation = format!(
                "WET map reconstructed by radiograph-mlp from the particles of {} ({} of {} \
                 used): most likely path, image plane at z = {} cm, {} x {} pixels of {} mm",
                describe_sources(&job.inputs),
                selected.len(),
                counts.read,
                dicom::ds(cfg.reconstruction.plane_cm),
                radiograph.cols,
                radiograph.rows,
                dicom::ds(pixel_mm),
            );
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
                    label,
                    name: &ic.rt_image_name,
                    description: &ic.rt_image_description,
                    derivation: &derivation,
                    instance_number,
                    series_number: cfg.study.series_number,
                    series_description: &cfg.study.series_description,
                    operator: &cfg.study.operator,
                    geometry: &cfg.geometry,
                },
                &Identity {
                    patient: &cfg.patient,
                    study: &cfg.study,
                    product: PRODUCT,
                },
                self.ctx,
                &job.output("dcm"),
            )?);
        }

        let mut picture = None;
        if self.cli.png {
            let p = &cfg.png;
            let title = if p.title.is_empty() {
                &job.stem
            } else {
                &p.title
            };
            picture = Some(
                png::Figure {
                    radiograph: &radiograph,
                    title,
                    colorbar_label: &p.colorbar_label,
                    window: match p.window_cm[..] {
                        [low, high] => Some((low, high)),
                        _ => None,
                    },
                    scale: p.scale as usize,
                    fill_holes: p.fill_holes,
                }
                .write(&job.output("png"))?,
            );
        }

        if self.cli.txt {
            let path = job.output("txt");
            std::fs::write(&path, radiograph.scan_text(ic.empty_value_cm))
                .map_err(|e| format!("writing {}: {e}", path.display()))?;
        }

        Ok(Done {
            counts,
            in_image: events.len(),
            used: selected.len(),
            energies,
            filled: radiograph.filled(),
            range_cm,
            dicom,
            picture,
            seconds: started.elapsed().as_secs_f64(),
        })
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
        (n.wepl_range, "outside the WEPL range"),
        (n.beyond_range, "with a WEPL beyond their range"),
        (n.not_finite, "not finite"),
        (n.outside, "outside the image"),
        (
            (in_image - used) as u64,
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

fn report(done: &Done, cfg: &Config) {
    let r = &cfg.reconstruction;
    println!(
        "OK ({:.1} s)\n        {} particles read, {} used; {}",
        done.seconds,
        done.counts.read,
        done.used,
        dropped(&done.counts, done.in_image, done.used)
    );
    println!(
        "        {} x {} px of {} mm, {} of them with particles, WET {:.3}..{:.3} cm{}",
        r.columns,
        r.rows,
        r.pixel_size_cm * 10.0,
        done.filled,
        done.range_cm.0,
        done.range_cm.1,
        match done.energies {
            0 => String::new(),
            1 => ", 1 beam energy".into(),
            n => format!(", {n} beam energies"),
        }
    );
    if let Some(s) = &done.dicom {
        let u = cfg.image.output_unit.name();
        println!(
            "        DICOM: WET {:.3}..{:.3} {u}, {} {u} per pixel value",
            s.min, s.max, s.slope
        );
        if s.slope_increased {
            println!(
                "        warning: rescale_slope raised to {} {u} to fit 16 bits",
                s.slope
            );
        }
        if s.clipped_negative > 0 {
            println!(
                "        warning: {} negative values clipped to 0",
                s.clipped_negative
            );
        }
    }
    if let Some(p) = &done.picture {
        println!(
            "        picture: {} x {} px, black {:.3} cm to white {:.3} cm{}",
            p.width,
            p.height,
            p.window.0,
            p.window.1,
            match p.holes_filled {
                0 => String::new(),
                1 => ", 1 empty pixel shown as the mean of its neighbours".into(),
                n => format!(", {n} empty pixels shown as the mean of their neighbours"),
            }
        );
    }
}

fn run(cli: Cli) -> Result<usize, String> {
    if let Some(path) = &cli.init_config {
        if path.exists() && !cli.force {
            return Err(format!(
                "{} already exists (use --force to overwrite)",
                path.display()
            ));
        }
        std::fs::write(path, config::DEFAULT_CONFIG)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        println!("Wrote default configuration to {}", path.display());
        return Ok(0);
    }
    if cli.no_dicom && !cli.png && !cli.txt {
        return Err("--no-dicom leaves nothing to write: add --png and/or --txt".into());
    }

    let (mut cfg, source) = match cli.config.clone().or_else(Config::locate) {
        Some(p) => {
            println!("Config : {}", p.display());
            (Config::load(&p)?, format!("config {}", p.display()))
        }
        None => {
            println!("Config : built-in defaults (run with --init-config to create a file)");
            (Config::default_config(), "options".to_string())
        }
    };
    cli.apply(&mut cfg)?;
    cfg.validate().map_err(|e| format!("{source}: {e}"))?;

    let files = pdp_core::inputs::collect(&cli.inputs, &["root"])?;
    if files.is_empty() {
        return Err("no input files".into());
    }
    let threads = parallel::thread_count(cli.threads);
    let (r, t, c) = (&cfg.reconstruction, &cfg.tracker, &cfg.cuts);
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
    println!(
        "         Trackers at z = {} and {} cm, offsets {:?} and {:?} cm | source at {} (x) and {} (y) cm{}",
        t.upstream_z_cm,
        t.downstream_z_cm,
        t.upstream_offset_cm,
        t.downstream_offset_cm,
        t.source_distance_x_cm,
        t.source_distance_y_cm,
        match &cli.geometry {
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
        ctx: &ctx,
        cli: &cli,
        threads,
    };

    let mut ok = 0;
    let mut failed = 0;
    let mut instance_number = 0;
    for (i, job) in jobs.iter().enumerate() {
        let outputs = run.outputs(job);
        let names: Vec<String> = outputs.iter().map(|p| p.display().to_string()).collect();
        print!(
            "[{}/{}] {} -> {} ... ",
            i + 1,
            jobs.len(),
            job.source(),
            names.join(", ")
        );
        let _ = std::io::stdout().flush();
        // The instance number counts the radiographs of the run, written
        // or not, so that a run over the same files numbers them alike.
        instance_number += 1;
        if let Some(existing) = outputs.iter().find(|p| p.exists()).filter(|_| !cli.force) {
            println!("skipped ({} exists, use --force)", existing.display());
            continue;
        }
        match run.reconstruct(job, instance_number) {
            Ok(done) => {
                ok += 1;
                report(&done, &cfg);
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
    if !cli.no_dicom {
        println!(
            "                                Series UID {}",
            ctx.series_uid
        );
    }
    if failed > 0 {
        return Err(format!("{failed} radiograph(s) failed"));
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
        ])
        .apply(&mut cfg)
        .unwrap();
        let (r, c) = (&cfg.reconstruction, &cfg.cuts);
        assert_eq!((r.columns, r.rows, r.pixel_size_cm), (120, 80, 0.2));
        assert_eq!((r.plane_cm, r.object_centre_cm), (-3.5, -1.0));
        assert_eq!(r.time, [0.0, 2.0]);
        assert!(r.dither);
        assert_eq!((c.sigma, c.cell_size_cm, c.chi2_max), (2.5, 0.3, 4.0));
        assert!(!c.energy_layers);
        cfg.validate().unwrap();

        // Nothing given: the configuration stays as it is.
        let mut same = Config::default_config();
        cli(&["a.root"]).apply(&mut same).unwrap();
        assert_eq!(same.reconstruction.columns, 400);
        assert!(same.cuts.energy_layers && !same.reconstruction.dither);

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
            outside: 7,
            ..Counts::default()
        };
        assert_eq!(
            dropped(&n, 90, 80),
            "dropped: 3 chi2, 7 outside the image, 10 by the statistical and energy cuts"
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
