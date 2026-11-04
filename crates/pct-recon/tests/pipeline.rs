//! End-to-end: a synthetic single-event data set of a cylinder phantom with
//! an insert, run through every stage of the executable, and the DICOM CT
//! series read back.

use dicom_dictionary_std::tags;
use dicom_object::open_file;
use pct_recon::hull::HullVolume;
use pct_recon::rng::Rng;
use pct_recon::table::Table;
use std::path::{Path, PathBuf};
use std::process::Command;

const FW: f64 = 0.101;
const SX: f64 = 660.0;
const SY: f64 = 730.0;
const Z_UX: f64 = -26.0 + 0.4;
const Z_UY: f64 = -26.0 - 0.4;
const Z_DX: f64 = 26.0 + 0.1;
const Z_DY: f64 = 26.0 - 0.1;
const DISC_R: f64 = 4.0;
const INSERT: (f64, f64, f64, f64) = (2.0, 0.0, 1.0, 0.5); // x, z, radius, extra RSP

fn nominal(m: f64) -> f64 {
    -191.75 * FW + 0.5 * FW * m
}

fn index_of(pos: f64) -> f64 {
    ((pos + 191.75 * FW) / (0.5 * FW)).round().clamp(0.0, 767.0)
}

/// Chord of the line p0 + s d (d normalised, in the x-z plane) through a circle.
fn chord(p0: (f64, f64), d: (f64, f64), c: (f64, f64), r: f64) -> f64 {
    let (vx, vz) = (c.0 - p0.0, c.1 - p0.1);
    let dist = (vx * d.1 - vz * d.0).abs();
    if dist >= r {
        0.0
    } else {
        2.0 * (r * r - dist * dist).sqrt()
    }
}

/// Events of 36 projections of the phantom: nominal fibre indices of
/// straight lines from the virtual source, WEPL = path through the object;
/// the downstream hits get 1.5 mm of scattering-like spread (the
/// statistical cuts rely on populated displacement histograms, as with
/// real data).
const SCATTER_CM: f64 = 0.15;

fn write_events(path: &Path, per_angle: usize) {
    let mut rng = Rng::new(2024);
    let gauss = |rng: &mut Rng| {
        let u1 = rng.next_f64().max(1e-12);
        let u2 = rng.next_f64();
        (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
    };
    let mut t = Table::new(&[
        "E0", "Xmu", "Ymu", "Xmd", "Ymd", "wepl", "wepl_e", "chi2", "t",
    ]);
    for a in 0..36 {
        let th = (10.0 * a as f64).to_radians();
        let (s, c) = th.sin_cos();
        for _ in 0..per_angle {
            let xmu = index_of(rng.uniform(-5.5, 5.5));
            let ymu = index_of(rng.uniform(-0.9, 0.9));
            let xu = nominal(xmu);
            let yu = nominal(ymu);
            let tan_x = xu / (SX + Z_UX);
            let tan_y = yu / (SY + Z_UY);
            let xmd = index_of(xu + tan_x * (Z_DX - Z_UX) + SCATTER_CM * gauss(&mut rng));
            let ymd = index_of(yu + tan_y * (Z_DY - Z_UY) + SCATTER_CM * gauss(&mut rng));
            // the line in the tracker frame; the object is rotated by th
            let norm = (1.0 + tan_x * tan_x).sqrt();
            let d = (tan_x / norm, 1.0 / norm);
            let p0 = (xu - tan_x * Z_UX, 0.0);
            let insert_centre = (INSERT.0 * c + INSERT.1 * s, -INSERT.0 * s + INSERT.1 * c);
            let wepl = chord(p0, d, (0.0, 0.0), DISC_R)
                + INSERT.3 * chord(p0, d, insert_centre, INSERT.2)
                + 0.03 * gauss(&mut rng);
            t.push_row(&[
                200.0,
                xmu as f32,
                ymu as f32,
                xmd as f32,
                ymd as f32,
                wepl as f32,
                wepl as f32,
                1.0,
                a as f32,
            ]);
        }
    }
    t.write_text(path).unwrap();
}

const CONFIG: &str = r#"
[input]
events = "events.txt"
[geometry]
upstream_offset_x_cm = 0.0
upstream_offset_y_cm = 0.0
downstream_offset_x_cm = 0.0
downstream_offset_y_cm = 0.0
[selection]
simulation = false
cut_pixel_size_cm = 0.5
[radiograph]
pixel_size_cm = 0.2
pixels_x = 60
pixels_y = 10
axis_rows = [0, 9]
[filter]
field_size_x_cm = 12.0
field_size_y_cm = 2.2
[mlp]
blocks = 2
[reconstruction]
voxel_size_cm = 0.2
voxels_x = 60
voxels_y = 10
voxels_z = 60
iterations = 5
steps = 5
[export]
projection = "xz"
window = []
"#;

fn run(args: &[&str], cwd: &Path) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_pct-recon"))
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success(),
        "pct-recon {}\nstdout:\n{stdout}\nstderr:\n{}",
        args.join(" "),
        String::from_utf8_lossy(&out.stderr)
    );
    stdout
}

fn scan_value(path: &Path, x: usize, y: usize) -> f64 {
    let t = Table::read(path).unwrap();
    let (cx, cy) = (t.column_index("x").unwrap(), t.column_index("y").unwrap());
    let cv = 2;
    (0..t.rows)
        .find(|&r| t.get(r, cx) as usize == x && t.get(r, cy) as usize == y)
        .map(|r| t.get(r, cv) as f64)
        .unwrap()
}

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("pct-recon-it-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn reconstructs_the_phantom_and_writes_dicom() {
    let dir = temp_dir("pipeline");
    write_events(&dir.join("events.txt"), 4000);
    std::fs::write(dir.join("pct-recon.toml"), CONFIG).unwrap();
    let out = dir.join("run");
    let o = out.to_str().unwrap();

    // ---- radiographs ----
    let log = run(&["radiograph", "-o", o], &dir);
    assert!(log.contains("36 radiographs"), "{log}");
    let rg0 = out.join("radiographs").join("RG_Output_0.txt");
    // at angle 0 the central pixel sees the disc only (8 cm), x = 2 cm the insert too
    let centre = scan_value(&rg0, 30, 5);
    assert!((centre - 8.0).abs() < 0.4, "centre WEPL {centre}");
    let insert = scan_value(&rg0, 40, 5);
    assert!(
        (insert - (2.0 * (16.0f64 - 4.0).sqrt() + 1.0)).abs() < 0.5,
        "insert WEPL {insert}"
    );
    assert!(out.join("radiographs").join("Angle090.png").is_file());
    assert!(
        out.join("radiographs")
            .join("dicom")
            .join("RG_Output_9.dcm")
            .is_file()
    );

    // ---- 3-D pipeline ----
    run(&["filter", "-o", o], &dir);
    assert!(out.join("filtered.bin").is_file());
    run(&["mlp", "-o", o], &dir);
    assert!(out.join("mlp_steps_0.bin").is_file() && out.join("mlp_steps_1.bin").is_file());
    let log = run(&["reconstruct", "-o", o], &dir);
    assert!(log.contains("iteration 5"), "{log}");
    assert!(out.join("rsp_0.bin").is_file() && out.join("rsp_1.bin").is_file());
    let log = run(&["export", "-o", o], &dir);
    assert!(log.contains("2 block(s)"), "{log}");

    // the x-z projection sums the 10 slices of 2 mm: 2 cm of WET through the disc
    let wet = out.join("wet_xz_it5.txt");
    let v = scan_value(&wet, 30, 30);
    assert!((v - 2.0).abs() < 0.4, "WET at the centre {v}");
    let v = scan_value(&wet, 2, 30);
    assert!(v.abs() < 0.4, "WET outside {v}");
    assert!(out.join("wet_xz_it5.png").is_file());

    // the CT series: slice 5, rows along z, columns along x, HU = 1000 (RSP - 1)
    let ct = out.join("dicom").join("ct_0005.dcm");
    let obj = open_file(&ct).unwrap();
    assert_eq!(
        obj.element(tags::MODALITY)
            .unwrap()
            .to_str()
            .unwrap()
            .trim(),
        "CT"
    );
    let cols = obj
        .element(tags::COLUMNS)
        .unwrap()
        .to_int::<usize>()
        .unwrap();
    assert_eq!(cols, 60);
    let intercept = obj
        .element(tags::RESCALE_INTERCEPT)
        .unwrap()
        .to_float64()
        .unwrap();
    let slope = obj
        .element(tags::RESCALE_SLOPE)
        .unwrap()
        .to_float64()
        .unwrap();
    assert_eq!((intercept, slope), (-1000.0, 1.0));
    let bytes = obj.element(tags::PIXEL_DATA).unwrap().to_bytes().unwrap();
    let px: Vec<i16> = bytes
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect();
    let hu = |x: usize, z: usize| px[z * cols + x] as f64 * slope + intercept;
    // averages of 3 x 3 voxels against the noise
    let mean = |x: usize, z: usize| {
        let mut s = 0.0;
        for dx in 0..3 {
            for dz in 0..3 {
                s += hu(x + dx - 1, z + dz - 1);
            }
        }
        s / 9.0
    };
    let water = mean(30, 30);
    let insert = mean(40, 30);
    let air = mean(5, 30);
    assert!(water.abs() < 150.0, "disc HU {water}");
    assert!((insert - 500.0).abs() < 200.0, "insert HU {insert}");
    assert!((air + 1000.0).abs() < 150.0, "outside HU {air}");
    assert!(out.join("dicom").join("ct_0010.dcm").is_file());
    assert!(out.join("dicom").join("wet_xz_it5.dcm").is_file());

    // ---- hull and conversions ----
    run(&["hull", "--cut", "0.5", "-o", o], &dir);
    let h = HullVolume::read(&out.join("hull.bin")).unwrap();
    assert_eq!(h.get(30, 5, 30), 0);
    assert!(h.get(5, 5, 30) > 0);
    let txt = out.join("rsp_0.txt");
    run(&["convert", "run/rsp_0.bin", txt.to_str().unwrap()], &dir);
    let t = Table::read(&txt).unwrap();
    assert_eq!(t.names, ["It", "X", "Y", "Z", "RSP", "dev"]);
    assert_eq!(t.rows, 1 + 6 * 60 * 10 * 60);
}

#[test]
fn init_config_writes_the_template() {
    let dir = temp_dir("init");
    run(&["--init-config"], &dir);
    let text = std::fs::read_to_string(dir.join("pct-recon.toml")).unwrap();
    assert!(text.contains("fiber_position = \"nominal\""));
    // a second run refuses to overwrite
    let out = Command::new(env!("CARGO_BIN_EXE_pct-recon"))
        .args(["--init-config"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(!out.status.success());
}
