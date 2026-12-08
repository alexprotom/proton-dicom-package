//! What every DICOM object of the package shares: UIDs, Decimal Strings,
//! the patient / study / equipment modules and the file meta information.

use crate::config::{PatientCfg, StudyCfg};
use dicom_core::{DataElement, PrimitiveValue, Tag, VR};
use dicom_dictionary_std::{tags, uids};
use dicom_object::{FileMetaTableBuilder, InMemDicomObject};
use std::path::Path;

/// The tool that writes an object. It goes into the equipment module and
/// the file meta information, so that a file says which program made it.
#[derive(Debug, Clone, Copy)]
pub struct Product {
    /// Manufacturer's Model Name (0008,1090): the tool, e.g. `prad-rti-gen`.
    pub name: &'static str,
    /// Software Versions (0018,1020).
    pub version: &'static str,
    /// Start of the Implementation Version Name (0002,0013), which is
    /// `<tag>_<version>` and at most 16 characters: keep it short.
    pub tag: &'static str,
}

impl Product {
    /// Implementation Version Name: a Short String, 16 characters at most.
    fn implementation_version_name(&self) -> String {
        format!("{}_{}", self.tag, self.version)
            .chars()
            .take(16)
            .collect()
    }
}

/// UIDs and timestamps shared by everything written in one run.
pub struct SeriesContext {
    pub study_uid: String,
    /// Series of the RT Images. A volume is a series of its own.
    pub series_uid: String,
    pub frame_of_reference_uid: String,
    pub date: String,
    pub time: String,
}

impl SeriesContext {
    pub fn new(study: &StudyCfg) -> Self {
        let now = chrono::Local::now();
        let pick = |s: &str| {
            if s.is_empty() {
                new_uid()
            } else {
                s.to_string()
            }
        };
        SeriesContext {
            study_uid: pick(&study.study_instance_uid),
            series_uid: pick(&study.series_instance_uid),
            frame_of_reference_uid: pick(&study.frame_of_reference_uid),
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
pub fn ds(v: f64) -> String {
    let s = format!("{v}");
    if s.len() <= 16 {
        return s;
    }
    // fixed point with as many decimals as fit (e.g. 103.92799999999998 -> "103.928")
    for prec in (1..=14).rev() {
        let s = format!("{v:.prec$}");
        let s = s.trim_end_matches('0').trim_end_matches('.');
        if s.len() <= 16 && s.parse::<f64>().is_ok_and(|p| p != 0.0) {
            return s.to_string();
        }
    }
    // very large or very small magnitudes
    for prec in (0..=9).rev() {
        let s = format!("{v:.prec$e}");
        if s.len() <= 16 {
            return s;
        }
    }
    format!("{v:e}")
}

pub fn ds_multi(v: &[f64]) -> String {
    v.iter().map(|x| ds(*x)).collect::<Vec<_>>().join("\\")
}

/// Implementation Class UID identifying the package (fixed, 2.25
/// UUID-derived). The same for every tool: the Implementation Version Name
/// tells them apart.
const IMPLEMENTATION_CLASS_UID: &str = "2.25.296171474470618474126498346346427302511";

pub fn put_us(o: &mut InMemDicomObject, tag: Tag, v: u16) {
    o.put(DataElement::new(tag, VR::US, PrimitiveValue::from(v)));
}

/// Whose data an object is, and which tool writes it.
pub struct Identity<'a> {
    pub patient: &'a PatientCfg,
    pub study: &'a StudyCfg,
    pub product: Product,
}

/// The modules that are the same in every object of a run: SOP Common,
/// Patient, General Study, Frame of Reference and General Equipment.
pub fn put_common(
    o: &mut InMemDicomObject,
    who: &Identity,
    ctx: &SeriesContext,
    sop_class_uid: &str,
    sop_instance_uid: &str,
) {
    let st = who.study;
    let mut s = |tag: Tag, vr: VR, v: &str| {
        o.put_str(tag, vr, v.to_string());
    };

    // SOP Common
    s(
        tags::SPECIFIC_CHARACTER_SET,
        VR::CS,
        &st.specific_character_set,
    );
    s(tags::INSTANCE_CREATION_DATE, VR::DA, &ctx.date);
    s(tags::INSTANCE_CREATION_TIME, VR::TM, &ctx.time);
    s(tags::SOP_CLASS_UID, VR::UI, sop_class_uid);
    s(tags::SOP_INSTANCE_UID, VR::UI, sop_instance_uid);

    // Patient
    s(tags::PATIENT_NAME, VR::PN, &who.patient.name);
    s(tags::PATIENT_ID, VR::LO, &who.patient.id);
    s(tags::PATIENT_BIRTH_DATE, VR::DA, &who.patient.birth_date);
    s(tags::PATIENT_SEX, VR::CS, &who.patient.sex);

    // General Study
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

    // Frame of Reference
    s(
        tags::FRAME_OF_REFERENCE_UID,
        VR::UI,
        &ctx.frame_of_reference_uid,
    );
    s(tags::POSITION_REFERENCE_INDICATOR, VR::LO, "");

    // General Equipment
    s(tags::MANUFACTURER, VR::LO, &st.manufacturer);
    s(tags::INSTITUTION_NAME, VR::LO, &st.institution_name);
    s(tags::MANUFACTURER_MODEL_NAME, VR::LO, who.product.name);
    s(tags::SOFTWARE_VERSIONS, VR::LO, who.product.version);
}

/// Add the file meta information and write the object, Explicit VR Little Endian.
pub fn write_file(o: InMemDicomObject, out: &Path, product: Product) -> Result<(), String> {
    let file = o
        .with_meta(
            FileMetaTableBuilder::new()
                .transfer_syntax(uids::EXPLICIT_VR_LITTLE_ENDIAN)
                .implementation_class_uid(IMPLEMENTATION_CLASS_UID)
                .implementation_version_name(product.implementation_version_name()),
        )
        .map_err(|e| format!("building file meta: {e}"))?;
    file.write_to_file(out)
        .map_err(|e| format!("writing {}: {e}", out.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::is_valid_uid;

    #[test]
    fn decimal_strings_fit_sixteen_characters() {
        for v in [
            0.0,
            0.01,
            1000.0,
            -199.5,
            103.92799999999998,
            1e-12,
            123456789012345678.0,
            -0.000123456789,
        ] {
            let s = ds(v);
            assert!(s.len() <= 16, "{v} -> {s}");
            let back: f64 = s.parse().unwrap();
            assert!((back - v).abs() <= v.abs() * 1e-6 + 1e-15, "{v} -> {s}");
        }
        assert_eq!(ds(103.92799999999998), "103.928");
        assert_eq!(ds(0.01), "0.01");
    }

    #[test]
    fn generated_uids_are_valid() {
        let uid = new_uid();
        assert!(is_valid_uid(&uid), "{uid}");
        assert!(is_valid_uid(IMPLEMENTATION_CLASS_UID));
    }

    #[test]
    fn the_implementation_version_name_is_a_short_string() {
        let name = |tag, version| {
            Product {
                name: "tool",
                version,
                tag,
            }
            .implementation_version_name()
        };
        assert_eq!(name("PRADRTI", "0.3.0"), "PRADRTI_0.3.0");
        // 16 characters is all a Short String holds.
        assert_eq!(name("RADMLP", "10.20.30-rc.1"), "RADMLP_10.20.30-");
    }
}
