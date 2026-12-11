//! A WEPL map read from a ROOT scan, as a DICOM RT Image.
//!
//! What an RT Image of the package looks like is defined once, in
//! `rds_pct_core::rtimage`; this is what `prad-rti-gen` puts into it.

use crate::PRODUCT;
use crate::config::Config;
use crate::reader::Image;
use rds_pct_core::dicom::{Identity, SeriesContext};
use rds_pct_core::rtimage::{RtImage, Summary};
use std::path::Path;

pub fn write_rt_image(
    img: &Image,
    cfg: &Config,
    ctx: &SeriesContext,
    instance_number: u32,
    source: &Path,
    out: &Path,
) -> Result<Summary, String> {
    let ic = &cfg.image;
    let st = &cfg.study;

    let factor = cfg.input.wepl_unit.to_mm() / ic.output_unit.to_mm();
    let values: Vec<f64> = img.data.iter().map(|v| v * factor).collect();

    let stem = source
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let label = if ic.rt_image_label.is_empty() {
        &stem
    } else {
        &ic.rt_image_label
    };
    let derivation = format!(
        "WEPL map converted from ROOT TTree scan '{}' ({} x {} bins, WEPL in {})",
        source
            .file_name()
            .map(|f| f.to_string_lossy())
            .unwrap_or_default(),
        img.cols,
        img.rows,
        cfg.input.wepl_unit.name()
    );

    rds_pct_core::rtimage::write_rt_image(
        &RtImage {
            rows: img.rows,
            cols: img.cols,
            values: &values,
            unit: ic.output_unit,
            rescale_slope: ic.rescale_slope,
            rescale_type: &ic.rescale_type,
            pixel_spacing_mm: ic.pixel_spacing_mm,
            position_mm: &ic.rt_image_position_mm,
            window: &ic.window,
            image_type: &ic.image_type,
            conversion_type: &ic.conversion_type,
            label,
            name: &ic.rt_image_name,
            description: &ic.rt_image_description,
            derivation: &derivation,
            instance_number,
            series_number: st.series_number,
            series_description: &st.series_description,
            operator: &st.operator,
            geometry: &cfg.geometry,
        },
        &Identity {
            patient: &cfg.patient,
            study: st,
            product: PRODUCT,
        },
        ctx,
        out,
    )
}
