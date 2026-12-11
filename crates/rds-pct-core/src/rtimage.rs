//! Builds and writes a DICOM RT Image (SOP class 1.2.840.10008.5.1.4.1.1.481.1).
//!
//! The WEPL map is stored as unsigned 16-bit pixels with
//! `WEPL = pixel * RescaleSlope + RescaleIntercept` (intercept = 0).
//!
//! Every tool that writes a radiograph goes through here, so that an RT
//! Image of the package has the same tags whichever tool made it.

use crate::config::{RtGeometryCfg, Unit, finite};
use crate::dicom::{
    Identity, SeriesContext, ds, ds_multi, new_uid, put_common, put_us, write_file,
};
use dicom_core::{DataElement, PrimitiveValue, Tag, VR};
use dicom_dictionary_std::{tags, uids};
use dicom_object::InMemDicomObject;
use std::path::Path;

/// One radiograph, ready to be written.
pub struct RtImage<'a> {
    pub rows: usize,
    pub cols: usize,
    /// WEPL in `unit`, in DICOM pixel order: `values[row * cols + col]`,
    /// row 0 = top.
    pub values: &'a [f64],
    /// Unit of `values` and of the stored WEPL.
    pub unit: Unit,
    /// WEPL per pixel value, in `unit`. Raised when the image needs it.
    pub rescale_slope: f64,
    /// Rescale Type (0028,1054); empty for `WEPL_MM` / `WEPL_CM`.
    pub rescale_type: &'a str,
    /// Image Plane Pixel Spacing: row spacing (vertical), column spacing.
    pub pixel_spacing_mm: [f64; 2],
    /// RT Image Position of the top-left pixel; empty to centre the image
    /// on the beam axis.
    pub position_mm: &'a [f64],
    /// Display window `[centre, width]` in `unit`; empty for min..max.
    pub window: &'a [f64],
    pub image_type: &'a [String],
    pub conversion_type: &'a str,
    /// RT Image Label (3002,0002); cut to its 16 characters here.
    pub label: &'a str,
    /// RT Image Name (3002,0003); cut to its 64 characters here.
    pub name: &'a str,
    pub description: &'a str,
    /// Derivation Description (0008,2111): where the image comes from.
    pub derivation: &'a str,
    pub instance_number: u32,
    pub series_number: i32,
    pub series_description: &'a str,
    pub operator: &'a str,
    pub geometry: &'a RtGeometryCfg,
}

/// What was written, for the console report.
pub struct Summary {
    pub min: f64,
    pub max: f64,
    pub slope: f64,
    pub clipped_negative: usize,
    pub slope_increased: bool,
}

fn truncate(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

/// The checks of the `[image]` keys that every tool with an RT Image has.
/// `image_type` needs three values: the third says what kind of RT Image
/// this is.
pub fn validate(
    rescale_slope: f64,
    position_mm: &[f64],
    window: &[f64],
    image_type: &[String],
) -> Result<(), String> {
    if !rescale_slope.is_finite() || rescale_slope <= 0.0 {
        return Err("image.rescale_slope must be > 0".into());
    }
    finite("image.rt_image_position_mm", position_mm)?;
    finite("image.window", window)?;
    if !matches!(position_mm.len(), 0 | 2) {
        return Err("image.rt_image_position_mm must be [] or [x, y]".into());
    }
    if !matches!(window.len(), 0 | 2) {
        return Err("image.window must be [] or [centre, width]".into());
    }
    if image_type.len() < 3 {
        return Err("image.image_type needs at least 3 values, e.g. [\"DERIVED\", \"SECONDARY\", \"RADIOGRAPH\"]".into());
    }
    Ok(())
}

pub fn write_rt_image(
    img: &RtImage,
    who: &Identity,
    ctx: &SeriesContext,
    out: &Path,
) -> Result<Summary, String> {
    let g = img.geometry;
    let pixels = img
        .rows
        .checked_mul(img.cols)
        .filter(|n| *n == img.values.len());
    if pixels.is_none() || img.rows == 0 || img.rows > 65535 || img.cols == 0 || img.cols > 65535 {
        return Err(format!(
            "{} values do not make an image of {} x {} pixels (65535 at most per side)",
            img.values.len(),
            img.cols,
            img.rows
        ));
    }

    // ---- pixel values -------------------------------------------------------
    let values = img.values;
    // A 16-bit pixel has no NaN and no infinity: the conversion below would
    // quietly store either as the largest pixel value, i.e. as the thickest
    // object in the image. The readers and the config checks already keep
    // them out; this is the last place to notice if something slipped by.
    if let Some(bad) = values.iter().find(|v| !v.is_finite()) {
        return Err(format!(
            "a WEPL value is not a finite number ({bad}) and cannot be stored as a pixel"
        ));
    }
    let min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);

    let mut slope = img.rescale_slope;
    let mut slope_increased = false;
    if max / slope > 65535.0 {
        slope = 10f64.powf((max / 65535.0).log10().ceil());
        slope_increased = true;
    }

    let mut clipped_negative = 0;
    let mut bytes = Vec::with_capacity(values.len() * 2);
    for v in values {
        let mut p = (v / slope).round();
        if p < 0.0 {
            p = 0.0;
            clipped_negative += 1;
        }
        bytes.extend_from_slice(&(p.min(65535.0) as u16).to_le_bytes());
    }

    // ---- geometry -----------------------------------------------------------
    let [row_sp, col_sp] = img.pixel_spacing_mm;
    let position = if img.position_mm.len() == 2 {
        [img.position_mm[0], img.position_mm[1]]
    } else {
        // centre of the top-left pixel; image centred on the beam axis, y up
        [
            -((img.cols as f64 - 1.0) / 2.0) * col_sp,
            ((img.rows as f64 - 1.0) / 2.0) * row_sp,
        ]
    };
    let (wc, ww) = if img.window.len() == 2 {
        (img.window[0], img.window[1])
    } else {
        ((max + min) / 2.0, (max - min).max(slope))
    };
    let rescale_type = if img.rescale_type.is_empty() {
        format!("WEPL_{}", img.unit.name().to_uppercase())
    } else {
        img.rescale_type.to_string()
    };
    let sop_instance_uid = new_uid();

    // ---- dataset ------------------------------------------------------------
    let mut o = InMemDicomObject::new_empty();
    put_common(&mut o, who, ctx, uids::RT_IMAGE_STORAGE, &sop_instance_uid);
    let mut s = |tag: Tag, vr: VR, v: &str| {
        o.put_str(tag, vr, v.to_string());
    };

    // RT Series
    s(tags::MODALITY, VR::CS, "RTIMAGE");
    s(tags::SERIES_INSTANCE_UID, VR::UI, &ctx.series_uid);
    s(tags::SERIES_NUMBER, VR::IS, &img.series_number.to_string());
    s(tags::SERIES_DATE, VR::DA, &ctx.date);
    s(tags::SERIES_TIME, VR::TM, &ctx.time);
    s(tags::SERIES_DESCRIPTION, VR::LO, img.series_description);
    s(tags::OPERATORS_NAME, VR::PN, img.operator);

    // General Image
    s(
        tags::INSTANCE_NUMBER,
        VR::IS,
        &img.instance_number.to_string(),
    );
    s(tags::PATIENT_ORIENTATION, VR::CS, "");
    s(tags::CONTENT_DATE, VR::DA, &ctx.date);
    s(tags::CONTENT_TIME, VR::TM, &ctx.time);
    s(tags::DERIVATION_DESCRIPTION, VR::ST, img.derivation);

    // RT Image
    s(tags::IMAGE_TYPE, VR::CS, &img.image_type.join("\\"));
    s(tags::CONVERSION_TYPE, VR::CS, img.conversion_type);
    s(tags::RT_IMAGE_LABEL, VR::SH, &truncate(img.label, 16));
    s(tags::RT_IMAGE_NAME, VR::LO, &truncate(img.name, 64));
    s(tags::RT_IMAGE_DESCRIPTION, VR::ST, img.description);
    s(tags::RT_IMAGE_PLANE, VR::CS, "NORMAL");
    s(
        tags::X_RAY_IMAGE_RECEPTOR_ANGLE,
        VR::DS,
        &ds(g.x_ray_image_receptor_angle_deg),
    );
    if g.x_ray_image_receptor_translation_mm.len() == 3 {
        s(
            tags::X_RAY_IMAGE_RECEPTOR_TRANSLATION,
            VR::DS,
            &ds_multi(&g.x_ray_image_receptor_translation_mm),
        );
    }
    s(
        tags::IMAGE_PLANE_PIXEL_SPACING,
        VR::DS,
        &ds_multi(&[row_sp, col_sp]),
    );
    s(tags::RT_IMAGE_POSITION, VR::DS, &ds_multi(&position));
    s(
        tags::RADIATION_MACHINE_NAME,
        VR::SH,
        &g.radiation_machine_name,
    );
    s(
        tags::PRIMARY_DOSIMETER_UNIT,
        VR::CS,
        &g.primary_dosimeter_unit,
    );
    s(
        tags::RADIATION_MACHINE_SAD,
        VR::DS,
        &ds(g.radiation_machine_sad_mm),
    );
    s(tags::RT_IMAGE_SID, VR::DS, &ds(g.rt_image_sid_mm));
    s(tags::GANTRY_ANGLE, VR::DS, &ds(g.gantry_angle_deg));
    s(
        tags::BEAM_LIMITING_DEVICE_ANGLE,
        VR::DS,
        &ds(g.beam_limiting_device_angle_deg),
    );
    s(
        tags::PATIENT_SUPPORT_ANGLE,
        VR::DS,
        &ds(g.patient_support_angle_deg),
    );

    // Modality LUT / VOI LUT
    s(tags::RESCALE_INTERCEPT, VR::DS, "0");
    s(tags::RESCALE_SLOPE, VR::DS, &ds(slope));
    s(tags::RESCALE_TYPE, VR::LO, &rescale_type);
    s(tags::WINDOW_CENTER, VR::DS, &ds(wc));
    s(tags::WINDOW_WIDTH, VR::DS, &ds(ww));

    // Image Pixel
    o.put_str(tags::PHOTOMETRIC_INTERPRETATION, VR::CS, "MONOCHROME2");
    put_us(&mut o, tags::SAMPLES_PER_PIXEL, 1);
    put_us(&mut o, tags::ROWS, img.rows as u16);
    put_us(&mut o, tags::COLUMNS, img.cols as u16);
    put_us(&mut o, tags::BITS_ALLOCATED, 16);
    put_us(&mut o, tags::BITS_STORED, 16);
    put_us(&mut o, tags::HIGH_BIT, 15);
    put_us(&mut o, tags::PIXEL_REPRESENTATION, 0);
    o.put(DataElement::new(
        tags::PIXEL_DATA,
        VR::OW,
        PrimitiveValue::from(bytes),
    ));

    // ---- write --------------------------------------------------------------
    write_file(o, out, who.product)?;

    Ok(Summary {
        min,
        max,
        slope,
        clipped_negative,
        slope_increased,
    })
}
