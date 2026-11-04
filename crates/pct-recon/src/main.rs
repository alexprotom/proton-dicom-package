//! pct-recon — proton CT and radiography reconstruction from single-event
//! WEPL data, with DICOM output.
//!
//! Usage:
//!   pct-recon --init-config                    -> write pct-recon.toml template
//!   pct-recon radiograph events.bin            -> WEPL map per angle (text, PNG, RT Image)
//!   pct-recon filter events.bin -o run         -> run/filtered.bin
//!   pct-recon mlp -o run                       -> run/mlp_steps_<block>.bin
//!   pct-recon reconstruct -o run               -> run/rsp_<block>.bin
//!   pct-recon export -o run                    -> run/wet_*.txt, .png, run/dicom/ct_*.dcm
//!   pct-recon run events.bin -o run            -> all of the above four
//!   pct-recon hull --cut 0.9 -o run            -> run/hull.bin
//!   pct-recon convert run/rsp_0.bin rsp.txt    -> native files to and from text tables

use clap::{Parser, Subcommand, ValueEnum};
use pct_recon::config::{self, Config, Context, resolve};
use pct_recon::dicom::{SeriesContext, write_ct_series, write_rt_image};
use pct_recon::dv::{DvOptions, dv_sequence};
use pct_recon::events::Events;
use pct_recon::filter::{FilteredEvents, filter};
use pct_recon::hull::{HullVolume, make_hull};
use pct_recon::mlp_steps::{MlpSteps, save_mlp_steps};
use pct_recon::radiograph::{axis_estimate, radiographs, row_medians};
use pct_recon::rspmap::RspVolume;
use pct_recon::table::Table;
use pct_recon::trace::{TraceOptions, trace_events};
use pct_recon::tracker::{FiberMode, Tracker};
use pct_recon::voxel::{Grid, Inside, load_tracks};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

#[derive(Parser)]
#[command(
    version,
    about = "Proton CT and radiography reconstruction: single-event WEPL data to radiographs (RT Image) and RSP volumes (CT series)"
)]
struct Cli {
    /// Configuration file (default: ./pct-recon.toml, then next to the executable)
    #[arg(short, long, global = true)]
    config: Option<PathBuf>,

    /// Folder for the results and intermediate files
    #[arg(short, long, global = true, default_value = ".")]
    out: PathBuf,

    /// Number of worker threads (default: all cores)
    #[arg(long, global = true)]
    threads: Option<usize>,

    /// Write a commented default configuration file and exit
    #[arg(long, value_name = "FILE", num_args = 0..=1, default_missing_value = config::CONFIG_FILE_NAME)]
    init_config: Option<PathBuf>,

    /// Overwrite an existing configuration file (with --init-config)
    #[arg(short, long)]
    force: bool,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// WEPL radiograph per angle bin: RG_Output_<bin>.txt, PNG and RT Image (Radiograph_MLP / RotatingMovie)
    Radiograph {
        /// Event list (default: [input].events of the configuration)
        events: Option<PathBuf>,
        /// Skip the PNG images
        #[arg(long)]
        no_png: bool,
    },
    /// Select the events and find their entry and exit points: filtered.bin (Filter)
    Filter {
        /// Event list (default: [input].events of the configuration)
        events: Option<PathBuf>,
        /// Write a text table (filtered.txt) instead of the binary one
        #[arg(long)]
        text: bool,
    },
    /// Most likely paths of the filtered events: mlp_steps_<block>.bin (Save_MLP_steps)
    Mlp {
        /// Filtered events (default: <out>/filtered.bin)
        #[arg(long)]
        input: Option<PathBuf>,
        /// Number of blocks (default: [mlp].blocks)
        #[arg(long)]
        blocks: Option<usize>,
        /// Only this block (default: all)
        #[arg(long)]
        block: Option<usize>,
    },
    /// Iterative RSP reconstruction of the MLP blocks: rsp_<block>.bin (DV_Sequence)
    Reconstruct {
        /// MLP file(s) (default: <out>/mlp_steps_*.bin)
        #[arg(long)]
        input: Vec<PathBuf>,
        /// Only this block (default: all)
        #[arg(long)]
        block: Option<usize>,
    },
    /// Projection and DICOM (CT series, RT Image) of the averaged RSP blocks (Read_RSP)
    Export {
        /// RSP file(s) (default: <out>/rsp_*.bin)
        #[arg(long)]
        input: Vec<PathBuf>,
        /// Iteration to export (default: [export].iteration; -1 = last)
        #[arg(long)]
        iteration: Option<i64>,
        /// Skip the DICOM files
        #[arg(long)]
        no_dicom: bool,
        /// Skip the PNG image
        #[arg(long)]
        no_png: bool,
    },
    /// Object hull from the averaged RSP blocks: hull.bin (MakeHull)
    Hull {
        /// RSP threshold of the object (below the RSP inside it, but close)
        #[arg(long)]
        cut: f64,
        /// RSP file(s) (default: <out>/rsp_*.bin)
        #[arg(long)]
        input: Vec<PathBuf>,
        /// Iteration to use (default: [export].iteration; -1 = last)
        #[arg(long)]
        iteration: Option<i64>,
    },
    /// filter, mlp, reconstruct and export in one go
    Run {
        /// Event list (default: [input].events of the configuration)
        events: Option<PathBuf>,
        /// Number of blocks (default: [mlp].blocks)
        #[arg(long)]
        blocks: Option<usize>,
    },
    /// Convert between the native binary files and text tables
    Convert {
        input: PathBuf,
        /// Output: .bin for the native binary form, .scan for ROOT Scan layout, anything else a text table
        output: PathBuf,
        /// What a text input holds (binary inputs are recognised by their magic)
        #[arg(long, value_enum, default_value_t = Kind::Table)]
        kind: Kind,
    },
}

#[derive(Clone, Copy, ValueEnum, PartialEq, Eq, Debug)]
enum Kind {
    Table,
    Hull,
    Mlp,
    Rsp,
}

struct Run {
    ctx: Context,
    base: PathBuf,
    out: PathBuf,
}

impl Run {
    fn new(cli: &Cli) -> Result<Run, String> {
        let (cfg, base) = match cli.config.clone().or_else(Config::locate) {
            Some(p) => {
                println!("Config : {}", p.display());
                let base = p.parent().map(Path::to_path_buf).unwrap_or_default();
                (Config::load(&p)?, base)
            }
            None => {
                println!("Config : built-in defaults (run with --init-config to create a file)");
                (Config::default_config(), PathBuf::new())
            }
        };
        let ctx = Context::new(cfg, &base)?;
        std::fs::create_dir_all(&cli.out).map_err(|e| format!("{}: {e}", cli.out.display()))?;
        Ok(Run {
            ctx,
            base,
            out: cli.out.clone(),
        })
    }

    fn cfg(&self) -> &Config {
        &self.ctx.cfg
    }

    fn resolve(&self, p: &str) -> PathBuf {
        resolve(&self.base, p)
    }

    fn load_events(&self, path: Option<&Path>) -> Result<Events, String> {
        let p = match path {
            Some(p) => p.to_path_buf(),
            None => self.resolve(&self.cfg().input.events),
        };
        let t0 = Instant::now();
        let ev = Events::load(&p, &self.cfg().input.columns)?;
        println!(
            "Events : {} ({} events, {:.1} s)",
            p.display(),
            ev.len(),
            t0.elapsed().as_secs_f64()
        );
        if ev.is_empty() {
            return Err("no events".into());
        }
        Ok(ev)
    }

    fn tracker(&self) -> Result<Tracker, String> {
        let t = &self.cfg().tracker;
        let spot = (t.fiber_position == FiberMode::SpotMap).then(|| self.resolve(&t.spot_map_file));
        let fiber =
            (t.fiber_position == FiberMode::FiberMap).then(|| self.resolve(&t.fiber_map_file));
        Tracker::new(
            self.ctx.geometry,
            t.fiber_position,
            t.dither,
            spot.as_deref(),
            fiber.as_deref(),
        )
    }

    fn describe(&self) {
        let g = &self.ctx.geometry;
        let a = &self.cfg().angles;
        println!(
            "         trackers at z = {} / {} cm, sources {} / {} cm, fibre {} cm, {:?}{}",
            g.upstream_tracker_z_cm,
            g.downstream_tracker_z_cm,
            g.source_distance_x_cm,
            g.source_distance_y_cm,
            g.fiber_width_cm,
            self.cfg().tracker.fiber_position,
            if self.cfg().tracker.dither {
                " with dither"
            } else {
                ""
            }
        );
        println!(
            "         {} angle bins of {} deg (angle = {} * t - {}), axis at x = {} cm, z = {} cm{}",
            a.n_bins(),
            a.step_deg,
            a.degrees_per_unit,
            a.start_angle_deg,
            a.axis_x_cm,
            a.axis_z_cm,
            if self.ctx.hull.is_some() {
                ", hull"
            } else {
                ""
            }
        );
    }

    // ---- stages -------------------------------------------------------------

    fn radiograph(&self, events: Option<&Path>, png: bool) -> Result<(), String> {
        let cfg = self.cfg();
        let ev = self.load_events(events)?;
        self.describe();
        let tracker = self.tracker()?;
        let opt = TraceOptions {
            plane: cfg.radiograph.plane_cm.unwrap_or(cfg.angles.axis_z_cm),
            chi2_cut: cfg.selection.chi2_cut,
            wepl_offset: 0.0,
            field_size_y: None,
        };
        let t0 = Instant::now();
        let tracks = trace_events(&self.ctx, &tracker, &ev, &opt);
        println!(
            "Traced : {} of {} events ({:.1} s)",
            tracks.len(),
            ev.len(),
            t0.elapsed().as_secs_f64()
        );
        drop(ev);
        let rad = radiographs(&self.ctx, &tracks);
        let dir = self.out.join("radiographs");
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let dicom_dir = dir.join("dicom");
        let series = SeriesContext::new(cfg);
        let r = &cfg.radiograph;
        let mut written = 0;
        for (bin, map) in rad.maps.iter().enumerate() {
            let Some(map) = map else { continue };
            let angle = bin as f64 * cfg.angles.step_deg;
            let stem = format!("RG_Output_{bin}");
            map.to_table("WEPL")
                .write_root_scan(&dir.join(format!("{stem}.txt")))?;
            if png {
                map.write_png(
                    &dir.join(format!("Angle{:03}.png", angle.round() as i64)),
                    r.wepl_min,
                    r.wepl_max,
                    r.exponent,
                )?;
            }
            if cfg.dicom.rt_image {
                std::fs::create_dir_all(&dicom_dir)
                    .map_err(|e| format!("{}: {e}", dicom_dir.display()))?;
                write_rt_image(
                    map,
                    r.pixel_size_cm,
                    cfg,
                    &series,
                    bin as u32 + 1,
                    &format!("A{:03}", angle.round() as i64),
                    angle,
                    &dicom_dir.join(format!("{stem}.dcm")),
                )?;
            }
            let (lo, hi) = map.min_max();
            println!(
                "  bin {bin:>3} ({angle:>5.1} deg): {:>8} tracks, WEPL {lo:.3} .. {hi:.3} cm -> {stem}.txt",
                rad.counts[bin]
            );
            written += 1;
        }
        if written == 0 {
            return Err("no angle bin received any event".into());
        }
        let medians = row_medians(&rad.total, r.pixel_size_cm);
        let [first, last] = [r.axis_rows[0], r.axis_rows[1]];
        for (j, m) in medians.iter().enumerate() {
            if j >= first && j <= last {
                println!("  row {j:>4}: median x = {m:+.4} cm");
            }
        }
        println!(
            "Axis   : mean median x over rows {first}..={last} = {:+.4} cm (an offset here suggests angles.axis_x_cm)",
            axis_estimate(&medians, first, last)
        );
        println!("Done   : {written} radiographs in {}", dir.display());
        Ok(())
    }

    fn filter(&self, events: Option<&Path>, text: bool) -> Result<PathBuf, String> {
        let cfg = self.cfg();
        let ev = self.load_events(events)?;
        self.describe();
        let tracker = self.tracker()?;
        let sel = &cfg.selection;
        let opt = TraceOptions {
            plane: cfg.angles.axis_z_cm,
            chi2_cut: sel.chi2_cut,
            wepl_offset: if sel.simulation {
                sel.fiber_wet_cm
            } else {
                0.0
            },
            field_size_y: Some(cfg.filter.field_size_y_cm),
        };
        let t0 = Instant::now();
        let tracks = trace_events(&self.ctx, &tracker, &ev, &opt);
        println!(
            "Traced : {} of {} events ({:.1} s)",
            tracks.len(),
            ev.len(),
            t0.elapsed().as_secs_f64()
        );
        drop(ev);
        let t0 = Instant::now();
        let (fd, counts) = filter(&self.ctx, &tracks);
        let used: Vec<String> = counts
            .iter()
            .enumerate()
            .filter(|(_, c)| **c > 0)
            .map(|(b, c)| format!("{b}:{c}"))
            .collect();
        println!(
            "Select : {} events kept in {} angle bins ({:.1} s)\n         {}",
            fd.len(),
            used.len(),
            t0.elapsed().as_secs_f64(),
            used.join(" ")
        );
        if fd.is_empty() {
            return Err("no event survived the selection".into());
        }
        let path = self
            .out
            .join(if text { "filtered.txt" } else { "filtered.bin" });
        if text {
            fd.to_table().write_text(&path)?;
        } else {
            fd.write(&path)?;
        }
        println!("Done   : {}", path.display());
        Ok(path)
    }

    fn mlp(
        &self,
        input: Option<&Path>,
        blocks: Option<usize>,
        block: Option<usize>,
    ) -> Result<Vec<PathBuf>, String> {
        let n_blocks = blocks.unwrap_or(self.cfg().mlp.blocks).max(1);
        let input = input
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.out.join("filtered.bin"));
        let fd = FilteredEvents::read(&input)?;
        println!(
            "Input  : {} ({} events, {n_blocks} block(s))",
            input.display(),
            fd.len()
        );
        if let Some(b) = block {
            if b >= n_blocks {
                return Err(format!("block {b} of {n_blocks}"));
            }
        }
        let which: Vec<usize> = block.map_or((0..n_blocks).collect(), |b| vec![b]);
        let mut paths = Vec::new();
        for b in which {
            let t0 = Instant::now();
            let steps = save_mlp_steps(&self.ctx, &fd, b, n_blocks);
            let path = self.out.join(format!("mlp_steps_{b}.bin"));
            steps.write(&path)?;
            let points: usize = steps.tracks.iter().map(|t| t.points.len()).sum();
            println!(
                "Block {b}: {} tracks, {points} points ({:.1} s) -> {}",
                steps.tracks.len(),
                t0.elapsed().as_secs_f64(),
                path.display()
            );
            paths.push(path);
        }
        Ok(paths)
    }

    fn grid(&self) -> Grid {
        let r = &self.cfg().reconstruction;
        Grid {
            bins_x: r.voxels_x,
            bins_y: r.voxels_y,
            bins_z: r.voxels_z,
            pixel_size: r.voxel_size_cm,
            ylow: r.y_low(),
        }
    }

    fn numbered_files(
        &self,
        given: &[PathBuf],
        prefix: &str,
    ) -> Result<Vec<(usize, PathBuf)>, String> {
        if !given.is_empty() {
            return Ok(given.iter().cloned().enumerate().collect());
        }
        let mut found: Vec<(usize, PathBuf)> = std::fs::read_dir(&self.out)
            .map_err(|e| format!("{}: {e}", self.out.display()))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter_map(|p| {
                let name = p.file_name()?.to_str()?.to_string();
                let n: usize = name
                    .strip_prefix(prefix)?
                    .strip_suffix(".bin")?
                    .parse()
                    .ok()?;
                Some((n, p))
            })
            .collect();
        found.sort();
        if found.is_empty() {
            return Err(format!("no {prefix}*.bin in {}", self.out.display()));
        }
        Ok(found)
    }

    fn reconstruct(&self, input: &[PathBuf], block: Option<usize>) -> Result<Vec<PathBuf>, String> {
        let cfg = self.cfg();
        let r = &cfg.reconstruction;
        let grid = self.grid();
        let inside = Inside::new(&grid, r.solve_region, self.ctx.hull.as_ref())?;
        let (lo, hi) = r.slice_range();
        let map = if r.start_file.is_empty() {
            None
        } else {
            let p = self.resolve(&r.start_file);
            let v = RspVolume::read(&p)?;
            if v.grid != grid {
                return Err(format!(
                    "{}: its grid differs from [reconstruction]",
                    p.display()
                ));
            }
            let it = v.iteration(r.start_iteration as i64)?;
            println!("Start  : {} iteration {it}", p.display());
            Some(v.rsp[it].clone())
        };
        println!(
            "Grid   : {} x {} x {} voxels of {} cm, y from {} cm; {:?}, {} solved voxels; {} cycles of {} directions",
            grid.bins_x,
            grid.bins_y,
            grid.bins_z,
            grid.pixel_size,
            grid.ylow,
            r.solve_region,
            inside.mask.iter().filter(|&&m| m).count(),
            r.iterations,
            r.steps
        );
        let files = self.numbered_files(input, "mlp_steps_")?;
        let mut outputs = Vec::new();
        for (b, path) in files {
            if block.is_some_and(|w| w != b) {
                continue;
            }
            let t0 = Instant::now();
            let mlp = MlpSteps::read(&path)?;
            let (mut store, wepl) = load_tracks(&grid, &inside, &mlp, r.storage, r.fraction)?;
            drop(mlp);
            println!(
                "Block {b}: {} ({} tracks loaded in {:.1} s, {:?})",
                path.display(),
                wepl.len(),
                t0.elapsed().as_secs_f64(),
                r.storage
            );
            let opt = DvOptions {
                steps: r.steps,
                iterations: r.iterations,
                j_weight: r.j_weight,
                dp_cut: r.dp_cut,
                map: map.clone(),
                start_from_map: r.start_from_file,
                low_slice: lo,
                high_slice: hi,
            };
            let (vol, _) = dv_sequence(&grid, &inside, &mut store, &wepl, &opt, &mut |s| {
                println!("  {s}")
            })?;
            let out = self.out.join(format!("rsp_{b}.bin"));
            vol.write(&out)?;
            println!(
                "Block {b}: {} ({:.1} s)",
                out.display(),
                t0.elapsed().as_secs_f64()
            );
            outputs.push(out);
        }
        if outputs.is_empty() {
            return Err("no block reconstructed".into());
        }
        Ok(outputs)
    }

    fn averaged_volume(&self, input: &[PathBuf]) -> Result<RspVolume, String> {
        let files = self.numbered_files(input, "rsp_")?;
        let mut vols = Vec::with_capacity(files.len());
        for (_, p) in &files {
            vols.push(RspVolume::read(p)?);
        }
        let v = RspVolume::average(&vols)?;
        println!(
            "Volume : {} block(s), {} x {} x {} voxels of {} cm, {} iterations",
            vols.len(),
            v.grid.bins_x,
            v.grid.bins_y,
            v.grid.bins_z,
            v.grid.pixel_size,
            v.n_iterations()
        );
        Ok(v)
    }

    fn export(
        &self,
        input: &[PathBuf],
        iteration: Option<i64>,
        dicom: bool,
        png: bool,
    ) -> Result<(), String> {
        let cfg = self.cfg();
        let e = &cfg.export;
        let vol = self.averaged_volume(input)?;
        let it = vol.iteration(iteration.unwrap_or(e.iteration))?;
        let n_slices = vol.slices(e.projection);
        let lo = e.low_slice.unwrap_or(0);
        let hi = e.high_slice.unwrap_or(n_slices - 1);
        if lo > hi || hi >= n_slices {
            return Err(format!(
                "export.low_slice / high_slice must lie within 0 .. {}",
                n_slices - 1
            ));
        }
        let map = vol.projection(it, e.projection, lo, hi, e.dev);
        let (mn, mx) = map.min_max();
        let name = format!(
            "{}_{:?}_it{it}",
            if e.dev { "dv" } else { "wet" },
            e.projection
        )
        .to_lowercase();
        let quantity = if e.dev {
            "dV"
        } else if lo == hi {
            "RSP"
        } else {
            "WET"
        };
        map.to_table(quantity)
            .write_root_scan(&self.out.join(format!("{name}.txt")))?;
        println!(
            "Export : iteration {it}, {:?} projection over slices {lo}..={hi}: {quantity} {mn:.3} .. {mx:.3} -> {name}.txt",
            e.projection
        );
        if png {
            let (wlo, whi) = if e.window.len() == 2 {
                (e.window[0], e.window[1])
            } else {
                (mn, mx)
            };
            map.write_png(&self.out.join(format!("{name}.png")), wlo, whi, 1.0)?;
        }
        if dicom {
            let dir = self.out.join("dicom");
            let series = SeriesContext::new(cfg);
            if !e.dev {
                let files = write_ct_series(&vol, it, cfg, &series, &dir)?;
                println!(
                    "DICOM  : CT series of {} slices in {} ({:?} rescale)",
                    files.len(),
                    dir.display(),
                    cfg.dicom.rescale
                );
            }
            if cfg.dicom.rt_image && !e.dev {
                std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
                let out = dir.join(format!("{name}.dcm"));
                write_rt_image(&map, vol.grid.pixel_size, cfg, &series, 1, &name, 0.0, &out)?;
                println!("DICOM  : RT Image {}", out.display());
            }
            println!("         Study UID {}", series.study_uid);
        }
        Ok(())
    }

    fn hull(&self, input: &[PathBuf], cut: f64, iteration: Option<i64>) -> Result<(), String> {
        let vol = self.averaged_volume(input)?;
        let it = vol.iteration(iteration.unwrap_or(self.cfg().export.iteration))?;
        let g = vol.grid;
        let t0 = Instant::now();
        let h = make_hull(
            [g.bins_x, g.bins_y, g.bins_z],
            g.pixel_size,
            g.ylow,
            &vol.rsp[it],
            cut as f32,
        );
        let inside = h.layer.iter().filter(|&&l| l == 0).count();
        let max = h.layer.iter().max().copied().unwrap_or(0);
        let path = self.out.join("hull.bin");
        h.write(&path)?;
        println!(
            "Hull   : iteration {it}, RSP > {cut}: {inside} voxels inside, {max} layers outside ({:.1} s) -> {}",
            t0.elapsed().as_secs_f64(),
            path.display()
        );
        println!("         use it with [hull] file = \"{}\"", path.display());
        Ok(())
    }

    fn convert(&self, input: &Path, output: &Path, kind: Kind) -> Result<(), String> {
        let head = {
            let mut f =
                std::fs::File::open(input).map_err(|e| format!("{}: {e}", input.display()))?;
            let mut b = [0u8; 8];
            let n = std::io::Read::read(&mut f, &mut b).map_err(|e| e.to_string())?;
            b[..n].to_vec()
        };
        let kind = if head == pct_recon::hull::HULL_MAGIC {
            Kind::Hull
        } else if head == pct_recon::mlp_steps::MLP_MAGIC {
            Kind::Mlp
        } else if head == pct_recon::rspmap::RSP_MAGIC {
            Kind::Rsp
        } else {
            kind
        };
        let ext = output
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase();
        let table: Table = match kind {
            Kind::Table => Table::read(input)?,
            Kind::Hull => {
                let h = HullVolume::read(input)?;
                if ext == "bin" {
                    return h.write(output);
                }
                h.to_table()
            }
            Kind::Mlp => {
                let m = MlpSteps::read(input)?;
                if ext == "bin" {
                    return m.write(output);
                }
                m.to_table()
            }
            Kind::Rsp => {
                let v = RspVolume::read(input)?;
                if ext == "bin" {
                    return v.write(output);
                }
                v.to_table()
            }
        };
        match ext.as_str() {
            "bin" => table.write_binary(output),
            "scan" => table.write_root_scan(output),
            _ => table.write_text(output),
        }?;
        println!(
            "{} -> {} ({} rows, {} columns)",
            input.display(),
            output.display(),
            table.rows,
            table.cols()
        );
        Ok(())
    }
}

fn run(cli: Cli) -> Result<(), String> {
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
        return Ok(());
    }
    if let Some(n) = cli.threads {
        rayon::ThreadPoolBuilder::new()
            .num_threads(n.max(1))
            .build_global()
            .map_err(|e| e.to_string())?;
    }
    let Some(command) = &cli.command else {
        return Err("no command given (see --help)".into());
    };
    let t0 = Instant::now();
    let run = Run::new(&cli)?;
    match command {
        Command::Radiograph { events, no_png } => run.radiograph(events.as_deref(), !no_png)?,
        Command::Filter { events, text } => {
            run.filter(events.as_deref(), *text)?;
        }
        Command::Mlp {
            input,
            blocks,
            block,
        } => {
            run.mlp(input.as_deref(), *blocks, *block)?;
        }
        Command::Reconstruct { input, block } => {
            run.reconstruct(input, *block)?;
        }
        Command::Export {
            input,
            iteration,
            no_dicom,
            no_png,
        } => run.export(input, *iteration, !no_dicom, !no_png)?,
        Command::Hull {
            cut,
            input,
            iteration,
        } => run.hull(input, *cut, *iteration)?,
        Command::Run { events, blocks } => {
            let filtered = run.filter(events.as_deref(), false)?;
            let mlp = run.mlp(Some(&filtered), *blocks, None)?;
            run.reconstruct(&mlp, None)?;
            run.export(&[], None, true, true)?;
        }
        Command::Convert {
            input,
            output,
            kind,
        } => run.convert(input, output, *kind)?,
    }
    println!("Total  : {:.1} s", t0.elapsed().as_secs_f64());
    Ok(())
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cli_definition_is_consistent() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }
}
