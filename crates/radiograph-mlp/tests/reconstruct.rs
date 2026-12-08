//! End-to-end: run the executable on the ROOT file of tests/data (written by
//! ROOT, see make-fixtures.C there) and read back what it wrote.

use dicom_dictionary_std::{tags, uids};
use dicom_object::open_file;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("radiograph-mlp-it-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn data(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name)
}

/// The particles: two beam energies, two projections, 3600 entries.
fn particles() -> PathBuf {
    data("weplator-2energies.root")
}

/// The reconstruction RG_Output_macro.txt was made with: the geometry of
/// the fixture, 24 x 18 pixels of 0.1 cm, cut cells of 0.3 cm, t = 0.
fn settings() -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = vec!["--geometry".into(), data("Geometry.txt").into()];
    for a in [
        "--columns",
        "24",
        "--rows",
        "18",
        "--cut-cell-size",
        "0.3",
        "--time",
        "0",
    ] {
        args.push(a.into());
    }
    args
}

fn command(args: &[&OsStr], cwd: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_radiograph-mlp"))
        .args(args)
        .current_dir(cwd)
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

/// Run and expect success; returns what was printed.
fn run(args: &[&OsStr], cwd: &Path) -> String {
    let out = command(args, cwd);
    assert!(out.status.success(), "{}", text(&out));
    text(&out)
}

/// Run and expect failure; returns what was printed.
fn run_fails(args: &[&OsStr], cwd: &Path) -> String {
    let out = command(args, cwd);
    assert!(!out.status.success(), "{}", text(&out));
    text(&out)
}

/// Run on the particles with the settings of the fixture and `extra`.
fn reconstruct(dir: &Path, extra: &[&str]) -> String {
    let particles = particles();
    let settings = settings();
    let mut args: Vec<&OsStr> = vec![particles.as_os_str()];
    args.extend(settings.iter().map(|a| a.as_os_str()));
    args.extend([OsStr::new("-o"), dir.as_os_str()]);
    args.extend(extra.iter().map(OsStr::new));
    run(&args, dir)
}

/// A ROOT scan `x:y:WEPL` as `[x][y]`.
fn read_scan(path: &Path) -> Vec<Vec<f64>> {
    let mut image: Vec<Vec<f64>> = Vec::new();
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let fields: Vec<&str> = line.split('*').map(str::trim).collect();
        // "* row * x * y * WEPL *" splits into "", row, x, y, WEPL, "".
        let (Some(x), Some(y), Some(w)) = (
            fields.get(2).and_then(|f| f.parse::<usize>().ok()),
            fields.get(3).and_then(|f| f.parse::<usize>().ok()),
            fields.get(4).and_then(|f| f.parse::<f64>().ok()),
        ) else {
            continue;
        };
        if image.len() <= x {
            image.resize(x + 1, Vec::new());
        }
        if image[x].len() <= y {
            image[x].resize(y + 1, f64::NAN);
        }
        image[x][y] = w;
    }
    image
}

fn assert_same_image(a: &[Vec<f64>], b: &[Vec<f64>], tolerance: f64) {
    assert_eq!(a.len(), b.len());
    for (x, (ca, cb)) in a.iter().zip(b).enumerate() {
        assert_eq!(ca.len(), cb.len());
        for (y, (va, vb)) in ca.iter().zip(cb).enumerate() {
            assert!(
                (va - vb).abs() <= tolerance,
                "pixel ({x}, {y}): {va} and {vb}"
            );
        }
    }
}

fn str_of(obj: &dicom_object::DefaultDicomObject, tag: dicom_core::Tag) -> String {
    obj.element(tag)
        .unwrap()
        .to_str()
        .unwrap()
        .trim()
        .to_string()
}

#[test]
fn the_radiograph_is_the_one_of_the_macro() {
    // RG_Output_macro.txt is what Radiograph_MLP.C itself, run in ROOT,
    // makes of the same particles with the same geometry and parameters.
    let dir = temp_dir("macro");
    let printed = reconstruct(&dir, &["--txt", "--no-dicom"]);
    // The macro prints the number of particles it uses: 1491.
    assert!(
        printed.contains("3600 particles read, 1491 used"),
        "{printed}"
    );
    assert!(printed.contains("2 beam energies"), "{printed}");

    let ours = read_scan(&dir.join("weplator-2energies_t0.txt"));
    let macro_ = read_scan(&data("RG_Output_macro.txt"));
    assert_eq!((ours.len(), ours[0].len()), (24, 18));
    // The macro prints single precision, eight digits: 1e-5 cm is the
    // last of them at 17 cm.
    assert_same_image(&ours, &macro_, 1e-5);

    // The fixture is not a flat image that would pass in any orientation:
    // thin on the left, thick on the right, thicker towards the top.
    assert!(ours[4][9] > 4.5 && ours[4][9] < 5.5, "{}", ours[4][9]);
    assert!(ours[19][9] > 16.5 && ours[19][9] < 17.5, "{}", ours[19][9]);
    assert!(ours[19][15] > ours[19][3] + 0.3);
    // No particle, no value: the rim of the image is empty.
    assert_eq!(ours[0][0], 0.0);
    assert!(!dir.join("weplator-2energies_t0.dcm").exists());
}

#[test]
fn the_rt_image_holds_the_radiograph_with_y_up() {
    let dir = temp_dir("dicom");
    reconstruct(&dir, &["--txt"]);
    let scan = read_scan(&dir.join("weplator-2energies_t0.txt"));
    let obj = open_file(dir.join("weplator-2energies_t0.dcm")).unwrap();

    assert_eq!(
        obj.meta().media_storage_sop_class_uid(),
        uids::RT_IMAGE_STORAGE
    );
    assert_eq!(str_of(&obj, tags::MODALITY), "RTIMAGE");
    assert_eq!(
        str_of(&obj, tags::MANUFACTURER_MODEL_NAME),
        "radiograph-mlp"
    );
    assert_eq!(
        str_of(&obj, tags::SOFTWARE_VERSIONS),
        env!("CARGO_PKG_VERSION")
    );
    assert!(
        obj.meta()
            .implementation_version_name
            .as_deref()
            .unwrap()
            .starts_with("RADMLP_")
    );
    assert_eq!(
        obj.element(tags::ROWS).unwrap().to_int::<u16>().unwrap(),
        18
    );
    assert_eq!(
        obj.element(tags::COLUMNS).unwrap().to_int::<u16>().unwrap(),
        24
    );
    // Pixels of 0.1 cm, WET in mm at 0.01 mm per pixel value.
    assert_eq!(str_of(&obj, tags::IMAGE_PLANE_PIXEL_SPACING), "1\\1");
    assert_eq!(str_of(&obj, tags::RESCALE_SLOPE), "0.01");
    assert_eq!(str_of(&obj, tags::RESCALE_INTERCEPT), "0");
    assert_eq!(str_of(&obj, tags::RESCALE_TYPE), "WEPL_MM");
    // Centre of the top-left pixel, image centred on the beam axis.
    assert_eq!(str_of(&obj, tags::RT_IMAGE_POSITION), "-11.5\\8.5");
    // The label is the file name, as far as 16 characters go.
    assert_eq!(str_of(&obj, tags::RT_IMAGE_LABEL), "weplator-2energi");
    assert_eq!(str_of(&obj, tags::INSTANCE_NUMBER), "1");
    let derivation = str_of(&obj, tags::DERIVATION_DESCRIPTION);
    assert!(
        derivation.contains("'weplator-2energies.root'")
            && derivation.contains("1491 of 3600")
            && derivation.contains("24 x 18 pixels of 1 mm"),
        "{derivation}"
    );

    // Every pixel: column = x, top row = highest y, WET in units of 0.01 mm.
    let bytes = obj.element(tags::PIXEL_DATA).unwrap().to_bytes().unwrap();
    assert_eq!(bytes.len(), 24 * 18 * 2);
    for (col, column) in scan.iter().enumerate() {
        for row in 0..18 {
            let k = 2 * (row * 24 + col);
            let pixel = u16::from_le_bytes([bytes[k], bytes[k + 1]]);
            let wet_cm = column[17 - row];
            let expected = (wet_cm * 10.0 / 0.01).round();
            // The text has eight digits: the pixel may be one step off.
            assert!(
                (f64::from(pixel) - expected).abs() <= 1.0,
                "row {row}, column {col}: pixel {pixel}, WET {wet_cm} cm"
            );
        }
    }
}

#[test]
fn the_orientation_and_the_empty_value_follow_the_configuration() {
    let dir = temp_dir("orientation");
    std::fs::write(
        dir.join("radiograph-mlp.toml"),
        "[image]\ny_axis_up = false\nx_axis_right = false\noutput_unit = \"cm\"\n\
         rescale_slope = 0.001\nempty_value_cm = 1.0\n",
    )
    .unwrap();
    let printed = reconstruct(&dir, &["--txt"]);
    assert!(
        printed.contains("Config : radiograph-mlp.toml"),
        "{printed}"
    );
    let scan = read_scan(&dir.join("weplator-2energies_t0.txt"));
    let obj = open_file(dir.join("weplator-2energies_t0.dcm")).unwrap();
    assert_eq!(str_of(&obj, tags::RESCALE_TYPE), "WEPL_CM");
    assert_eq!(str_of(&obj, tags::RESCALE_SLOPE), "0.001");
    let bytes = obj.element(tags::PIXEL_DATA).unwrap().to_bytes().unwrap();
    let pixel = |row: usize, col: usize| {
        let k = 2 * (row * 24 + col);
        f64::from(u16::from_le_bytes([bytes[k], bytes[k + 1]]))
    };
    // y = 0 on top, the highest x on the left, WET in units of 0.001 cm.
    for (x, y) in [(4, 9), (19, 9), (19, 15), (12, 2)] {
        let expected = (scan[x][y] / 0.001).round();
        assert!((pixel(y, 23 - x) - expected).abs() <= 1.0, "({x}, {y})");
    }
    // The empty corner holds the empty value, in the text and in the pixels.
    assert_eq!(scan[0][0], 1.0);
    assert_eq!(pixel(0, 23), 1000.0);
}

#[test]
fn a_picture_is_written_on_request() {
    let dir = temp_dir("png");
    let printed = reconstruct(&dir, &["--png"]);
    assert!(printed.contains("picture:"), "{printed}");
    let png = std::fs::read(dir.join("weplator-2energies_t0.png")).unwrap();
    assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    assert_eq!(&png[12..16], b"IHDR");
    // 24 x 18 pixels at the largest automatic scale, and the margins.
    let width = u32::from_be_bytes(png[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(png[20..24].try_into().unwrap());
    assert!(width > 24 * 33 && height > 18 * 33, "{width} x {height}");
    assert!(dir.join("weplator-2energies_t0.dcm").exists());
    assert!(!dir.join("weplator-2energies_t0.txt").exists());
}

#[test]
fn the_image_does_not_depend_on_the_number_of_threads() {
    let dir = temp_dir("threads");
    let mut scans = Vec::new();
    for threads in ["1", "2", "16"] {
        let out = dir.join(threads);
        std::fs::create_dir_all(&out).unwrap();
        let printed = reconstruct(
            &out,
            &["--txt", "--no-dicom", "--dither", "--threads", threads],
        );
        assert!(
            printed.contains(&format!("| {threads} thread")),
            "{printed}"
        );
        scans.push(std::fs::read(out.join("weplator-2energies_t0.txt")).unwrap());
    }
    assert!(scans[0] == scans[1] && scans[0] == scans[2]);
}

#[test]
fn files_of_one_scan_can_be_merged_into_one_image() {
    // The same particles twice are the same image, when the smallest
    // number of particles asked of a cell is doubled with them.
    let dir = temp_dir("merge");
    reconstruct(&dir, &["--txt", "--no-dicom"]);
    std::fs::write(dir.join("twice.toml"), "[cuts]\nmin_events = 20\n").unwrap();
    let particles = particles();
    let settings = settings();
    let mut args: Vec<&OsStr> = vec![particles.as_os_str(), particles.as_os_str()];
    args.extend(settings.iter().map(|a| a.as_os_str()));
    for a in [
        "--merge",
        "both",
        "--txt",
        "--no-dicom",
        "-c",
        "twice.toml",
        "-o",
        ".",
    ] {
        args.push(OsStr::new(a));
    }
    let printed = run(&args, &dir);
    assert!(
        printed.contains("7200 particles read, 2982 used"),
        "{printed}"
    );
    assert!(printed.contains("and 1 more"), "{printed}");
    assert_same_image(
        &read_scan(&dir.join("both.txt")),
        &read_scan(&dir.join("weplator-2energies_t0.txt")),
        1e-6,
    );
}

#[test]
fn existing_output_is_kept_unless_forced() {
    let dir = temp_dir("force");
    reconstruct(&dir, &[]);
    let dcm = dir.join("weplator-2energies_t0.dcm");
    let first = std::fs::read(&dcm).unwrap();

    let printed = reconstruct(&dir, &[]);
    assert!(
        printed.contains("skipped") && printed.contains("--force"),
        "{printed}"
    );
    assert!(printed.contains("0 written, 0 failed"), "{printed}");
    assert_eq!(std::fs::read(&dcm).unwrap(), first);

    // Also when only one of the files asked for is there: nothing is
    // overwritten behind the user's back.
    let printed = reconstruct(&dir, &["--png"]);
    assert!(printed.contains("skipped"), "{printed}");
    assert!(!dir.join("weplator-2energies_t0.png").exists());

    let printed = reconstruct(&dir, &["--png", "--force"]);
    assert!(printed.contains("1 written"), "{printed}");
    assert!(dir.join("weplator-2energies_t0.png").exists());
    // A new object: new UIDs.
    assert_ne!(std::fs::read(&dcm).unwrap(), first);
}

#[test]
fn the_configuration_file_and_the_options_say_the_same() {
    // Everything `settings()` gives as options, as a configuration file.
    let dir = temp_dir("config");
    reconstruct(&dir, &["--txt", "--no-dicom"]);
    let by_options = std::fs::read(dir.join("weplator-2energies_t0.txt")).unwrap();

    let cfg_dir = temp_dir("config-file");
    let created = run(&[OsStr::new("--init-config")], &cfg_dir);
    assert!(created.contains("radiograph-mlp.toml"), "{created}");
    let template = std::fs::read_to_string(cfg_dir.join("radiograph-mlp.toml")).unwrap();
    assert!(template.contains("[tracker]") && template.contains("[cuts]"));
    // A second --init-config does not overwrite the file.
    let refused = run_fails(&[OsStr::new("--init-config")], &cfg_dir);
    assert!(refused.contains("already exists"), "{refused}");

    std::fs::write(
        cfg_dir.join("radiograph-mlp.toml"),
        "[tracker]\nupstream_z_cm = -20.2\ndownstream_z_cm = 21.7\n\
         upstream_offset_cm = [-0.3, 0.2]\ndownstream_offset_cm = [0.1, -0.15]\n\
         [reconstruction]\ncolumns = 24\nrows = 18\ntime = [0]\n\
         [cuts]\ncell_size_cm = 0.3\n",
    )
    .unwrap();
    let particles = particles();
    let printed = run(
        &[
            particles.as_os_str(),
            OsStr::new("--txt"),
            OsStr::new("--no-dicom"),
            OsStr::new("-o"),
            OsStr::new("."),
        ],
        &cfg_dir,
    );
    assert!(
        printed.contains("Config : radiograph-mlp.toml"),
        "{printed}"
    );
    assert_eq!(
        std::fs::read(cfg_dir.join("weplator-2energies_t0.txt")).unwrap(),
        by_options
    );
}

#[test]
fn a_run_that_leaves_no_particle_fails_instead_of_writing_an_empty_image() {
    let dir = temp_dir("empty");
    let particles = particles();
    let printed = run_fails(
        &[
            particles.as_os_str(),
            OsStr::new("--time"),
            OsStr::new("7"),
            OsStr::new("-o"),
            dir.as_os_str(),
        ],
        &dir,
    );
    assert!(
        printed.contains("FAILED") && printed.contains("no particle is left"),
        "{printed}"
    );
    assert!(printed.contains("of other projections"), "{printed}");
    assert!(!dir.join("weplator-2energies_t7.dcm").exists());
}

#[test]
fn a_file_that_is_not_a_list_of_particles_fails_by_name() {
    let dir = temp_dir("wrong");
    // A reconstructed volume: a ROOT ntuple, but with other columns.
    let volume =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../prad-rti-gen/tests/data/rsp-4x3x5.root");
    let printed = run_fails(
        &[volume.as_os_str(), OsStr::new("-o"), dir.as_os_str()],
        &dir,
    );
    assert!(
        printed.contains("FAILED") && printed.contains("no column 'E0'"),
        "{printed}"
    );

    std::fs::write(dir.join("text.root"), "not a ROOT file").unwrap();
    let printed = run_fails(&[OsStr::new("text.root")], &dir);
    assert!(printed.contains("not a ROOT file"), "{printed}");

    let printed = run_fails(&[OsStr::new("missing.root")], &dir);
    assert!(printed.contains("input not found"), "{printed}");
}

#[test]
fn options_that_cannot_work_are_refused_before_any_file_is_read() {
    let dir = temp_dir("options");
    let particles = particles();
    for (args, expected) in [
        (vec!["--pixel-size", "0"], "reconstruction.pixel_size_cm"),
        (vec!["--columns", "70000"], "reconstruction.columns"),
        (vec!["--sigma-cut", "nan"], "cuts.sigma"),
        (vec!["--chi2-max", "inf"], "cuts.chi2_max"),
        (vec!["--no-dicom"], "--no-dicom leaves nothing to write"),
        (vec!["--merge", "a/b"], "--merge"),
        (vec!["--geometry", "nowhere.txt"], "nowhere.txt"),
    ] {
        let mut all: Vec<&OsStr> = vec![particles.as_os_str(), OsStr::new("-o"), dir.as_os_str()];
        all.extend(args.iter().map(OsStr::new));
        let printed = run_fails(&all, &dir);
        assert!(printed.contains(expected), "{args:?}: {printed}");
    }
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
}
