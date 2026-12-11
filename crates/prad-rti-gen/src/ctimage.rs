//! The CT series of a volume read from a ROOT file: prad-rti-gen's
//! configuration and description of where the volume came from, written by
//! the shared CT writer (`rds_pct_core::ctimage`).

use crate::PRODUCT;
use crate::config::Config;
use crate::volume::Volume;
use rds_pct_core::ctimage::{self, Slices};
pub use rds_pct_core::ctimage::{Summary, existing_slices};
use rds_pct_core::dicom::{Identity, SeriesContext, ds};
use std::path::Path;

/// Write the volume `vol` of the ROOT file `source`, cut into `slices`, as
/// a CT series into `dir`: the configuration of prad-rti-gen and a
/// Derivation Description that names the file and the iteration.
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
        vol.grid.dims[0],
        vol.grid.dims[1],
        vol.grid.dims[2],
        ds(vol.grid.voxel_mm),
        ds(slices.thickness_mm),
        vc.slice_axis.name(),
    );
    ctimage::write_ct_series(
        slices,
        &ctimage::Series {
            output: vc.output,
            hu_to_rsp: &vc.hu_to_rsp,
            rescale_slope: vc.rescale_slope,
            rescale_type: &vc.rescale_type,
            window: &vc.window,
            patient_position: &vc.patient_position,
            series_number,
            series_description: &vc.series_description,
            derivation: &derivation,
        },
        &who,
        ctx,
        dir,
        stem,
    )
}
