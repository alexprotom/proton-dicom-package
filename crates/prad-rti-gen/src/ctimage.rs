//! Writes a volume as a series of DICOM CT Images (SOP class
//! 1.2.840.10008.5.1.4.1.1.2), one file per slice.
//!
//! The relative stopping power is stored as signed 16-bit pixels,
//! `pixel = RSP / rescale_slope`, the same pixels for both output scales:
//!
//! * `rsp`: `RSP = pixel * RescaleSlope` (intercept 0);
//! * `hu`: `1000 * (RSP - 1) = pixel * (1000 * rescale_slope) - 1000`.
//!
//! Signed, because a reconstruction has negative values (noise around
//! zero, artefacts) and clipping them would change the image.

use crate::PRODUCT;
use crate::config::{Config, Scale};
use crate::volume::{Slices, Volume};
use dicom_core::{DataElement, PrimitiveValue, Tag, VR};
use dicom_dictionary_std::{tags, uids};
use dicom_object::InMemDicomObject;
use pdp_core::dicom::{
    Identity, SeriesContext, ds, ds_multi, new_uid, put_common, put_us, write_file,
};
use std::path::{Path, PathBuf};

/// What was written, for the console report.
pub struct Summary {
    pub files: usize,
    /// Smallest and largest RSP in the slices.
    pub min: f64,
    pub max: f64,
    /// RSP per pixel value that was used.
    pub slope: f64,
    pub slope_increased: bool,
}

/// Name of the file of slice `number` (from 1).
pub fn slice_file_name(stem: &str, number: usize) -> String {
    format!("{stem}_{number:04}.dcm")
}

/// Whether `name` is a slice file of `stem`, as [`slice_file_name`] makes them.
pub fn is_slice_file(stem: &str, name: &str) -> bool {
    name.strip_prefix(stem)
        .and_then(|rest| rest.strip_prefix('_'))
        .and_then(|rest| rest.strip_suffix(".dcm"))
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

/// The slice files of `stem` that are already in `dir`.
pub fn existing_slices(dir: &Path, stem: &str) -> Result<Vec<PathBuf>, String> {
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    Ok(std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.is_file()
                && p.file_name()
                    .is_some_and(|n| is_slice_file(stem, &n.to_string_lossy()))
        })
        .collect())
}

/// RSP per pixel value: the configured one, or - when the volume does not
/// fit into 16 signed bits with it - the next power of ten that does.
fn fit_slope(configured: f64, min: f64, max: f64) -> (f64, bool) {
    let fits = |slope: f64| {
        (max / slope).round() <= f64::from(i16::MAX) && (min / slope).round() >= f64::from(i16::MIN)
    };
    if fits(configured) {
        return (configured, false);
    }
    // Powers of ten are parsed, not computed: 10^-2 has to be the 0.01 that
    // is written to the file, not a neighbour of it.
    let power = |exp: i32| format!("1e{exp}").parse::<f64>().expect("a power of ten");
    let largest = max.abs().max(min.abs());
    let mut exp = (largest / f64::from(i16::MAX)).log10().ceil() as i32;
    let mut slope = power(exp);
    while !fits(slope) {
        exp += 1;
        slope = power(exp);
    }
    (slope, true)
}

#[allow(clippy::too_many_arguments)]
pub fn write_ct_series(
    slices: &Slices,
    vol: &Volume,
    cfg: &Config,
    ctx: &SeriesContext,
    series_number: i32,
    source: &Path,
    dir: &Path,
    stem: &str,
) -> Result<Summary, String> {
    let vc = &cfg.volume;
    let st = &cfg.study;

    // ---- pixel scale, the same for every slice ------------------------------
    // A 16-bit pixel has no NaN and no infinity. The reader refuses them;
    // this is the last place to notice if something slipped by.
    if let Some(bad) = slices.data.iter().find(|v| !v.is_finite()) {
        return Err(format!(
            "an RSP value is not a finite number ({bad}) and cannot be stored as a pixel"
        ));
    }
    let min = f64::from(slices.data.iter().copied().fold(f32::INFINITY, f32::min));
    let max = f64::from(
        slices
            .data
            .iter()
            .copied()
            .fold(f32::NEG_INFINITY, f32::max),
    );
    let (slope, slope_increased) = fit_slope(vc.rescale_slope, min, max);

    let (rescale_slope, rescale_intercept, default_type, default_window) = match vc.output {
        Scale::Rsp => (slope, 0.0, "RSP", [1.0, 2.0]),
        Scale::Hu => (slope * 1000.0, -1000.0, "HU", [0.0, 2000.0]),
    };
    let rescale_type = if vc.rescale_type.is_empty() {
        default_type
    } else {
        &vc.rescale_type
    };
    let window = if vc.window.len() == 2 {
        [vc.window[0], vc.window[1]]
    } else {
        default_window
    };

    let series_uid = new_uid();
    let who = Identity {
        patient: &cfg.patient,
        study: &cfg.study,
        product: PRODUCT,
    };
    let source_name = source
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default();
    let derivation = format!(
        "RSP of iteration {} from ROOT ntuple '{}' in '{}' ({} x {} x {} voxels of {} mm); \
         slices of {} mm along {}, averaged over the slice thickness",
        vol.iteration,
        vc.ntuple,
        source_name,
        vol.dims[0],
        vol.dims[1],
        vol.dims[2],
        ds(vol.voxel_mm),
        ds(slices.thickness_mm),
        vc.slice_axis.name(),
    );
    // Direction in which the slices follow each other: across x down.
    let o = &slices.orientation;
    let normal = [
        o[1] * o[5] - o[2] * o[4],
        o[2] * o[3] - o[0] * o[5],
        o[0] * o[4] - o[1] * o[3],
    ];

    let per_slice = slices.rows * slices.cols;
    for k in 0..slices.count {
        let position = slices.positions[k];
        let location: f64 = (0..3).map(|i| position[i] * normal[i]).sum();
        let mut bytes = Vec::with_capacity(per_slice * 2);
        for v in &slices.data[k * per_slice..(k + 1) * per_slice] {
            // `fit_slope` made sure of the range; the conversion saturates
            // rather than wraps should that ever not hold.
            let p = (f64::from(*v) / slope).round() as i16;
            bytes.extend_from_slice(&p.to_le_bytes());
        }

        let mut o = InMemDicomObject::new_empty();
        put_common(&mut o, &who, ctx, uids::CT_IMAGE_STORAGE, &new_uid());
        let mut s = |tag: Tag, vr: VR, v: &str| {
            o.put_str(tag, vr, v.to_string());
        };

        // General Series
        s(tags::MODALITY, VR::CS, "CT");
        s(tags::SERIES_INSTANCE_UID, VR::UI, &series_uid);
        s(tags::SERIES_NUMBER, VR::IS, &series_number.to_string());
        s(tags::SERIES_DATE, VR::DA, &ctx.date);
        s(tags::SERIES_TIME, VR::TM, &ctx.time);
        s(tags::SERIES_DESCRIPTION, VR::LO, &vc.series_description);
        s(tags::OPERATORS_NAME, VR::PN, &st.operator);
        s(tags::PATIENT_POSITION, VR::CS, &vc.patient_position);

        // General Image
        s(tags::INSTANCE_NUMBER, VR::IS, &(k + 1).to_string());
        s(tags::CONTENT_DATE, VR::DA, &ctx.date);
        s(tags::CONTENT_TIME, VR::TM, &ctx.time);
        s(tags::DERIVATION_DESCRIPTION, VR::ST, &derivation);

        // Image Plane
        s(
            tags::PIXEL_SPACING,
            VR::DS,
            &ds_multi(&[slices.pixel_mm, slices.pixel_mm]),
        );
        s(
            tags::IMAGE_ORIENTATION_PATIENT,
            VR::DS,
            &ds_multi(&slices.orientation),
        );
        s(tags::IMAGE_POSITION_PATIENT, VR::DS, &ds_multi(&position));
        s(tags::SLICE_THICKNESS, VR::DS, &ds(slices.thickness_mm));
        s(tags::SLICE_LOCATION, VR::DS, &ds(location));

        // CT Image. Not an x-ray acquisition: the tube voltage and the
        // acquisition number are required to be there, and are empty.
        s(tags::IMAGE_TYPE, VR::CS, "DERIVED\\SECONDARY\\AXIAL");
        s(tags::KVP, VR::DS, "");
        s(tags::ACQUISITION_NUMBER, VR::IS, "");
        s(tags::RESCALE_INTERCEPT, VR::DS, &ds(rescale_intercept));
        s(tags::RESCALE_SLOPE, VR::DS, &ds(rescale_slope));
        s(tags::RESCALE_TYPE, VR::LO, rescale_type);

        // VOI LUT
        s(tags::WINDOW_CENTER, VR::DS, &ds(window[0]));
        s(tags::WINDOW_WIDTH, VR::DS, &ds(window[1]));

        // Image Pixel
        s(tags::PHOTOMETRIC_INTERPRETATION, VR::CS, "MONOCHROME2");
        put_us(&mut o, tags::SAMPLES_PER_PIXEL, 1);
        put_us(&mut o, tags::ROWS, slices.rows as u16);
        put_us(&mut o, tags::COLUMNS, slices.cols as u16);
        put_us(&mut o, tags::BITS_ALLOCATED, 16);
        put_us(&mut o, tags::BITS_STORED, 16);
        put_us(&mut o, tags::HIGH_BIT, 15);
        put_us(&mut o, tags::PIXEL_REPRESENTATION, 1);
        o.put(DataElement::new(
            tags::PIXEL_DATA,
            VR::OW,
            PrimitiveValue::from(bytes),
        ));

        write_file(o, &dir.join(slice_file_name(stem, k + 1)), PRODUCT)?;
    }

    Ok(Summary {
        files: slices.count,
        min,
        max,
        slope,
        slope_increased,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slice_files_are_recognised_by_their_name() {
        assert_eq!(slice_file_name("RSP_7", 1), "RSP_7_0001.dcm");
        assert_eq!(slice_file_name("RSP_7", 12345), "RSP_7_12345.dcm");
        assert!(is_slice_file("RSP_7", "RSP_7_0001.dcm"));
        assert!(is_slice_file("RSP_7", "RSP_7_12345.dcm"));
        // Not ours: another volume, another kind of file, a radiograph.
        assert!(!is_slice_file("RSP_7", "RSP_70_0001.dcm"));
        assert!(!is_slice_file("RSP_7", "RSP_7_0001.txt"));
        assert!(!is_slice_file("RSP_7", "RSP_7_.dcm"));
        assert!(!is_slice_file("RSP_7", "RSP_7_final.dcm"));
        assert!(!is_slice_file("RSP_7", "RSP_7.dcm"));
    }

    #[test]
    fn the_slope_is_kept_while_the_volume_fits_sixteen_signed_bits() {
        assert_eq!(fit_slope(0.001, -5.767, 16.064), (0.001, false));
        assert_eq!(fit_slope(0.001, -32.768, 32.767), (0.001, false));
        assert_eq!(fit_slope(0.001, 0.0, 32.768), (0.01, true));
        assert_eq!(fit_slope(0.001, -32.769, 0.0), (0.01, true));
        assert_eq!(fit_slope(0.001, -4000.0, 12.0), (1.0, true));
        let (slope, increased) = fit_slope(0.002, 0.0, 70.0);
        assert!(increased && (70.0 / slope).round() <= 32767.0, "{slope}");
    }
}
