//! End-to-end: run the executable on synthetic ROOT scans and read the DICOM back.

use dicom_dictionary_std::{tags, uids};
use dicom_object::{OpenFileOptions, open_file};
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("prad-rti-gen-it-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A 4 x 3 ROOT TTree::Scan with WEPL = 0.1 * (x + 10 y) cm.
fn write_scan(path: &Path) {
    let mut s = String::from(
        "************************************************\n\
         *    Row   *       x.x *       y.y * WEPL.WEPL *\n\
         ************************************************\n",
    );
    let mut row = 0;
    for x in 0..4 {
        for y in 0..3 {
            let w = 0.1 * (x + 10 * y) as f64;
            s.push_str(&format!("* {row:>8} * {x:>9} * {y:>9} * {w:>9.7} *\n"));
            row += 1;
        }
    }
    s.push_str("************************************************\n");
    std::fs::write(path, s).unwrap();
}

fn run(args: &[&std::ffi::OsStr], cwd: &Path) -> std::process::Output {
    let out = Command::new(env!("CARGO_BIN_EXE_prad-rti-gen"))
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    out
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
fn converts_a_scan_to_an_rt_image() {
    let dir = temp_dir("single");
    write_scan(&dir.join("RG_Output_0.txt"));
    std::fs::write(
        dir.join("prad-rti-gen.toml"),
        "[image]\npixel_spacing_mm = [0.5, 0.25]\n[geometry]\ngantry_angle_deg = 90.0\n",
    )
    .unwrap();

    run(&["RG_Output_0.txt".as_ref()], &dir);

    let obj = open_file(dir.join("RG_Output_0.dcm")).unwrap();
    assert_eq!(
        obj.meta().media_storage_sop_class_uid(),
        uids::RT_IMAGE_STORAGE
    );
    assert_eq!(str_of(&obj, tags::MODALITY), "RTIMAGE");
    assert_eq!(str_of(&obj, tags::RT_IMAGE_LABEL), "RG_Output_0");
    assert_eq!(str_of(&obj, tags::IMAGE_PLANE_PIXEL_SPACING), "0.5\\0.25");
    assert_eq!(str_of(&obj, tags::GANTRY_ANGLE), "90");
    assert_eq!(str_of(&obj, tags::RESCALE_TYPE), "WEPL_MM");

    let rows = obj.element(tags::ROWS).unwrap().to_int::<u16>().unwrap();
    let cols = obj.element(tags::COLUMNS).unwrap().to_int::<u16>().unwrap();
    assert_eq!((rows, cols), (3, 4));

    // centre of the top-left pixel, image centred on the beam axis
    let pos = obj
        .element(tags::RT_IMAGE_POSITION)
        .unwrap()
        .to_multi_float64()
        .unwrap();
    assert_eq!(pos, vec![-0.375, 0.5]);

    let slope = obj
        .element(tags::RESCALE_SLOPE)
        .unwrap()
        .to_float64()
        .unwrap();
    let bytes = obj.element(tags::PIXEL_DATA).unwrap().to_bytes().unwrap();
    let px: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .collect();
    for r in 0..3usize {
        for c in 0..4usize {
            let y = 2 - r; // y up: the top row is the highest y
            let expected_mm = 10.0 * 0.1 * (c + 10 * y) as f64;
            let got = px[r * 4 + c] as f64 * slope;
            assert!(
                (got - expected_mm).abs() < 1e-9,
                "row {r} col {c}: {got} != {expected_mm}"
            );
        }
    }
}

#[test]
fn a_wildcard_run_is_one_series_in_numeric_order() {
    let dir = temp_dir("series");
    for i in [0, 1, 2, 10] {
        write_scan(&dir.join(format!("RG_Output_{i}.txt")));
    }
    let out_dir = dir.join("dicom");
    run(
        &[
            "RG_Output_*.txt".as_ref(),
            "-o".as_ref(),
            out_dir.as_os_str(),
        ],
        &dir,
    );

    let mut series = Vec::new();
    for (expected_instance, i) in [0, 1, 2, 10].iter().enumerate() {
        let obj = OpenFileOptions::new()
            .open_file(out_dir.join(format!("RG_Output_{i}.dcm")))
            .unwrap();
        let instance = obj
            .element(tags::INSTANCE_NUMBER)
            .unwrap()
            .to_int::<u32>()
            .unwrap();
        assert_eq!(instance as usize, expected_instance + 1, "RG_Output_{i}");
        series.push(str_of(&obj, tags::SERIES_INSTANCE_UID));
    }
    assert!(series.windows(2).all(|w| w[0] == w[1]));
}

#[test]
fn init_config_writes_the_template() {
    let dir = temp_dir("init");
    run(&["--init-config".as_ref()], &dir);
    let text = std::fs::read_to_string(dir.join("prad-rti-gen.toml")).unwrap();
    assert!(text.contains("wepl_unit = \"cm\""));
    assert!(text.contains("slice_thickness_mm = 0.0"));
}

// ---- volumes ----------------------------------------------------------------
//
// tests/data/rsp-4x3x5.root was written by ROOT (make-fixtures.C next to it):
// a 4 x 3 x 5 grid of 2 mm voxels from -4 mm, iterations 0 to 2, with
//   iteration 1: RSP = 2 + (100 x + 10 y + z) / 1000
//   iteration 2: RSP = (100 x + 10 y + z) / 1000 - 0.2
// so that a pixel value names its voxel. With the default configuration the
// columns of an image are x, its rows z, and the slices follow y.

/// Copy a fixture into `dir` under the name `volume.root`.
fn copy_fixture(name: &str, dir: &Path) {
    let from = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name);
    std::fs::copy(from, dir.join("volume.root")).unwrap();
}

fn stdout_of(out: &std::process::Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The slice files in `dir`, in order.
fn slice_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    files.sort();
    files
}

fn floats_of(obj: &dicom_object::DefaultDicomObject, tag: dicom_core::Tag) -> Vec<f64> {
    obj.element(tag).unwrap().to_multi_float64().unwrap()
}

/// The stored pixel values, signed.
fn pixels_of(obj: &dicom_object::DefaultDicomObject) -> Vec<i16> {
    let bytes = obj.element(tags::PIXEL_DATA).unwrap().to_bytes().unwrap();
    bytes
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect()
}

#[test]
fn converts_a_volume_to_a_ct_series() {
    let dir = temp_dir("volume");
    copy_fixture("rsp-4x3x5.root", &dir);
    // A curve of one straight line: HU = 1000 x RSP - 1000.
    std::fs::write(
        dir.join("prad-rti-gen.toml"),
        "[volume]\nhu_to_rsp = [[-1000.0, 0.0], [1000.0, 2.0]]\n",
    )
    .unwrap();

    let out = run(&["volume.root".as_ref()], &dir);
    let text = stdout_of(&out);
    assert!(text.contains("iteration 2 of 0..2"), "{text}");
    assert!(text.contains("4 x 3 x 5 voxels of 2 mm"), "{text}");

    let files = slice_files(&dir.join("volume"));
    let names: Vec<_> = files
        .iter()
        .map(|f| f.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        names,
        ["volume_0001.dcm", "volume_0002.dcm", "volume_0003.dcm"]
    );

    let mut series = Vec::new();
    let mut instances = Vec::new();
    for (k, file) in files.iter().enumerate() {
        let obj = open_file(file).unwrap();
        assert_eq!(
            obj.meta().media_storage_sop_class_uid(),
            uids::CT_IMAGE_STORAGE
        );
        assert_eq!(str_of(&obj, tags::SOP_CLASS_UID), uids::CT_IMAGE_STORAGE);
        assert_eq!(str_of(&obj, tags::MODALITY), "CT");
        assert_eq!(str_of(&obj, tags::IMAGE_TYPE), "DERIVED\\SECONDARY\\AXIAL");
        assert_eq!(str_of(&obj, tags::PATIENT_POSITION), "HFS");
        assert_eq!(str_of(&obj, tags::SERIES_NUMBER), "2");
        assert_eq!(str_of(&obj, tags::INSTANCE_NUMBER), (k + 1).to_string());
        assert!(str_of(&obj, tags::DERIVATION_DESCRIPTION).contains("iteration 2"));

        let int = |tag| obj.element(tag).unwrap().to_int::<u16>().unwrap();
        assert_eq!((int(tags::ROWS), int(tags::COLUMNS)), (5, 4));
        assert_eq!(
            (int(tags::BITS_ALLOCATED), int(tags::BITS_STORED)),
            (16, 16)
        );
        assert_eq!(int(tags::PIXEL_REPRESENTATION), 1, "signed pixels");

        // 2 mm voxels; left to right and front to back; the first pixel is
        // x = 0, z = 0, and the slices go up from y = -3 mm.
        assert_eq!(floats_of(&obj, tags::PIXEL_SPACING), [2.0, 2.0]);
        assert_eq!(floats_of(&obj, tags::SLICE_THICKNESS), [2.0]);
        assert_eq!(
            floats_of(&obj, tags::IMAGE_ORIENTATION_PATIENT),
            [1.0, 0.0, 0.0, 0.0, 1.0, 0.0]
        );
        let y_mm = -3.0 + 2.0 * k as f64;
        assert_eq!(
            floats_of(&obj, tags::IMAGE_POSITION_PATIENT),
            [-3.0, -3.0, y_mm]
        );
        assert_eq!(floats_of(&obj, tags::SLICE_LOCATION), [y_mm]);

        // The default output: HU = pixel x 1, the RSP read backwards
        // through the curve.
        assert_eq!(floats_of(&obj, tags::RESCALE_SLOPE), [1.0]);
        assert_eq!(floats_of(&obj, tags::RESCALE_INTERCEPT), [0.0]);
        assert_eq!(str_of(&obj, tags::RESCALE_TYPE), "HU");
        assert_eq!(floats_of(&obj, tags::WINDOW_CENTER), [0.0]);
        assert_eq!(floats_of(&obj, tags::WINDOW_WIDTH), [2000.0]);
        let px = pixels_of(&obj);
        assert_eq!(px.len(), 20);
        for r in 0..5 {
            for c in 0..4 {
                let expected = (100 * c + 10 * k + r) as i16 - 200 - 1000;
                assert_eq!(px[r * 4 + c], expected, "slice {k} row {r} column {c}");
            }
        }
        series.push(str_of(&obj, tags::SERIES_INSTANCE_UID));
        instances.push(str_of(&obj, tags::SOP_INSTANCE_UID));
    }
    assert!(series.windows(2).all(|w| w[0] == w[1]), "one series");
    instances.dedup();
    assert_eq!(instances.len(), 3, "every slice is an instance of its own");
}

#[test]
fn the_slice_thickness_is_chosen_on_the_command_line() {
    let dir = temp_dir("thickness");
    copy_fixture("rsp-4x3x5.root", &dir);
    // The RSP itself: the pixels are the averages of the voxels.
    std::fs::write(
        dir.join("prad-rti-gen.toml"),
        "[volume]\noutput = \"rsp\"\n",
    )
    .unwrap();

    // 6 mm of volume in 3 mm slices: 2/3 of y = 0 with 1/3 of y = 1, then
    // 1/3 of y = 1 with 2/3 of y = 2.
    let out = run(
        &[
            "volume.root".as_ref(),
            "--slice-thickness".as_ref(),
            "3".as_ref(),
        ],
        &dir,
    );
    assert!(stdout_of(&out).contains("2 slices of 3 mm along Y"));
    let files = slice_files(&dir.join("volume"));
    assert_eq!(files.len(), 2);
    for (k, (file, y_part)) in files.iter().zip([10.0 / 3.0, 50.0 / 3.0]).enumerate() {
        let obj = open_file(file).unwrap();
        assert_eq!(floats_of(&obj, tags::SLICE_THICKNESS), [3.0]);
        assert_eq!(floats_of(&obj, tags::PIXEL_SPACING), [2.0, 2.0]);
        assert_eq!(
            floats_of(&obj, tags::IMAGE_POSITION_PATIENT),
            [-3.0, -3.0, -2.5 + 3.0 * k as f64]
        );
        let px = pixels_of(&obj);
        for r in 0..5 {
            for c in 0..4 {
                let expected = ((100 * c + r) as f64 + y_part - 200.0).round() as i16;
                assert_eq!(px[r * 4 + c], expected, "slice {k} row {r} column {c}");
            }
        }
    }
}

#[test]
fn a_thickness_that_does_not_divide_the_volume_leaves_the_rest_out() {
    let dir = temp_dir("leftover");
    copy_fixture("rsp-4x3x5.root", &dir);
    std::fs::write(
        dir.join("prad-rti-gen.toml"),
        "[volume]\nslice_thickness_mm = 4.0\noutput = \"rsp\"\n",
    )
    .unwrap();

    let out = run(&["volume.root".as_ref()], &dir);
    let text = stdout_of(&out);
    assert!(text.contains("the last 2 mm along Y do not fill a slice"));
    let files = slice_files(&dir.join("volume"));
    assert_eq!(files.len(), 1);
    let obj = open_file(&files[0]).unwrap();
    assert_eq!(floats_of(&obj, tags::SLICE_THICKNESS), [4.0]);
    assert_eq!(
        floats_of(&obj, tags::IMAGE_POSITION_PATIENT),
        [-3.0, -3.0, -2.0]
    );
    // The mean of y = 0 and y = 1.
    assert_eq!(pixels_of(&obj)[..4], [-195, -95, 5, 105]);
}

#[test]
fn another_iteration_and_the_rsp_scale_can_be_chosen() {
    let dir = temp_dir("rsp");
    copy_fixture("rsp-4x3x5.root", &dir);
    std::fs::write(
        dir.join("prad-rti-gen.toml"),
        "[volume]\noutput = \"rsp\"\n",
    )
    .unwrap();

    run(
        &["volume.root".as_ref(), "--iteration".as_ref(), "1".as_ref()],
        &dir,
    );
    let obj = open_file(dir.join("volume").join("volume_0002.dcm")).unwrap();
    // RSP = pixel x 0.001, water 1.
    assert_eq!(floats_of(&obj, tags::RESCALE_SLOPE), [0.001]);
    assert_eq!(floats_of(&obj, tags::RESCALE_INTERCEPT), [0.0]);
    assert_eq!(str_of(&obj, tags::RESCALE_TYPE), "RSP");
    assert_eq!(floats_of(&obj, tags::WINDOW_CENTER), [1.0]);
    assert_eq!(floats_of(&obj, tags::WINDOW_WIDTH), [2.0]);
    // Iteration 1, y = 1: RSP = 2.010 + 0.1 x + 0.001 z.
    let px = pixels_of(&obj);
    assert_eq!(px[..4], [2010, 2110, 2210, 2310]);
    assert_eq!(px[4 * 4 + 3], 2314);
}

#[test]
fn baskets_embedded_in_the_tree_give_the_same_series() {
    let dir = temp_dir("embedded");
    let mut pixels = Vec::new();
    for fixture in ["rsp-4x3x5.root", "rsp-4x3x5-embedded.root"] {
        copy_fixture(fixture, &dir);
        run(&["volume.root".as_ref(), "--force".as_ref()], &dir);
        let files = slice_files(&dir.join("volume"));
        assert_eq!(files.len(), 3);
        pixels.push(
            files
                .iter()
                .map(|f| pixels_of(&open_file(f).unwrap()))
                .collect::<Vec<_>>(),
        );
    }
    assert_eq!(pixels[0], pixels[1]);
}

#[test]
fn an_existing_series_is_kept_unless_forced_and_then_replaced_as_a_whole() {
    let dir = temp_dir("force");
    copy_fixture("rsp-4x3x5.root", &dir);
    let out_dir = dir.join("dicom");
    let args = |extra: &[&'static str]| {
        let mut a: Vec<std::ffi::OsString> = vec!["volume.root".into(), "-o".into()];
        a.push(out_dir.clone().into());
        a.extend(extra.iter().map(Into::into));
        a
    };
    let run_with = |extra: &[&'static str]| {
        let a = args(extra);
        let refs: Vec<&std::ffi::OsStr> = a.iter().map(|s| s.as_os_str()).collect();
        run(&refs, &dir)
    };

    run_with(&[]);
    let series_dir = out_dir.join("volume");
    let first = slice_files(&series_dir);
    assert_eq!(first.len(), 3);
    let uid = |f: &Path| str_of(&open_file(f).unwrap(), tags::SERIES_INSTANCE_UID);
    let first_uid = uid(&first[0]);

    // Again, thicker, without --force: nothing is touched.
    let out = run_with(&["-t", "4"]);
    assert!(stdout_of(&out).contains("skipped"));
    assert_eq!(slice_files(&series_dir).len(), 3);
    assert_eq!(uid(&first[0]), first_uid);

    // With --force the one new slice replaces all three: no slice of the
    // old series is left to be taken for a part of the new one. A file
    // that is not a slice of this volume stays.
    std::fs::write(series_dir.join("notes.txt"), "mine").unwrap();
    let out = run_with(&["-t", "4", "--force"]);
    assert!(stdout_of(&out).contains("3 slices of an earlier run replaced"));
    let names: Vec<_> = slice_files(&series_dir)
        .iter()
        .map(|f| f.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["notes.txt", "volume_0001.dcm"]);
    assert_ne!(uid(&series_dir.join("volume_0001.dcm")), first_uid);
}

#[test]
fn a_volume_that_cannot_be_read_fails_and_writes_nothing() {
    let dir = temp_dir("bad-volume");
    // Half a ROOT file, and a text file with the wrong extension.
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/rsp-4x3x5.root");
    let bytes = std::fs::read(fixture).unwrap();
    std::fs::write(dir.join("half.root"), &bytes[..bytes.len() / 2]).unwrap();
    std::fs::write(dir.join("text.root"), "not a ROOT file").unwrap();
    copy_fixture("rsp-4x3x5.root", &dir);

    let out = Command::new(env!("CARGO_BIN_EXE_prad-rti-gen"))
        .args(["half.root", "text.root", "volume.root", "--iteration", "9"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(!out.status.success());
    let text = stdout_of(&out);
    assert!(text.contains("the file is incomplete"), "{text}");
    assert!(text.contains("not a ROOT file"), "{text}");
    assert!(text.contains("there is no iteration 9"), "{text}");
    assert!(text.contains("0 written, 3 failed"), "{text}");
    for name in ["half", "text", "volume"] {
        assert!(!dir.join(name).exists(), "{name}");
    }
}

#[test]
fn radiographs_and_volumes_of_one_run_share_the_study() {
    let dir = temp_dir("mixed");
    write_scan(&dir.join("RG_Output_0.txt"));
    write_scan(&dir.join("RG_Output_1.txt"));
    copy_fixture("rsp-4x3x5.root", &dir);
    let out_dir = dir.join("dicom");

    // The folder itself: every *.txt and *.root in it.
    run(&[".".as_ref(), "-o".as_ref(), out_dir.as_os_str()], &dir);

    let rt0 = open_file(out_dir.join("RG_Output_0.dcm")).unwrap();
    let rt1 = open_file(out_dir.join("RG_Output_1.dcm")).unwrap();
    let ct = open_file(out_dir.join("volume").join("volume_0001.dcm")).unwrap();
    assert_eq!(str_of(&rt0, tags::MODALITY), "RTIMAGE");
    assert_eq!(str_of(&ct, tags::MODALITY), "CT");
    // The radiographs count among themselves, whatever else is converted.
    assert_eq!(str_of(&rt0, tags::INSTANCE_NUMBER), "1");
    assert_eq!(str_of(&rt1, tags::INSTANCE_NUMBER), "2");
    let study = |o| str_of(o, tags::STUDY_INSTANCE_UID);
    assert_eq!(study(&rt0), study(&ct));
    let series = |o| str_of(o, tags::SERIES_INSTANCE_UID);
    assert_eq!(series(&rt0), series(&rt1));
    assert_ne!(series(&rt0), series(&ct));
}
