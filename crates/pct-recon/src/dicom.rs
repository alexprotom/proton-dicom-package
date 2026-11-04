//! DICOM output: a CT series from the RSP volume (one image per y slice,
//! SOP class CT Image Storage) and RT Images of radiographs and projections
//! (RT Image Storage, as prad-rti-gen writes them).
//!
//! Axes: the reconstruction y axis (the rotation axis) becomes the patient
//! z axis, x stays x and the beam direction z at angle 0 becomes patient y,
//! so every CT image is an axial slice with columns along x and rows along
//! the beam direction. `[dicom] flip_*` mirror the data along each axis.

use crate::config::{Config, Rescale};
use crate::image::Map2;
use crate::rspmap::RspVolume;
use dicom_core::{DataElement, PrimitiveValue, Tag, VR};
use dicom_dictionary_std::{tags, uids};
use dicom_object::{FileMetaTableBuilder, InMemDicomObject};
use std::path::{Path, PathBuf};

/// Implementation Class UID of this program (fixed, 2.25 UUID-derived).
const IMPLEMENTATION_CLASS_UID: &str = "2.25.158690221372236838934716463270264459817";

/// UIDs and timestamps shared by everything written in one run.
pub struct SeriesContext {
    pub study_uid: String,
    pub frame_of_reference_uid: String,
    pub ct_series_uid: String,
    pub rt_series_uid: String,
    pub date: String,
    pub time: String,
}

impl SeriesContext {
    pub fn new(cfg: &Config) -> SeriesContext {
        let now = chrono::Local::now();
        let pick = |s: &str| {
            if s.is_empty() {
                new_uid()
            } else {
                s.to_string()
            }
        };
        SeriesContext {
            study_uid: pick(&cfg.study.study_instance_uid),
            frame_of_reference_uid: pick(&cfg.study.frame_of_reference_uid),
            ct_series_uid: new_uid(),
            rt_series_uid: new_uid(),
            date: now.format("%Y%m%d").to_string(),
            time: now.format("%H%M%S").to_string(),
        }
    }
}

/// New globally unique UID derived from a random UUID (PS3.5 B.2).
pub fn new_uid() -> String {
    format!("2.25.{}", uuid::Uuid::new_v4().as_u128())
}

/// Format a number as a DICOM Decimal String (max. 16 characters).
fn ds(v: f64) -> String {
    let s = format!("{v}");
    if s.len() <= 16 {
        return s;
    }
    for prec in (1..=14).rev() {
        let s = format!("{v:.prec$}");
        let s = s.trim_end_matches('0').trim_end_matches('.');
        if s.len() <= 16 && s.parse::<f64>().is_ok_and(|p| p != 0.0) {
            return s.to_string();
        }
    }
    for prec in (0..=9).rev() {
        let s = format!("{v:.prec$e}");
        if s.len() <= 16 {
            return s;
        }
    }
    format!("{v:e}")
}

fn ds_multi(v: &[f64]) -> String {
    v.iter().map(|x| ds(*x)).collect::<Vec<_>>().join("\\")
}

fn truncate(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

/// The modules shared by both image types.
fn common(
    o: &mut InMemDicomObject,
    cfg: &Config,
    ctx: &SeriesContext,
    sop_class: &str,
    sop_instance: &str,
) {
    let st = &cfg.study;
    let mut s = |tag: Tag, vr: VR, v: &str| o.put_str(tag, vr, v.to_string());
    s(
        tags::SPECIFIC_CHARACTER_SET,
        VR::CS,
        &st.specific_character_set,
    );
    s(tags::INSTANCE_CREATION_DATE, VR::DA, &ctx.date);
    s(tags::INSTANCE_CREATION_TIME, VR::TM, &ctx.time);
    s(tags::SOP_CLASS_UID, VR::UI, sop_class);
    s(tags::SOP_INSTANCE_UID, VR::UI, sop_instance);
    s(tags::PATIENT_NAME, VR::PN, &cfg.patient.name);
    s(tags::PATIENT_ID, VR::LO, &cfg.patient.id);
    s(tags::PATIENT_BIRTH_DATE, VR::DA, &cfg.patient.birth_date);
    s(tags::PATIENT_SEX, VR::CS, &cfg.patient.sex);
    s(tags::STUDY_INSTANCE_UID, VR::UI, &ctx.study_uid);
    s(tags::STUDY_DATE, VR::DA, &ctx.date);
    s(tags::STUDY_TIME, VR::TM, &ctx.time);
    s(
        tags::REFERRING_PHYSICIAN_NAME,
        VR::PN,
        &st.referring_physician,
    );
    s(tags::STUDY_ID, VR::SH, &st.study_id);
    s(tags::ACCESSION_NUMBER, VR::SH, &st.accession_number);
    s(tags::STUDY_DESCRIPTION, VR::LO, &st.study_description);
    s(tags::SERIES_DATE, VR::DA, &ctx.date);
    s(tags::SERIES_TIME, VR::TM, &ctx.time);
    s(tags::OPERATORS_NAME, VR::PN, &st.operator);
    s(
        tags::FRAME_OF_REFERENCE_UID,
        VR::UI,
        &ctx.frame_of_reference_uid,
    );
    s(tags::POSITION_REFERENCE_INDICATOR, VR::LO, "");
    s(tags::MANUFACTURER, VR::LO, &st.manufacturer);
    s(tags::INSTITUTION_NAME, VR::LO, &st.institution_name);
    s(tags::MANUFACTURER_MODEL_NAME, VR::LO, "pct-recon");
    s(tags::SOFTWARE_VERSIONS, VR::LO, env!("CARGO_PKG_VERSION"));
    s(tags::CONTENT_DATE, VR::DA, &ctx.date);
    s(tags::CONTENT_TIME, VR::TM, &ctx.time);
    s(tags::PATIENT_ORIENTATION, VR::CS, "");
    s(tags::PHOTOMETRIC_INTERPRETATION, VR::CS, "MONOCHROME2");
}

fn put_us(o: &mut InMemDicomObject, tag: Tag, v: u16) {
    o.put(DataElement::new(tag, VR::US, PrimitiveValue::from(v)));
}

fn write(o: InMemDicomObject, out: &Path) -> Result<(), String> {
    let file = o
        .with_meta(
            FileMetaTableBuilder::new()
                .transfer_syntax(uids::EXPLICIT_VR_LITTLE_ENDIAN)
                .implementation_class_uid(IMPLEMENTATION_CLASS_UID)
                .implementation_version_name(format!("PCTRECON_{}", env!("CARGO_PKG_VERSION"))),
        )
        .map_err(|e| format!("building file meta: {e}"))?;
    file.write_to_file(out)
        .map_err(|e| format!("writing {}: {e}", out.display()))
}

/// The CT series of one iteration: `ct_<slice>.dcm` per y slice in `dir`.
/// Returns the files written.
pub fn write_ct_series(
    vol: &RspVolume,
    it: usize,
    cfg: &Config,
    ctx: &SeriesContext,
    dir: &Path,
) -> Result<Vec<PathBuf>, String> {
    let g = &vol.grid;
    let d = &cfg.dicom;
    let st = &cfg.study;
    if g.bins_x > 65535 || g.bins_z > 65535 {
        return Err("the volume is too large for DICOM (max. 65535 pixels per axis)".into());
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let rsp = &vol.rsp[it];
    let sp_mm = 10.0 * g.pixel_size;
    let (rows, cols) = (g.bins_z, g.bins_x);
    let (intercept, slope, rescale_type) = match d.rescale {
        Rescale::Hu => (-1000.0, 1.0, "HU"),
        Rescale::Rsp => (0.0, 0.001, "RSP"),
    };
    let (lo, hi) = {
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        for &v in rsp {
            lo = lo.min(v as f64);
            hi = hi.max(v as f64);
        }
        (lo.min(0.0), hi.max(1.0))
    };
    let to_value = |r: f64| 1000.0 * r * slope + intercept;
    let (wc, ww) = (
        0.5 * (to_value(lo) + to_value(hi)),
        (to_value(hi) - to_value(lo)).max(1.0),
    );

    let mut files = Vec::with_capacity(g.bins_y);
    for j in 0..g.bins_y {
        let slice = if d.flip_z { g.bins_y - 1 - j } else { j };
        let mut bytes = Vec::with_capacity(rows * cols * 2);
        for r in 0..rows {
            let z = if d.flip_y { rows - 1 - r } else { r };
            for c in 0..cols {
                let x = if d.flip_x { cols - 1 - c } else { c };
                let v = (1000.0 * rsp[g.index(x, slice, z)] as f64).round();
                bytes.extend_from_slice(
                    &(v.clamp(i16::MIN as f64, i16::MAX as f64) as i16).to_le_bytes(),
                );
            }
        }
        let (x0, _, z0) = g.centre(0, 0, 0);
        let (_, y, _) = g.centre(0, j, 0);
        let position = [10.0 * x0, 10.0 * z0, 10.0 * y];

        let sop_instance = new_uid();
        let mut o = InMemDicomObject::new_empty();
        common(&mut o, cfg, ctx, uids::CT_IMAGE_STORAGE, &sop_instance);
        let mut s = |tag: Tag, vr: VR, v: &str| o.put_str(tag, vr, v.to_string());
        s(tags::MODALITY, VR::CS, "CT");
        s(tags::IMAGE_TYPE, VR::CS, "DERIVED\\SECONDARY\\AXIAL");
        s(tags::SERIES_INSTANCE_UID, VR::UI, &ctx.ct_series_uid);
        s(tags::SERIES_NUMBER, VR::IS, &st.series_number.to_string());
        s(tags::SERIES_DESCRIPTION, VR::LO, &st.series_description);
        s(tags::INSTANCE_NUMBER, VR::IS, &(j + 1).to_string());
        s(tags::ACQUISITION_NUMBER, VR::IS, &it.to_string());
        s(
            tags::DERIVATION_DESCRIPTION,
            VR::ST,
            &format!("Proton CT, relative stopping power, iteration {it} of pct-recon"),
        );
        s(tags::KVP, VR::DS, "");
        s(tags::SLICE_THICKNESS, VR::DS, &ds(sp_mm));
        s(tags::IMAGE_POSITION_PATIENT, VR::DS, &ds_multi(&position));
        s(tags::IMAGE_ORIENTATION_PATIENT, VR::DS, "1\\0\\0\\0\\1\\0");
        s(tags::SLICE_LOCATION, VR::DS, &ds(position[2]));
        s(tags::PIXEL_SPACING, VR::DS, &ds_multi(&[sp_mm, sp_mm]));
        s(tags::RESCALE_INTERCEPT, VR::DS, &ds(intercept));
        s(tags::RESCALE_SLOPE, VR::DS, &ds(slope));
        s(tags::RESCALE_TYPE, VR::LO, rescale_type);
        s(tags::WINDOW_CENTER, VR::DS, &ds(wc));
        s(tags::WINDOW_WIDTH, VR::DS, &ds(ww));
        put_us(&mut o, tags::SAMPLES_PER_PIXEL, 1);
        put_us(&mut o, tags::ROWS, rows as u16);
        put_us(&mut o, tags::COLUMNS, cols as u16);
        put_us(&mut o, tags::BITS_ALLOCATED, 16);
        put_us(&mut o, tags::BITS_STORED, 16);
        put_us(&mut o, tags::HIGH_BIT, 15);
        put_us(&mut o, tags::PIXEL_REPRESENTATION, 1);
        o.put(DataElement::new(
            tags::PIXEL_DATA,
            VR::OW,
            PrimitiveValue::from(bytes),
        ));

        let out = dir.join(format!("ct_{:04}.dcm", j + 1));
        write(o, &out)?;
        files.push(out);
    }
    Ok(files)
}

/// An RT Image of a map of WEPL (cm): unsigned 16-bit pixels of
/// `rt_image_rescale_slope_mm` each (raised to the next power of ten when
/// the maximum would not fit). The top row of the image is the highest y.
#[allow(clippy::too_many_arguments)]
pub fn write_rt_image(
    map: &Map2,
    pixel_size_cm: f64,
    cfg: &Config,
    ctx: &SeriesContext,
    instance: u32,
    label: &str,
    gantry_angle_deg: f64,
    out: &Path,
) -> Result<(), String> {
    let d = &cfg.dicom;
    let st = &cfg.study;
    if map.nx > 65535 || map.ny > 65535 {
        return Err("the map is too large for DICOM (max. 65535 pixels per axis)".into());
    }
    let (lo, hi) = map.min_max();
    let (lo_mm, hi_mm) = (10.0 * lo, 10.0 * hi);
    let mut slope = d.rt_image_rescale_slope_mm;
    if hi_mm / slope > 65535.0 {
        slope = 10f64.powf((hi_mm / 65535.0).log10().ceil());
    }
    let (rows, cols) = (map.ny, map.nx);
    let mut bytes = Vec::with_capacity(rows * cols * 2);
    for r in 0..rows {
        let iy = rows - 1 - r;
        for c in 0..cols {
            let v = map.get(c, iy);
            let p = if v.is_finite() {
                (10.0 * v / slope).round().clamp(0.0, 65535.0)
            } else {
                0.0
            };
            bytes.extend_from_slice(&(p as u16).to_le_bytes());
        }
    }
    let sp = 10.0 * pixel_size_cm;
    let position = [
        -((cols as f64 - 1.0) / 2.0) * sp,
        ((rows as f64 - 1.0) / 2.0) * sp,
    ];

    let sop_instance = new_uid();
    let mut o = InMemDicomObject::new_empty();
    common(&mut o, cfg, ctx, uids::RT_IMAGE_STORAGE, &sop_instance);
    let mut s = |tag: Tag, vr: VR, v: &str| o.put_str(tag, vr, v.to_string());
    s(tags::MODALITY, VR::CS, "RTIMAGE");
    s(tags::IMAGE_TYPE, VR::CS, "DERIVED\\SECONDARY\\RADIOGRAPH");
    s(tags::CONVERSION_TYPE, VR::CS, "WSD");
    s(tags::SERIES_INSTANCE_UID, VR::UI, &ctx.rt_series_uid);
    s(
        tags::SERIES_NUMBER,
        VR::IS,
        &(st.series_number + 1).to_string(),
    );
    s(
        tags::SERIES_DESCRIPTION,
        VR::LO,
        "Proton radiographs (WEPL)",
    );
    s(tags::INSTANCE_NUMBER, VR::IS, &instance.to_string());
    s(
        tags::DERIVATION_DESCRIPTION,
        VR::ST,
        &format!("WEPL map {label} ({cols} x {rows} pixels) from pct-recon"),
    );
    s(tags::RT_IMAGE_LABEL, VR::SH, &truncate(label, 16));
    s(tags::RT_IMAGE_NAME, VR::LO, "Proton radiograph");
    s(
        tags::RT_IMAGE_DESCRIPTION,
        VR::ST,
        "Water-equivalent path length (WEPL) map",
    );
    s(tags::RT_IMAGE_PLANE, VR::CS, "NORMAL");
    s(tags::X_RAY_IMAGE_RECEPTOR_ANGLE, VR::DS, "0");
    s(
        tags::IMAGE_PLANE_PIXEL_SPACING,
        VR::DS,
        &ds_multi(&[sp, sp]),
    );
    s(tags::RT_IMAGE_POSITION, VR::DS, &ds_multi(&position));
    s(tags::RADIATION_MACHINE_NAME, VR::SH, "");
    s(tags::PRIMARY_DOSIMETER_UNIT, VR::CS, "");
    s(tags::RADIATION_MACHINE_SAD, VR::DS, &ds(d.sad_mm));
    s(tags::RT_IMAGE_SID, VR::DS, &ds(d.sid_mm));
    s(tags::GANTRY_ANGLE, VR::DS, &ds(gantry_angle_deg));
    s(tags::BEAM_LIMITING_DEVICE_ANGLE, VR::DS, "0");
    s(tags::PATIENT_SUPPORT_ANGLE, VR::DS, "0");
    s(tags::RESCALE_INTERCEPT, VR::DS, "0");
    s(tags::RESCALE_SLOPE, VR::DS, &ds(slope));
    s(tags::RESCALE_TYPE, VR::LO, "WEPL_MM");
    s(
        tags::WINDOW_CENTER,
        VR::DS,
        &ds(0.5 * (lo_mm.max(0.0) + hi_mm)),
    );
    s(
        tags::WINDOW_WIDTH,
        VR::DS,
        &ds((hi_mm - lo_mm.max(0.0)).max(slope)),
    );
    put_us(&mut o, tags::SAMPLES_PER_PIXEL, 1);
    put_us(&mut o, tags::ROWS, rows as u16);
    put_us(&mut o, tags::COLUMNS, cols as u16);
    put_us(&mut o, tags::BITS_ALLOCATED, 16);
    put_us(&mut o, tags::BITS_STORED, 16);
    put_us(&mut o, tags::HIGH_BIT, 15);
    put_us(&mut o, tags::PIXEL_REPRESENTATION, 0);
    o.put(DataElement::new(
        tags::PIXEL_DATA,
        VR::OW,
        PrimitiveValue::from(bytes),
    ));
    write(o, out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voxel::Grid;
    use dicom_object::open_file;

    fn str_of(obj: &dicom_object::DefaultDicomObject, tag: Tag) -> String {
        obj.element(tag)
            .unwrap()
            .to_str()
            .unwrap()
            .trim()
            .to_string()
    }

    #[test]
    fn decimal_strings_fit() {
        assert_eq!(ds(103.92799999999998), "103.928");
        assert!(ds(1e-12).len() <= 16);
        assert!(crate::config::is_valid_uid(&new_uid()));
        assert!(crate::config::is_valid_uid(IMPLEMENTATION_CLASS_UID));
    }

    #[test]
    fn ct_series_geometry_and_values() {
        let grid = Grid {
            bins_x: 4,
            bins_y: 2,
            bins_z: 3,
            pixel_size: 0.5,
            ylow: -0.5,
        };
        let n = grid.n_voxels();
        let mut rsp = vec![0.0f32; n];
        rsp[grid.index(1, 0, 2)] = 1.25; // x = 1, z = 2 of slice 0
        rsp[grid.index(3, 1, 0)] = -0.5;
        let vol = RspVolume {
            grid,
            rsp: vec![rsp],
            dev: vec![vec![0.0; n]],
        };
        let cfg = Config::default_config();
        let ctx = SeriesContext::new(&cfg);
        let dir = std::env::temp_dir().join(format!("pct-recon-dicom-{}", std::process::id()));
        let files = write_ct_series(&vol, 0, &cfg, &ctx, &dir).unwrap();
        assert_eq!(files.len(), 2);
        let obj = open_file(&files[0]).unwrap();
        assert_eq!(
            obj.meta().media_storage_sop_class_uid(),
            uids::CT_IMAGE_STORAGE
        );
        assert_eq!(str_of(&obj, tags::MODALITY), "CT");
        assert_eq!(str_of(&obj, tags::RESCALE_INTERCEPT), "-1000");
        assert_eq!(str_of(&obj, tags::PIXEL_SPACING), "5\\5");
        assert_eq!(str_of(&obj, tags::SLICE_THICKNESS), "5");
        let pos = obj
            .element(tags::IMAGE_POSITION_PATIENT)
            .unwrap()
            .to_multi_float64()
            .unwrap();
        // centre of the first voxel: x = -7.5 mm, z = -5 mm (beam axis), y slice 0 = -2.5 mm
        assert_eq!(pos, vec![-7.5, -5.0, -2.5]);
        let rows = obj.element(tags::ROWS).unwrap().to_int::<u16>().unwrap();
        let cols = obj.element(tags::COLUMNS).unwrap().to_int::<u16>().unwrap();
        assert_eq!((rows, cols), (3, 4));
        let bytes = obj.element(tags::PIXEL_DATA).unwrap().to_bytes().unwrap();
        let px: Vec<i16> = bytes
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect();
        assert_eq!(px[2 * 4 + 1], 1250); // row = z = 2, column = x = 1
        assert_eq!(px[0], 0);
        let obj1 = open_file(&files[1]).unwrap();
        let bytes = obj1.element(tags::PIXEL_DATA).unwrap().to_bytes().unwrap();
        let px: Vec<i16> = bytes
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect();
        assert_eq!(px[3], -500);
        assert_eq!(
            str_of(&obj1, tags::SERIES_INSTANCE_UID),
            str_of(&obj, tags::SERIES_INSTANCE_UID)
        );
        assert_eq!(str_of(&obj1, tags::SLICE_LOCATION), "2.5");
    }

    #[test]
    fn rt_image_of_a_map() {
        let mut m = Map2::zeros(3, 2);
        m.set(0, 1, 12.0); // top-left: 12 cm = 120 mm
        m.set(2, 0, -1.0); // negative values clip to 0
        let cfg = Config::default_config();
        let ctx = SeriesContext::new(&cfg);
        let dir = std::env::temp_dir().join(format!("pct-recon-dicom-rt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("rg.dcm");
        write_rt_image(&m, 0.1, &cfg, &ctx, 3, "A030", 30.0, &out).unwrap();
        let obj = open_file(&out).unwrap();
        assert_eq!(
            obj.meta().media_storage_sop_class_uid(),
            uids::RT_IMAGE_STORAGE
        );
        assert_eq!(str_of(&obj, tags::GANTRY_ANGLE), "30");
        assert_eq!(str_of(&obj, tags::RT_IMAGE_LABEL), "A030");
        assert_eq!(str_of(&obj, tags::IMAGE_PLANE_PIXEL_SPACING), "1\\1");
        let bytes = obj.element(tags::PIXEL_DATA).unwrap().to_bytes().unwrap();
        let px: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .collect();
        assert_eq!(px[0], 12000);
        assert_eq!(px[5], 0);
    }
}
