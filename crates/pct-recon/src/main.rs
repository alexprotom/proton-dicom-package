//! pct-recon - reconstruct a proton CT volume from the list of measured
//! particles that WEPLator writes (a ROOT ntuple), in one run of the three
//! steps of the ROOT macros of the reconstruction:
//!
//! 1. `Filter.C`: the particles, their entry and exit points and the
//!    statistical cuts per projection ([`filter`]);
//! 2. `Save_MLP_steps.C`: the most likely path of every particle through
//!    the object, in its frame ([`tracks`]);
//! 3. `DV_Sequence.C` / `DV_Optimize.C`: the iterative least-squares
//!    solution for the relative stopping power of every voxel ([`solver`]),
//!    with the projections on the graphics card ([`gpu`]) or the processors
//!    ([`project`]).
//!
//! and writes the volume as DICOM CT series, one per step of every
//! iteration ([`output`]).
//!
//! Usage:
//!   pct-recon scan.root                       -> scan\RSP_it01_step1\ ... next to the input
//!   pct-recon scan.root -o out                -> out\scan\RSP_it01_step1\ ...
//!   pct-recon scan.root --device cpu          -> on the processors instead of the GPU
//!   pct-recon scan.root --steps 5 --iterations 7
//!   pct-recon --init-config                   -> write the pct-recon.md template

mod config;
mod filter;
mod gpu;
mod grid;
mod output;
mod project;
mod sart;
mod solver;
mod tracks;
mod tv;

use clap::Parser;
use config::{Algorithm, Config, Device};
use rds_pct_core::dicom;
use rds_pct_core::parallel;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

/// This tool, as it names itself in the objects it writes.
const PRODUCT: dicom::Product = dicom::Product {
    name: env!("CARGO_PKG_NAME"),
    version: env!("CARGO_PKG_VERSION"),
    tag: "PCTREC",
};

#[derive(Parser)]
#[command(
    version,
    about = "Reconstruct a proton CT volume from lists of measured particles (ROOT ntuples written \
             by WEPLator): Filter, most likely paths and the iterative least-squares solver of the \
             ROOT macros in one run, on the GPU or the CPU. Writes the relative stopping power as \
             DICOM CT series, one per step of every iteration"
)]
struct Cli {
    /// Input .root files and/or folders (folders: all *.root files inside);
    /// the particles of all of them make one volume
    #[arg(required_unless_present = "init_config")]
    inputs: Vec<PathBuf>,

    /// Output folder (default: next to the first input). The series go
    /// into a folder inside it named after the first input
    #[arg(short, long)]
    out_dir: Option<PathBuf>,

    /// Where the projections run: gpu or cpu (default: reconstruction.device)
    #[arg(long, value_name = "DEVICE")]
    device: Option<String>,

    /// Beam and tracker geometry from a Geometry.md, or a Geometry.txt of the
    /// reconstruction macros, instead of the [tracker] section of the configuration
    #[arg(long, value_name = "FILE")]
    geometry: Option<PathBuf>,

    /// Solver: dv (the DV sequence of the macros) or sart (OS-SART with
    /// total-variation superiorization) (default: reconstruction.algorithm)
    #[arg(long, value_name = "NAME")]
    algorithm: Option<String>,

    /// Directions per iteration of the DV sequence (default: reconstruction.steps)
    #[arg(long, value_name = "N")]
    steps: Option<u32>,

    /// Iterations (default: reconstruction.iterations)
    #[arg(long, value_name = "N")]
    iterations: Option<u32>,

    /// Blocks the particles are dealt into (default: mlp.blocks)
    #[arg(long, value_name = "N")]
    blocks: Option<u32>,

    /// Write one series per iteration only, not one per step
    #[arg(long)]
    last_step_only: bool,

    /// Number of threads; 0 = all processors but two (default: reconstruction.threads)
    #[arg(long, value_name = "N")]
    threads: Option<u32>,

    /// Configuration file, Markdown (default: pct-recon.md, then
    /// config/pct-recon.md, in the current folder, then next to the executable)
    #[arg(short, long)]
    config: Option<PathBuf>,

    /// Write the commented default configuration (Markdown) and exit
    #[arg(long, value_name = "FILE", num_args = 0..=1, default_missing_value = config::CONFIG_FILE_NAME)]
    init_config: Option<PathBuf>,

    /// Replace the series of an earlier run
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
        if let Some(d) = &self.device {
            cfg.reconstruction.device = match d.to_ascii_lowercase().as_str() {
                "gpu" => Device::Gpu,
                "cpu" => Device::Cpu,
                _ => return Err(format!("--device {d}: gpu or cpu")),
            };
        }
        if let Some(a) = &self.algorithm {
            cfg.reconstruction.algorithm = match a.to_ascii_lowercase().as_str() {
                "dv" => Algorithm::Dv,
                "sart" => Algorithm::Sart,
                _ => return Err(format!("--algorithm {a}: dv or sart")),
            };
        }
        if let Some(n) = self.steps {
            cfg.reconstruction.steps = n;
        }
        if let Some(n) = self.iterations {
            cfg.reconstruction.iterations = n;
        }
        if let Some(n) = self.blocks {
            cfg.mlp.blocks = n;
        }
        if self.last_step_only {
            cfg.output.every_step = false;
        }
        if let Some(n) = self.threads {
            cfg.reconstruction.threads = n;
        }
        Ok(())
    }
}

/// A count with thousands separated, for the report.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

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

/// Where the series go: a folder named after the first input, in the
/// output folder or next to the input.
fn output_root(first: &Path, out_dir: Option<&Path>) -> PathBuf {
    let stem = first
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "pct".into());
    let parent = match out_dir {
        Some(d) => d.to_path_buf(),
        None => match first.parent() {
            Some(d) if !d.as_os_str().is_empty() => d.to_path_buf(),
            _ => PathBuf::from("."),
        },
    };
    parent.join(stem)
}

/// The graphics card, when the configuration asks for it and there is one.
fn open_gpu(cfg: &Config) -> Option<gpu::Device> {
    if cfg.reconstruction.device != Device::Gpu {
        return None;
    }
    match gpu::Device::open() {
        Ok(d) => Some(d),
        Err(e) => {
            println!("         note: {e}; the projections run on the processors");
            None
        }
    }
}

fn seconds(t: Instant) -> String {
    let s = t.elapsed().as_secs_f64();
    if s < 120.0 {
        format!("{s:.1} s")
    } else {
        format!("{:.1} min", s / 60.0)
    }
}

/// How well the volumes of the first block predict the WEPL of the
/// particles of the second, which the first never saw: the RMS of WEPL -
/// sum(chord x RSP) over those tracks, for the volume of every iteration.
/// Unlike sigma_P of a block's own tracks it grows again when an iteration
/// fits noise, so it shows how many iterations are worth it.
fn held_out(
    proj: &mut dyn project::Projector,
    wepl: &[f32],
    volumes: &output::Volumes,
    uni: f64,
    progress: &mut dyn FnMut(&str),
) -> Result<(), String> {
    progress("check against the volumes of block 1");
    let counts = proj.counts()?;
    let mut line = String::new();
    for key in volumes.iteration_keys() {
        let Some(rsp) = volumes.mean_so_far(key) else {
            continue;
        };
        let forward = proj.forward(&rsp)?;
        let (mut sum, mut n) = (0.0f64, 0u64);
        for ((f, w), c) in forward.iter().zip(wepl).zip(&counts) {
            if *c > 0 {
                let d = f64::from(*w) - f / uni;
                sum += d * d;
                n += 1;
            }
        }
        line.push_str(&format!(
            " {}: {:.3}",
            key.iteration,
            10.0 * (sum / n.max(1) as f64).sqrt()
        ));
    }
    println!(
        "\r   held-out check, RMS WEPL - projection of block 1's volume over block 2's \
         tracks, mm, by iteration:{line}"
    );
    Ok(())
}

/// The figures of a block's DV sequence.
fn report_dv(summary: &solver::Summary, settings: &solver::Settings, took: String) {
    println!(
        "\r   {} tracks cross {} voxels {} times | {took}                    ",
        grouped(summary.tracks),
        grouped(summary.voxels),
        grouped(summary.crossings),
    );
    println!(
        "   {:>9} {:>11} {:>11} {:>11} {:>15} {:>15}",
        "iteration", "sigma_P mm", "sigma_V mm", "RMS dV mm", "pChi2 cm2", "vChi2 cm2"
    );
    for s in &summary.stats {
        println!(
            "   {:>9} {:>11.4} {:>11.5} {:>11.5} {:>15.6e} {:>15.6e}",
            s.iteration,
            10.0 * s.sigma_p,
            10.0 * s.sigma_v,
            10.0 * s.rms_dv,
            s.p_chi2,
            s.v_chi2
        );
    }
    for (it, used) in &summary.reduced {
        println!(
            "   note: iteration {it} used {used} of {} directions (the others were not \
             independent of them)",
            settings.steps
        );
    }
}

/// The figures of a block's OS-SART.
fn report_sart(summary: &sart::Summary, took: String) {
    println!(
        "\r   {} tracks cross {} voxels {} times | {took}                    ",
        grouped(summary.tracks),
        grouped(summary.voxels),
        grouped(summary.crossings),
    );
    println!(
        "   {:>9} {:>11} {:>13} {:>13} {:>11}",
        "iteration", "sigma_P mm", "RMS data RSP", "RMS TV RSP", "TV/voxel"
    );
    for s in &summary.stats {
        println!(
            "   {:>9} {:>11.4} {:>13.6} {:>13.6} {:>11.6}",
            s.iteration,
            10.0 * s.sigma_p,
            s.data_change,
            s.tv_change,
            s.tv
        );
    }
}

fn run(cli: Cli) -> Result<usize, String> {
    if let Some(path) = &cli.init_config {
        init_config(path, cli.force)?;
        return Ok(0);
    }
    let started = Instant::now();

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
    let Some(first) = files.first() else {
        return Err("no input files".into());
    };
    let root = output_root(first, cli.out_dir.as_deref());
    let mut volumes = output::Volumes::new(&cfg)?;
    // A run takes long: an output that is in the way is found before it.
    if !cli.force {
        for (key, dir) in volumes.dirs(&root) {
            let stem = key.name(volumes.every_step(), volumes.iterations());
            if !rds_pct_core::ctimage::existing_slices(&dir, &stem)?.is_empty() {
                return Err(format!(
                    "{} holds the series of an earlier run (use --force to replace it)",
                    dir.display()
                ));
            }
        }
    }
    let threads = parallel::thread_count(cfg.reconstruction.threads as usize);

    let (t, a, f, c, m, r) = (
        &cfg.tracker,
        &cfg.angles,
        &cfg.filter,
        &cfg.cuts,
        &cfg.mlp,
        &cfg.reconstruction,
    );
    println!(
        "         Geometry: {} | source at {} / {} cm, trackers at z = {} / {} cm",
        geometry_from
            .as_ref()
            .map_or("[tracker] of the configuration".to_string(), |p| p
                .display()
                .to_string()),
        t.source_distance_x_cm,
        t.source_distance_y_cm,
        t.upstream_z_cm,
        t.downstream_z_cm
    );
    println!(
        "         Angles: bins of {} deg, angle = time x {} - {} deg | rotation axis at x = {} cm, z = {} cm",
        a.step_deg, a.deg_per_time, a.start_deg, a.axis_x_cm, a.axis_z_cm
    );
    println!(
        "         Filter: field {} x {} cm{} | cuts: chi2 <= {}, {}",
        f.field_size_cm[0],
        f.field_size_cm[1],
        if f.simulation {
            format!(", simulation (fibres: {} cm of WEPL off)", f.fiber_wet_cm)
        } else {
            String::new()
        },
        c.chi2_max,
        if c.energy_layers {
            format!(
                "energy layers ({}..{} cm residual range, {} particles), {} sigma in cells of {} cm",
                c.min_residual_range_cm,
                c.max_residual_range_cm,
                c.min_events,
                c.sigma,
                c.cell_size_cm
            )
        } else if c.sigma > 0.0 {
            format!("{} sigma in cells of {} cm", c.sigma, c.cell_size_cm)
        } else {
            "no statistical cuts".into()
        }
    );
    println!(
        "         MLP: a point every {} cm | {} blocks",
        m.step_cm, m.blocks
    );
    let (low, _) = cfg.box_cm();
    println!(
        "         Volume: {} x {} x {} voxels of {} cm from ({}, {}, {}) cm, {} | {}",
        r.voxels[0],
        r.voxels[1],
        r.voxels[2],
        r.voxel_size_cm,
        low[0],
        low[1],
        low[2],
        match r.region {
            config::Region::Cylinder => "cylinder solved",
            config::Region::All => "every voxel solved",
        },
        match r.algorithm {
            Algorithm::Dv => format!(
                "DV sequence, {} steps x {} iterations{}",
                r.steps,
                r.iterations,
                if r.weight_along_track {
                    ", weighted along the track"
                } else {
                    ""
                }
            ),
            Algorithm::Sart => format!(
                "OS-SART, {} iterations of {} subsets, relaxation {}",
                r.iterations, r.subsets, r.relaxation
            ),
        }
    );
    println!(
        "         After every iteration: {}{}",
        if r.non_negative {
            "RSP >= 0"
        } else {
            "negative RSP kept"
        },
        if r.tv_steps > 0 && r.tv_weight > 0.0 {
            format!(", {} total-variation steps of {}", r.tv_steps, r.tv_weight)
        } else {
            ", no total-variation steps".to_string()
        }
    );
    let device = open_gpu(&cfg);
    println!(
        "         Device: {} | Output: {}",
        device
            .as_ref()
            .map_or(format!("CPU, {threads} threads"), |d| format!(
                "GPU, {}",
                d.name()
            )),
        root.display()
    );

    // ---- 1. Filter -----------------------------------------------------------
    println!();
    println!("1. Filter: {} file(s)", files.len());
    let t1 = Instant::now();
    let inputs = files
        .iter()
        .map(|p| filter::Input::open(p, &cfg).map_err(|e| format!("{}: {e}", p.display())))
        .collect::<Result<Vec<_>, _>>()?;
    for i in &inputs {
        println!(
            "   {} - {} particles",
            i.path.display(),
            grouped(i.tree.entries)
        );
    }
    let (filtered, n, projections) = filter::filter(&inputs, &cfg, threads)?;
    println!(
        "   read {} | dropped: chi2 {}, angle {}, WEPL range {}, outside the field in y {}, \
         beyond range {}, not a number {}, outside the field at the axis {}",
        grouped(n.read),
        grouped(n.chi2),
        grouped(n.angle),
        grouped(n.wepl_range),
        grouped(n.field_y),
        grouped(n.beyond_range),
        grouped(n.not_finite),
        grouped(n.outside)
    );
    let energies = projections.iter().map(|p| p.energies).max().unwrap_or(0);
    println!(
        "   traced {} | passed the cuts {} ({:.1} %) in {} projections{} | {}",
        grouped(n.traced),
        grouped(n.kept),
        100.0 * n.kept as f64 / n.traced.max(1) as f64,
        projections.len(),
        if energies > 0 {
            format!(", {energies} beam energies")
        } else {
            String::new()
        },
        seconds(t1)
    );
    if n.kept == 0 {
        return Err("no particle passed the Filter step: nothing to reconstruct".into());
    }
    let share = |p: &filter::Projection| p.kept as f64 / p.traced.max(1) as f64;
    let (fewest, most) = projections.iter().fold((usize::MAX, 0), |(lo, hi), p| {
        (lo.min(p.kept), hi.max(p.kept))
    });
    println!(
        "   projections at {} .. {} deg: {} .. {} particles kept, {:.1} .. {:.1} % of each",
        cfg.angles.step_deg * f64::from(projections[0].bin),
        cfg.angles.step_deg * f64::from(projections[projections.len() - 1].bin),
        grouped(fewest as u64),
        grouped(most as u64),
        100.0 * projections.iter().map(share).fold(f64::INFINITY, f64::min),
        100.0 * projections.iter().map(share).fold(0.0, f64::max)
    );

    // ---- 2. + 3. MLP steps and DV sequence, block by block ------------------
    let grid = grid::Grid::new(&cfg);
    let blocks = cfg.mlp.blocks as usize;
    let settings = solver::Settings {
        steps: r.steps as usize,
        iterations: r.iterations as usize,
        uni: 1.0 / (r.voxel_size_cm * f64::from(r.voxels[0])),
        ny: r.voxels[1] as usize,
        nz: r.voxels[2] as usize,
        report: match r.report_slices[..] {
            [first, last] => (first as usize, last as usize),
            _ => (0, r.voxels[1] as usize - 1),
        },
        every_step: cfg.output.every_step,
        after: tv::Superiorization {
            non_negative: r.non_negative,
            steps: r.tv_steps as usize,
            weight: r.tv_weight,
            dims: r.voxels.map(|n| n as usize),
            inside: grid.inside.clone(),
            threads,
        },
    };
    let weighting = project::Weighting {
        uni: settings.uni,
        along_track: r.weight_along_track && r.algorithm == Algorithm::Dv,
    };
    let sart_settings = sart::Settings {
        iterations: r.iterations as usize,
        uni: settings.uni,
        relaxation: r.relaxation,
        after: settings.after.clone(),
    };
    for block in 0..blocks {
        println!();
        let members = tracks::block_of(&filtered, blocks, block);
        let t2 = Instant::now();
        let (tracks, tn, parts) = match r.algorithm {
            Algorithm::Dv => {
                let (t, c) = tracks::trace(&filtered, &members, &cfg, threads)?;
                let n = t.len();
                (t, c, std::iter::once(0..n).collect())
            }
            Algorithm::Sart => {
                tracks::trace_subsets(&filtered, &members, &cfg, r.subsets as usize, threads)?
            }
        };
        println!(
            "2. MLP steps, block {}/{blocks}: {} particles -> {} tracks through the volume \
             (missing it {}, no path {}), {:.1} points per track | {}",
            block + 1,
            grouped(members.len() as u64),
            grouped(tn.tracks),
            grouped(tn.misses),
            grouped(tn.no_path),
            tracks.points.len() as f64 / tn.tracks.max(1) as f64,
            seconds(t2)
        );
        drop(members);
        if tracks.len() == 0 {
            println!("   no track: the block adds nothing");
            continue;
        }

        let t3 = Instant::now();
        let mut gpu_projector;
        let mut cpu_projector;
        let projector: &mut dyn project::Projector = match &device {
            Some(d) => {
                let starts: Vec<usize> = parts.iter().map(|p| p.start).collect();
                gpu_projector = gpu::Gpu::new(d, &grid, &tracks, weighting, &starts)?;
                &mut gpu_projector
            }
            None => {
                cpu_projector = project::Cpu::new(&grid, &tracks, weighting, threads);
                &mut cpu_projector
            }
        };
        let mut progress = |what: &str| {
            use std::io::Write;
            print!("\r   {what} ({})            ", seconds(t3));
            let _ = std::io::stdout().flush();
        };
        if block == 1 {
            held_out(
                projector,
                &tracks.wepl,
                &volumes,
                settings.uni,
                &mut progress,
            )?;
        }
        match r.algorithm {
            Algorithm::Dv => {
                println!(
                    "3. DV sequence, block {}/{blocks} ({})",
                    block + 1,
                    projector.describe()
                );
                let summary = solver::run(
                    projector,
                    &tracks.wepl,
                    &settings,
                    &mut |iteration, step, rsp| {
                        volumes.add(output::Key { iteration, step }, rsp);
                        Ok(())
                    },
                    &mut progress,
                )?;
                report_dv(&summary, &settings, seconds(t3));
            }
            Algorithm::Sart => {
                println!(
                    "3. OS-SART, block {}/{blocks} ({}), {} subsets of {} .. {} tracks",
                    block + 1,
                    projector.describe(),
                    parts.len(),
                    grouped(parts.iter().map(|p| p.len()).min().unwrap_or(0) as u64),
                    grouped(parts.iter().map(|p| p.len()).max().unwrap_or(0) as u64)
                );
                let summary = sart::run(
                    projector,
                    &tracks.wepl,
                    &parts,
                    &sart_settings,
                    &mut |iteration, rsp| {
                        volumes.add(output::Key { iteration, step: 1 }, rsp);
                        Ok(())
                    },
                    &mut progress,
                )?;
                report_sart(&summary, seconds(t3));
            }
        }
    }

    // ---- DICOM ---------------------------------------------------------------
    println!();
    let t4 = Instant::now();
    let written = volumes.write(&cfg, &root, first, PRODUCT)?;
    let slices = written.first().map_or(0, |w| w.summary.files);
    println!(
        "DICOM: {} CT series of {} slices each, the mean of {} blocks, in {} | {}",
        written.len(),
        slices,
        blocks,
        root.display(),
        seconds(t4)
    );
    println!(
        "   {:>9} {:>4}  {:<24} {:>6}  RSP",
        "iteration", "step", "folder", "series"
    );
    for w in &written {
        println!(
            "   {:>9} {:>4}  {:<24} {:>6}  {:.3} .. {:.3}{}",
            w.key.iteration,
            w.key.step,
            w.dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            w.series_number,
            w.summary.min,
            w.summary.max,
            if w.summary.slope_increased {
                format!(" (rescale slope raised to {})", w.summary.slope)
            } else {
                String::new()
            }
        );
    }
    println!("Done in {}.", seconds(started));
    Ok(written.len())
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
        Cli::try_parse_from(std::iter::once("pct-recon").chain(args.iter().copied())).unwrap()
    }

    #[test]
    fn the_cli_definition_is_consistent() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }

    #[test]
    fn options_override_the_configuration() {
        let mut cfg = Config::default_config();
        cli(&[
            "a.root",
            "--device",
            "CPU",
            "--steps",
            "4",
            "--iterations",
            "3",
            "--blocks",
            "2",
            "--last-step-only",
        ])
        .apply(&mut cfg)
        .unwrap();
        let r = &cfg.reconstruction;
        assert_eq!((r.device, r.steps, r.iterations), (Device::Cpu, 4, 3));
        assert_eq!(cfg.mlp.blocks, 2);
        assert!(!cfg.output.every_step);
        let err = cli(&["a.root", "--device", "tpu"])
            .apply(&mut cfg)
            .unwrap_err();
        assert!(err.contains("gpu or cpu"), "{err}");
    }

    #[test]
    fn the_series_go_into_a_folder_named_after_the_input() {
        let p = Path::new("data").join("scan.root");
        assert_eq!(output_root(&p, None), Path::new("data").join("scan"));
        assert_eq!(
            output_root(&p, Some(Path::new("out"))),
            Path::new("out").join("scan")
        );
        assert_eq!(
            output_root(Path::new("scan.root"), None),
            Path::new(".").join("scan")
        );
    }

    #[test]
    fn counts_are_grouped_by_thousands() {
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1000), "1 000");
        assert_eq!(grouped(267_898_701), "267 898 701");
    }
}
