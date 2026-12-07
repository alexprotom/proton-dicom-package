//! prad-rti-gen — convert proton radiography WEPL maps (ROOT TTree::Scan text
//! output) into DICOM RT Image files, and reconstructed proton CT volumes
//! (ROOT ntuples) into DICOM CT Image series.
//!
//! Usage:
//!   prad-rti-gen RG_Output_0.txt                 -> RG_Output_0.dcm next to the input
//!   prad-rti-gen data\*.txt -o dicom_out         -> one RT Image per file, same series
//!   prad-rti-gen data_folder -o dicom_out        -> all *.txt and *.root files in the folder
//!   prad-rti-gen RSP_7.root                      -> RSP_7\RSP_7_0001.dcm ..., one per slice
//!   prad-rti-gen RSP_7.root --slice-thickness 3  -> the same volume in 3 mm slices
//!   prad-rti-gen --init-config                   -> write prad-rti-gen.toml template

mod config;
mod ctimage;
mod dicom;
mod reader;
mod rootfile;
mod rtimage;
mod volume;

use clap::Parser;
use config::Config;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    version,
    about = "Convert proton radiograph WEPL text files (ROOT TTree::Scan output) to DICOM RT Image, \
             and reconstructed proton CT volumes (ROOT ntuples, *.root) to DICOM CT Image series"
)]
struct Cli {
    /// Input .txt (radiograph) and .root (volume) files and/or folders
    /// (folders: all *.txt and *.root files inside)
    #[arg(required_unless_present = "init_config")]
    inputs: Vec<PathBuf>,

    /// Output folder (default: next to each input file). A volume gets a
    /// folder of its own inside it, named after the input file
    #[arg(short, long)]
    out_dir: Option<PathBuf>,

    /// Slice thickness in mm of the CT series written from a volume
    /// (default: volume.slice_thickness_mm of the configuration; 0 = the voxel size)
    #[arg(short = 't', long, value_name = "MM")]
    slice_thickness: Option<f64>,

    /// Iteration of a volume to convert (default: volume.iteration of the
    /// configuration, which is the last one in the file)
    #[arg(long, value_name = "N")]
    iteration: Option<u32>,

    /// Configuration file (default: ./prad-rti-gen.toml, then next to the executable)
    #[arg(short, long)]
    config: Option<PathBuf>,

    /// Write a commented default configuration file and exit
    #[arg(long, value_name = "FILE", num_args = 0..=1, default_missing_value = config::CONFIG_FILE_NAME)]
    init_config: Option<PathBuf>,

    /// Overwrite existing output files
    #[arg(short, long)]
    force: bool,
}

/// Sort key that orders embedded numbers numerically:
/// RG_Output_2 < RG_Output_10 (plain string order would put 10 first).
fn natural_key(p: &Path) -> Vec<(String, u64)> {
    let name = p.to_string_lossy().to_lowercase();
    let mut key = Vec::new();
    let mut text = String::new();
    let mut digits = String::new();
    for c in name.chars() {
        if c.is_ascii_digit() {
            digits.push(c);
        } else {
            if !digits.is_empty() {
                key.push((
                    std::mem::take(&mut text),
                    digits.parse().unwrap_or(u64::MAX),
                ));
                digits.clear();
            }
            text.push(c);
        }
    }
    let n = if digits.is_empty() {
        0
    } else {
        digits.parse().unwrap_or(u64::MAX)
    };
    key.push((text, n));
    key
}

/// `*` / `?` matching of one file name (case-insensitive), so that
/// `RG_Output_*.txt` also works in cmd.exe, which does not expand wildcards.
fn wildcard_match(pattern: &str, name: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let n: Vec<char> = name.to_lowercase().chars().collect();
    let (mut pi, mut ni, mut star, mut mark) = (0, 0, None, 0);
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ni;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ni = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

fn list_dir(dir: &Path, keep: impl Fn(&Path) -> bool) -> Result<Vec<PathBuf>, String> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|f| f.is_file() && keep(f))
        .collect();
    v.sort_by_cached_key(|p| natural_key(p));
    Ok(v)
}

fn collect_inputs(inputs: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    for p in inputs {
        if p.is_dir() {
            let in_dir = list_dir(p, |f| {
                f.extension().is_some_and(|x| {
                    x.eq_ignore_ascii_case("txt") || x.eq_ignore_ascii_case("root")
                })
            })?;
            if in_dir.is_empty() {
                eprintln!("warning: no .txt or .root files in {}", p.display());
            }
            files.extend(in_dir);
        } else if p.is_file() {
            files.push(p.clone());
        } else if let Some(pattern) = p
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .filter(|f| f.contains(['*', '?']))
        {
            let dir = match p.parent() {
                Some(d) if !d.as_os_str().is_empty() => d.to_path_buf(),
                _ => PathBuf::from("."),
            };
            let matched = list_dir(&dir, |f| {
                f.file_name()
                    .is_some_and(|n| wildcard_match(&pattern, &n.to_string_lossy()))
            })?;
            if matched.is_empty() {
                return Err(format!("no files match {}", p.display()));
            }
            files.extend(matched);
        } else {
            return Err(format!("input not found: {}", p.display()));
        }
    }
    Ok(files)
}

/// A `.root` file is a reconstructed volume; everything else is read as a
/// radiograph in text form, as before volumes were supported.
fn is_volume(input: &Path) -> bool {
    input
        .extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("root"))
}

fn output_path(input: &Path, out_dir: Option<&Path>) -> PathBuf {
    let name = input.with_extension("dcm");
    match out_dir {
        Some(d) => d.join(name.file_name().unwrap()),
        None => name,
    }
}

/// Folder for the slices of a volume: named after the input file, next to
/// it or in the output folder. Two volumes of one run never share a folder.
fn volume_dir(input: &Path, out_dir: Option<&Path>) -> PathBuf {
    let stem = input.file_stem().unwrap_or_default();
    match out_dir {
        Some(d) => d.join(stem),
        None => input.with_file_name(stem),
    }
}

/// What applies to the volumes of a run.
struct VolumeRun<'a> {
    cfg: &'a Config,
    ctx: &'a dicom::SeriesContext,
    thickness_mm: f64,
    iteration: Option<i64>,
    force: bool,
}

/// Convert one volume. `Ok(false)`: nothing written, because the output is
/// already there.
fn convert_volume(
    run: &VolumeRun,
    input: &Path,
    dir: &Path,
    series_number: i32,
) -> Result<bool, String> {
    let cfg = run.cfg;
    let stem = input
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let old = ctimage::existing_slices(dir, &stem)?;
    if !old.is_empty() && !run.force {
        println!("skipped (slices exist, use --force)");
        return Ok(false);
    }

    let vol = volume::read_volume(input, &cfg.volume, run.iteration)?;
    let slices = volume::slice(&vol, &cfg.volume, run.thickness_mm)?;

    // Only now, with the new series ready, do the old slices go. All of
    // them: a series that got shorter must not keep the tail of the old one,
    // which would sit in the folder as part of the same volume.
    for f in &old {
        std::fs::remove_file(f).map_err(|e| format!("{}: {e}", f.display()))?;
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let s = ctimage::write_ct_series(
        &slices,
        &vol,
        cfg,
        run.ctx,
        series_number,
        input,
        dir,
        &stem,
    )?;

    let [nx, ny, nz] = vol.dims;
    println!(
        "OK\n        iteration {} of {}..{} ({} entries): {nx} x {ny} x {nz} voxels of {} mm, RSP {:.3}..{:.3}",
        vol.iteration, vol.iterations.0, vol.iterations.1, vol.entries, vol.voxel_mm, s.min, s.max
    );
    println!(
        "        {} slices of {} mm along {}, {} x {} px of {} mm, {} per pixel value",
        s.files,
        slices.thickness_mm,
        cfg.volume.slice_axis.name(),
        slices.cols,
        slices.rows,
        slices.pixel_mm,
        match cfg.volume.output {
            config::Scale::Rsp => format!("RSP {}", s.slope),
            config::Scale::Hu => format!("{} HU-like units, 1000 x (RSP - 1),", s.slope * 1000.0),
        }
    );
    if !old.is_empty() {
        println!(
            "        note: {} slices of an earlier run replaced",
            old.len()
        );
    }
    if slices.leftover_mm > 0.0 {
        println!(
            "        note: the last {} mm along {} do not fill a slice and are not written",
            slices.leftover_mm,
            cfg.volume.slice_axis.name()
        );
    }
    if s.slope_increased {
        println!(
            "        warning: rescale_slope raised to {} to fit 16 bits",
            s.slope
        );
    }
    Ok(true)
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

    let cfg = match cli.config.clone().or_else(Config::locate) {
        Some(p) => {
            println!("Config : {}", p.display());
            Config::load(&p)?
        }
        None => {
            println!("Config : built-in defaults (run with --init-config to create a file)");
            Config::default_config()
        }
    };
    if let Some(t) = cli.slice_thickness {
        config::check_slice_thickness(t).map_err(|e| format!("--slice-thickness {e}"))?;
    }
    let thickness_mm = cli.slice_thickness.unwrap_or(cfg.volume.slice_thickness_mm);
    let iteration = match (cli.iteration, cfg.volume.iteration) {
        (Some(n), _) => Some(i64::from(n)),
        (None, -1) => None,
        (None, n) => Some(n),
    };

    let files = collect_inputs(&cli.inputs)?;
    if files.is_empty() {
        return Err("no input files".into());
    }
    let volumes = files.iter().filter(|f| is_volume(f)).count();
    let radiographs = files.len() - volumes;
    if radiographs > 0 {
        println!(
            "         WEPL unit in file: {}, stored as {} | pixel spacing {} x {} mm | SAD {} mm, SID {} mm",
            cfg.input.wepl_unit.name(),
            cfg.image.output_unit.name(),
            cfg.image.pixel_spacing_mm[0],
            cfg.image.pixel_spacing_mm[1],
            cfg.geometry.radiation_machine_sad_mm,
            cfg.geometry.rt_image_sid_mm
        );
    }
    if volumes > 0 {
        let v = &cfg.volume;
        println!(
            "         Volumes: iteration {}, slices of {} along {} | +X +Y +Z of the grid = {:?} {:?} {:?} of the patient | stored as {}",
            iteration.map_or("last".into(), |n| n.to_string()),
            if thickness_mm == 0.0 {
                "the voxel size".into()
            } else {
                format!("{thickness_mm} mm")
            },
            v.slice_axis.name(),
            v.patient_axes[0],
            v.patient_axes[1],
            v.patient_axes[2],
            match v.output {
                config::Scale::Rsp => "RSP",
                config::Scale::Hu => "1000 x (RSP - 1)",
            }
        );
    }
    if let Some(d) = &cli.out_dir {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }

    let ctx = dicom::SeriesContext::new(&cfg);
    let volume_run = VolumeRun {
        cfg: &cfg,
        ctx: &ctx,
        thickness_mm,
        iteration,
        force: cli.force,
    };
    let mut ok = 0;
    let mut failed = 0;
    // Radiographs are numbered within their series, volumes get a series
    // each: both count only their own kind.
    let mut radiograph_number = 0;
    let mut volume_series = cfg.volume.series_number;
    for (i, input) in files.iter().enumerate() {
        if is_volume(input) {
            let dir = volume_dir(input, cli.out_dir.as_deref());
            print!(
                "[{}/{}] {} -> {}{} ... ",
                i + 1,
                files.len(),
                input.display(),
                dir.display(),
                std::path::MAIN_SEPARATOR
            );
            let _ = std::io::stdout().flush();
            let series_number = volume_series;
            volume_series = volume_series.saturating_add(1);
            match convert_volume(&volume_run, input, &dir, series_number) {
                Ok(true) => ok += 1,
                Ok(false) => {}
                Err(e) => {
                    failed += 1;
                    println!("FAILED\n        {e}");
                }
            }
            continue;
        }

        radiograph_number += 1;
        let out = output_path(input, cli.out_dir.as_deref());
        print!(
            "[{}/{}] {} -> {} ... ",
            i + 1,
            files.len(),
            input.display(),
            out.display()
        );
        let _ = std::io::stdout().flush();
        if out.exists() && !cli.force {
            println!("skipped (exists, use --force)");
            continue;
        }
        let result = reader::read_root_scan(input, &cfg.input).and_then(|img| {
            rtimage::write_rt_image(&img, &cfg, &ctx, radiograph_number, input, &out)
                .map(|s| (img, s))
        });
        match result {
            Ok((img, s)) => {
                ok += 1;
                let u = cfg.image.output_unit.name();
                println!(
                    "OK\n        {} x {} px (x {}..{}, y {}..{}), {} entries, WEPL {:.3}..{:.3} {u}, slope {} {u}",
                    img.cols,
                    img.rows,
                    img.x_range.0,
                    img.x_range.1,
                    img.y_range.0,
                    img.y_range.1,
                    img.entries,
                    s.min,
                    s.max,
                    s.slope
                );
                if img.missing > 0 {
                    println!(
                        "        note: {} pixels missing/NaN set to {}",
                        img.missing, cfg.input.missing_value
                    );
                }
                if img.duplicates > 0 {
                    println!(
                        "        warning: {} duplicate (x, y) entries, last value kept",
                        img.duplicates
                    );
                }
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
    if radiographs > 0 {
        println!(
            "                                Series UID {}",
            ctx.series_uid
        );
    }
    if failed > 0 {
        return Err(format!("{failed} file(s) failed"));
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

    #[test]
    fn numbered_files_sort_numerically() {
        let mut v: Vec<PathBuf> = [
            "RG_Output_10.txt",
            "RG_Output_2.txt",
            "RG_Output_1.txt",
            "RG_Output_0.txt",
        ]
        .iter()
        .map(PathBuf::from)
        .collect();
        v.sort_by_cached_key(|p| natural_key(p));
        let names: Vec<_> = v.iter().map(|p| p.to_string_lossy().into_owned()).collect();
        assert_eq!(
            names,
            [
                "RG_Output_0.txt",
                "RG_Output_1.txt",
                "RG_Output_2.txt",
                "RG_Output_10.txt"
            ]
        );
    }

    #[test]
    fn wildcards_match_file_names() {
        assert!(wildcard_match("RG_Output_*.txt", "RG_Output_12.txt"));
        assert!(wildcard_match("rg_output_?.TXT", "RG_Output_3.txt"));
        assert!(!wildcard_match("RG_Output_?.txt", "RG_Output_12.txt"));
        assert!(!wildcard_match("*.txt", "RG_Output_0.dcm"));
        assert!(wildcard_match("*", "anything"));
    }

    #[test]
    fn a_volume_gets_a_folder_named_after_its_file() {
        let input = Path::new("data").join("RSP_7.root");
        assert_eq!(volume_dir(&input, None), Path::new("data").join("RSP_7"));
        assert_eq!(
            volume_dir(&input, Some(Path::new("out"))),
            Path::new("out").join("RSP_7")
        );
        assert!(is_volume(&input));
        assert!(is_volume(Path::new("RSP_7.ROOT")));
        assert!(!is_volume(Path::new("RG_Output_0.txt")));
        assert!(!is_volume(Path::new("root")));
    }

    #[test]
    fn the_cli_definition_is_consistent() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }
}
