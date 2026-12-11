//! End-to-end: run the executable on the ROOT file of tests/data (written by
//! ROOT, see make-fixtures.C there) - a turning water cylinder with an
//! insert of RSP 1.6 - and read back the CT series it wrote.

use dicom_dictionary_std::{tags, uids};
use dicom_object::open_file;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("pct-recon-it-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn data(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name)
}

/// The settings for the phantom: 36 projections of 10 degrees, a field of
/// 6 x 1.2 cm, a grid of 30 x 6 x 30 voxels of 2 mm; the solver of the
/// macros, as they run it (no constraints), unless a test says otherwise.
const CONFIG: &str = "# The phantom of tests/data\n\n\
## [angles]\n\n| key | value |\n|---|---|\n| step_deg | 10.0 |\n| deg_per_time | 10.0 |\n\n\
## [filter]\n\n| key | value |\n|---|---|\n| field_size_cm | [6.0, 1.2] |\n\n\
## [cuts]\n\n| key | value |\n|---|---|\n| cell_size_cm | 0.5 |\n\n\
## [mlp]\n\n| key | value |\n|---|---|\n| step_cm | 0.5 |\n| blocks | 1 |\n\n\
## [reconstruction]\n\n| key | value |\n|---|---|\n| voxels | [30, 6, 30] |\n\
| voxel_size_cm | 0.2 |\n| algorithm | \"dv\" |\n| steps | 5 |\n| iterations | 4 |\n\
| non_negative | false |\n| tv_steps | 0 |\n";

/// The options for OS-SART with its constraints on the phantom.
const SART: [&str; 4] = ["--algorithm", "sart", "--iterations", "8"];

/// Run pct-recon in `dir` (with the configuration above) on the phantom.
fn command(dir: &Path, extra: &[&str]) -> std::process::Output {
    let config = dir.join("pct-recon.md");
    if !config.exists() {
        std::fs::write(&config, CONFIG).unwrap();
    }
    Command::new(env!("CARGO_BIN_EXE_pct-recon"))
        .arg(data("phantom-rotation.root"))
        .arg("--geometry")
        .arg(data("Geometry.txt"))
        .args(["-o", "out"])
        .args(extra)
        .current_dir(dir)
        .output()
        .unwrap()
}

fn text(out: &std::process::Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn run(dir: &Path, extra: &[&str]) -> String {
    let out = command(dir, extra);
    assert!(out.status.success(), "{}", text(&out));
    text(&out)
}

/// A series as a volume `[x][y][z]` of RSP, and its first file.
/// The HU-to-RSP curve of the compiled-in configuration.
fn default_curve() -> rds_pct_core::ctimage::HuCurve {
    let table = rds_pct_core::config::parse_markdown(include_str!("../pct-recon.md")).unwrap();
    let points: Vec<[f64; 2]> = table["volume"]["hu_to_rsp"].clone().try_into().unwrap();
    rds_pct_core::ctimage::HuCurve::new(&points).unwrap()
}

fn volume(folder: &Path) -> (Vec<f64>, dicom_object::DefaultDicomObject) {
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    files.sort();
    assert_eq!(files.len(), 6, "one slice per voxel layer in y");
    let (nx, ny, nz) = (30, 6, 30);
    let mut v = vec![0.0; nx * ny * nz];
    let mut first = None;
    for (k, f) in files.iter().enumerate() {
        let obj = open_file(f).unwrap();
        let slope: f64 = obj
            .element(tags::RESCALE_SLOPE)
            .unwrap()
            .to_float64()
            .unwrap();
        // The default output stores HU: the RSP comes back through the
        // curve, as a planning system with that curve reads it.
        let rescale_type = obj.element(tags::RESCALE_TYPE).unwrap().to_str().unwrap();
        let curve = default_curve();
        let to_rsp = |stored: f64| match rescale_type.trim() {
            "HU" => curve.rsp(stored),
            "RSP" => stored,
            other => panic!("Rescale Type {other}"),
        };
        let bytes = obj.element(tags::PIXEL_DATA).unwrap().to_bytes().unwrap();
        let px: Vec<i16> = bytes
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect();
        // Transverse slices from the feet up (y), rows z, columns x.
        for z in 0..nz {
            for x in 0..nx {
                v[(x * ny + k) * nz + z] = to_rsp(f64::from(px[z * nx + x]) * slope);
            }
        }
        if k == 0 {
            first = Some(obj);
        }
    }
    (v, first.unwrap())
}

/// Mean RSP of the voxels (all y) whose centre is where `pick(x, z)` says.
fn mean(v: &[f64], pick: impl Fn(f64, f64) -> bool) -> f64 {
    let (mut sum, mut n) = (0.0, 0);
    for x in 0..30 {
        for z in 0..30 {
            let (cx, cz) = (-3.0 + 0.2 * (x as f64 + 0.5), -3.0 + 0.2 * (z as f64 + 0.5));
            if pick(cx, cz) {
                for y in 0..6 {
                    sum += v[(x * 6 + y) * 30 + z];
                    n += 1;
                }
            }
        }
    }
    assert!(n > 0);
    sum / n as f64
}

#[test]
fn a_turning_cylinder_with_an_insert_is_reconstructed() {
    let dir = temp_dir("phantom");
    let report = run(&dir, &["--device", "cpu"]);
    assert!(report.contains("read 28 800"), "{report}");
    assert!(report.contains("DICOM: 20 CT series"), "{report}");

    let root = dir.join("out").join("phantom-rotation");
    let (v, obj) = volume(&root.join("RSP_it04_step5"));
    assert_eq!(
        obj.element(tags::SOP_CLASS_UID)
            .unwrap()
            .to_str()
            .unwrap()
            .trim_end_matches('\0'),
        uids::CT_IMAGE_STORAGE
    );
    let r = |x: f64, z: f64| (x * x + z * z).sqrt();
    let insert = |x: f64, z: f64| ((x - 0.8) * (x - 0.8) + z * z).sqrt();
    let water = mean(&v, |x, z| r(x, z) < 1.6 && insert(x, z) > 0.9);
    let bone = mean(&v, |x, z| insert(x, z) < 0.35);
    let air = mean(&v, |x, z| r(x, z) > 2.4 && r(x, z) < 2.9);
    assert!((water - 1.0).abs() < 0.05, "water {water}");
    assert!((bone - 1.6).abs() < 0.15, "insert {bone}");
    assert!(air.abs() < 0.1, "air {air}");

    // Every step of every iteration has its series, and the steps of an
    // iteration move towards its result.
    for it in 1..=4 {
        for step in 1..=5 {
            assert!(root.join(format!("RSP_it{it:02}_step{step}")).is_dir());
        }
    }
    let (first, _) = volume(&root.join("RSP_it01_step1"));
    let water_first = mean(&first, |x, z| r(x, z) < 1.6 && insert(x, z) > 0.9);
    assert!((water_first - 1.0).abs() > (water - 1.0).abs());
}

/// The phantom with OS-SART: RSP >= 0 everywhere and a few total-variation
/// steps after every iteration.
fn sart_config(dir: &Path) {
    std::fs::write(
        dir.join("pct-recon.md"),
        CONFIG
            .replace("| non_negative | false |", "| non_negative | true |")
            .replace("| tv_steps | 0 |", "| tv_steps | 5 |\n| tv_weight | 0.02 |"),
    )
    .unwrap();
}

#[test]
fn os_sart_reconstructs_the_phantom_without_negative_rsp() {
    let dir = temp_dir("sart");
    sart_config(&dir);
    let mut args = vec!["--device", "cpu"];
    args.extend(SART);
    let report = run(&dir, &args);
    assert!(
        report.contains("OS-SART, 8 iterations of 12 subsets"),
        "{report}"
    );
    assert!(report.contains("DICOM: 8 CT series"), "{report}");
    let root = dir.join("out").join("phantom-rotation");
    // One series per iteration: OS-SART has no steps.
    assert!(root.join("RSP_it01").is_dir() && !root.join("RSP_it01_step1").exists());
    let (v, _) = volume(&root.join("RSP_it08"));
    assert!(v.iter().all(|r| *r >= 0.0), "negative RSP");
    let r = |x: f64, z: f64| (x * x + z * z).sqrt();
    let insert = |x: f64, z: f64| ((x - 0.8) * (x - 0.8) + z * z).sqrt();
    let water = mean(&v, |x, z| r(x, z) < 1.6 && insert(x, z) > 0.9);
    let bone = mean(&v, |x, z| insert(x, z) < 0.35);
    let air = mean(&v, |x, z| r(x, z) > 2.4 && r(x, z) < 2.9);
    assert!((water - 1.0).abs() < 0.05, "water {water}");
    assert!((bone - 1.6).abs() < 0.15, "insert {bone}");
    assert!(air < 0.05, "air {air}");
}

#[test]
fn the_volume_does_not_depend_on_the_number_of_threads() {
    for sart in [false, true] {
        let one = temp_dir(&format!("threads-1-{sart}"));
        let many = temp_dir(&format!("threads-5-{sart}"));
        let args = |t: &'static str| {
            let mut a = vec![
                "--device",
                "cpu",
                "--last-step-only",
                "--iterations",
                "2",
                "--threads",
                t,
            ];
            if sart {
                a.extend(["--algorithm", "sart"]);
            }
            a
        };
        if sart {
            sart_config(&one);
            sart_config(&many);
        }
        run(&one, &args("1"));
        run(&many, &args("5"));
        let series = Path::new("out").join("phantom-rotation").join("RSP_it02");
        let (a, _) = volume(&one.join(&series));
        let (b, _) = volume(&many.join(&series));
        assert_eq!(a, b, "OS-SART: {sart}");
    }
}

#[test]
fn the_gpu_gives_the_volume_of_the_processors() {
    for sart in [false, true] {
        let gpu = temp_dir(&format!("gpu-{sart}"));
        let cpu = temp_dir(&format!("cpu-{sart}"));
        let args = |device: &'static str| {
            let mut a = vec!["--device", device, "--last-step-only", "--iterations", "3"];
            if sart {
                a.extend(["--algorithm", "sart"]);
            }
            a
        };
        if sart {
            sart_config(&gpu);
            sart_config(&cpu);
        }
        let report = run(&gpu, &args("gpu"));
        if !report.contains("Device: GPU") {
            eprintln!("skipped: no graphics card ({report})");
            return;
        }
        run(&cpu, &args("cpu"));
        let series = Path::new("out").join("phantom-rotation").join("RSP_it03");
        let (g, _) = volume(&gpu.join(&series));
        let (c, _) = volume(&cpu.join(&series));
        let worst = g
            .iter()
            .zip(&c)
            .fold(0.0f64, |m, (a, b)| m.max((a - b).abs()));
        assert!(worst <= 0.003, "OS-SART {sart}: largest difference {worst}");
    }
}

#[test]
fn an_earlier_run_is_kept_unless_forced() {
    let dir = temp_dir("force");
    let args = ["--device", "cpu", "--last-step-only", "--iterations", "1"];
    run(&dir, &args);
    let out = command(&dir, &args);
    assert!(!out.status.success());
    assert!(text(&out).contains("use --force"), "{}", text(&out));
    let mut forced = args.to_vec();
    forced.push("--force");
    run(&dir, &forced);
}

#[test]
fn a_missing_column_fails_before_any_work() {
    let dir = temp_dir("column");
    std::fs::write(
        dir.join("pct-recon.md"),
        format!("{CONFIG}\n## [input]\n\n| key | value |\n|---|---|\n| wepl_column | \"nope\" |\n"),
    )
    .unwrap();
    let out = command(&dir, &["--device", "cpu"]);
    assert!(!out.status.success());
    assert!(text(&out).contains("nope"), "{}", text(&out));
    assert!(!dir.join("out").exists());
}

#[test]
fn init_config_writes_the_template() {
    let dir = temp_dir("init");
    let run_init = |extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_pct-recon"))
            .arg("--init-config")
            .args(extra)
            .current_dir(&dir)
            .output()
            .unwrap()
    };
    assert!(run_init(&[]).status.success());
    let text = std::fs::read_to_string(dir.join("pct-recon.md")).unwrap();
    assert!(text.starts_with("# pct-recon configuration"));
    assert!(
        !run_init(&[]).status.success(),
        "no overwrite without --force"
    );
    assert!(run_init(&["--force"]).status.success());
}

/// The RSP of every iteration in RSP_macro.root - what the original
/// macros made of the phantom (see run_macros.C) - as volumes `[x][y][z]`.
fn macro_volumes() -> Vec<Vec<f64>> {
    use rds_pct_core::rootfile::{Column, RootFile};
    let path = data("RSP_macro.root");
    let mut file = RootFile::open(&path).unwrap();
    let tree = file.tree("ntuple").unwrap();
    let names = ["It", "X", "Y", "Z", "RSP"];
    let mut columns: Vec<Vec<f32>> = Vec::new();
    for name in names {
        let mut v = vec![0.0f32; tree.entries as usize];
        Column::new(tree.branch(name).unwrap())
            .read(&mut file, 0, &mut v)
            .unwrap();
        columns.push(v);
    }
    // The header entry: iterations, then the grid.
    assert_eq!(
        (columns[0][0], columns[1][0], columns[2][0], columns[3][0]),
        (4.0, 30.0, 6.0, 30.0)
    );
    let mut volumes = vec![vec![0.0; 30 * 6 * 30]; 5];
    let entries = columns[0].iter().zip(&columns[1]).zip(&columns[2]);
    for (((it, x), y), (z, rsp)) in entries.zip(columns[3].iter().zip(&columns[4])).skip(1) {
        let [it, x, y, z] = [*it, *x, *y, *z].map(|v| v as usize);
        volumes[it][(x * 6 + y) * 30 + z] = f64::from(*rsp);
    }
    volumes
}

#[test]
fn the_volume_is_the_one_of_the_macro() {
    // The macros differ on purpose in a few details (docs/pct-recon.md,
    // "Compared with the macros"): the direction of entry of a path, how a
    // path is cut and rounded, the range tables. What that leaves is far
    // below the noise of the reconstruction.
    let dir = temp_dir("macro");
    run(&dir, &["--device", "cpu", "--last-step-only"]);
    let reference = macro_volumes();
    let root = dir.join("out").join("phantom-rotation");
    for (it, expected) in reference.iter().enumerate().skip(1) {
        let (v, _) = volume(&root.join(format!("RSP_it{it:02}")));
        let (mut sum, mut sum2, mut n) = (0.0, 0.0, 0);
        for x in 0..30 {
            for z in 0..30 {
                let (cx, cz) = (-2.9 + 0.2 * x as f64, -2.9 + 0.2 * z as f64);
                if (cx * cx + cz * cz).sqrt() >= 3.0 {
                    continue;
                }
                for y in 0..6 {
                    let k = (x * 6 + y) * 30 + z;
                    let d = v[k] - expected[k];
                    sum += d;
                    sum2 += d * d;
                    n += 1;
                }
            }
        }
        let (mean, rms) = (sum / n as f64, (sum2 / n as f64).sqrt());
        assert!(mean.abs() < 0.002, "iteration {it}: mean difference {mean}");
        assert!(rms < 0.02, "iteration {it}: RMS difference {rms}");
    }
}
