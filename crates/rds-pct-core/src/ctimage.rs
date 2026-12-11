//! A volume cut into slices and written as a series of DICOM CT Images
//! (SOP class 1.2.840.10008.5.1.4.1.1.2), one file per slice: the relative
//! stopping power (RSP) of a proton CT, whether prad-rti-gen read it from the
//! ROOT file of the reconstruction macros or pct-recon reconstructed it.
//!
//! The RSP is stored as signed 16-bit pixels in one of two scales:
//!
//! * `hu`: Hounsfield units, `HU = pixel * RescaleSlope` (1 HU, unless the
//!   volume would not fit; intercept 0) - the HU that the HU-to-RSP
//!   calibration curve of a planning system ([`HuCurve`]) turns into this
//!   RSP, so that a planning system with the same curve reads the RSP back;
//! * `rsp`: the RSP itself, `RSP = pixel * RescaleSlope` (intercept 0).
//!
//! Signed, because a reconstruction has negative values (noise around
//! zero, artefacts) and clipping them would change the image.

use crate::dicom::{
    Identity, SeriesContext, ds, ds_multi, new_uid, put_common, put_us, write_file,
};
use dicom_core::{DataElement, PrimitiveValue, Tag, VR};
use dicom_dictionary_std::{tags, uids};
use dicom_object::InMemDicomObject;
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// More slices than this are a mistyped thickness, not a series.
const MAX_SLICES: usize = 10_000;
/// A slice boundary this close (in voxels) to a voxel boundary is on it.
const SNAP: f64 = 1e-9;

/// One of the three axes of the reconstruction grid.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Axis {
    X,
    Y,
    Z,
}

impl Axis {
    pub fn index(self) -> usize {
        self as usize
    }
    pub fn name(self) -> &'static str {
        ["X", "Y", "Z"][self.index()]
    }
}

/// A direction in the patient: Left, Right, Anterior, Posterior, Superior
/// (head), Inferior (feet).
#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
pub enum Direction {
    L,
    R,
    A,
    P,
    S,
    I,
}

impl Direction {
    /// Unit vector in the DICOM patient coordinate system, whose axes
    /// point to the patient's left, posterior and head.
    pub fn vector(self) -> [f64; 3] {
        match self {
            Direction::L => [1.0, 0.0, 0.0],
            Direction::R => [-1.0, 0.0, 0.0],
            Direction::P => [0.0, 1.0, 0.0],
            Direction::A => [0.0, -1.0, 0.0],
            Direction::S => [0.0, 0.0, 1.0],
            Direction::I => [0.0, 0.0, -1.0],
        }
    }
    /// The patient axis this direction lies on: 0 left-right, 1
    /// anterior-posterior, 2 head-feet.
    pub fn patient_axis(self) -> usize {
        match self {
            Direction::L | Direction::R => 0,
            Direction::A | Direction::P => 1,
            Direction::S | Direction::I => 2,
        }
    }
}

/// What a stored volume value means.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Scale {
    /// The relative stopping power itself (water = 1).
    Rsp,
    /// Hounsfield units: the RSP read backwards through a [`HuCurve`].
    Hu,
}

/// The HU-to-RSP calibration curve of a treatment planning system: points
/// (HU, RSP), linear in between and, beyond the ends, along the first and
/// the last segment. A volume of RSP is stored in HU by reading the curve
/// backwards, so that a planning system with the same curve reads the RSP
/// back. Both columns rise strictly: otherwise one RSP would have more
/// than one HU.
#[derive(Debug, Clone, PartialEq)]
pub struct HuCurve {
    hu: Vec<f64>,
    rsp: Vec<f64>,
}

impl HuCurve {
    pub fn new(points: &[[f64; 2]]) -> Result<HuCurve, String> {
        if points.len() < 2 {
            return Err("needs at least two points [HU, RSP]".into());
        }
        if let Some(p) = points
            .iter()
            .find(|p| !p[0].is_finite() || !p[1].is_finite())
        {
            return Err(format!("has a point that is not two numbers: {p:?}"));
        }
        if let Some(p) = points.iter().find(|p| p[1] < 0.0) {
            return Err(format!("has a negative RSP: [{}, {}]", p[0], p[1]));
        }
        for w in points.windows(2) {
            if w[1][0] <= w[0][0] || w[1][1] <= w[0][1] {
                return Err(format!(
                    "must rise in both HU and RSP from point to point: [{}, {}] is followed by \
                     [{}, {}]",
                    w[0][0], w[0][1], w[1][0], w[1][1]
                ));
            }
        }
        Ok(HuCurve {
            hu: points.iter().map(|p| p[0]).collect(),
            rsp: points.iter().map(|p| p[1]).collect(),
        })
    }

    /// The HU whose RSP is `rsp`: the curve read backwards.
    pub fn hu(&self, rsp: f64) -> f64 {
        along(&self.rsp, &self.hu, rsp)
    }

    /// The RSP of `hu`, as a planning system with this curve reads it.
    pub fn rsp(&self, hu: f64) -> f64 {
        along(&self.hu, &self.rsp, hu)
    }
}

/// `y` at `x` on the polyline through the points `(xs, ys)`, `xs` rising,
/// extended beyond its ends along the first and the last segment.
fn along(xs: &[f64], ys: &[f64], x: f64) -> f64 {
    // The segment that ends at the first point above x, kept on the curve.
    let k = xs.partition_point(|&p| p <= x).clamp(1, xs.len() - 1);
    let (x0, x1, y0, y1) = (xs[k - 1], xs[k], ys[k - 1], ys[k]);
    y0 + (x - x0) * (y1 - y0) / (x1 - x0)
}

/// A slice thickness is 0 (the voxel size) or a positive, finite length.
pub fn check_slice_thickness(mm: f64) -> Result<(), String> {
    if mm.is_finite() && mm >= 0.0 {
        Ok(())
    } else {
        Err("must be a length in mm, or 0 for the voxel size".into())
    }
}

/// A volume on a regular grid of cubic voxels.
pub struct Volume {
    /// Voxels along X, Y, Z.
    pub dims: [usize; 3],
    pub voxel_mm: f64,
    /// Lower edge of the grid along X, Y, Z.
    pub edge_mm: [f64; 3],
    /// Values, indexed `(x * ny + y) * nz + z`.
    pub data: Vec<f32>,
}

/// How a grid lies in the patient, and how it is cut.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    /// Axis of the grid along which the volume is cut into slices.
    pub slice_axis: Axis,
    /// Where the +X, +Y and +Z axes of the grid point in the patient.
    pub patient_axes: [Direction; 3],
}

/// Three directions along three different patient axes: anything else
/// (two axes both pointing left-right, say) is not a grid.
pub fn check_patient_axes(axes: &[Direction; 3]) -> Result<(), String> {
    let mut seen = [false; 3];
    for d in axes {
        seen[d.patient_axis()] = true;
    }
    if seen == [true; 3] {
        Ok(())
    } else {
        Err("needs one of L/R, one of A/P and one of S/I, e.g. [\"L\", \"S\", \"P\"]".into())
    }
}

/// The volume as a stack of images, ready to be written.
pub struct Slices {
    pub rows: usize,
    pub cols: usize,
    pub count: usize,
    pub thickness_mm: f64,
    /// In-plane size of a pixel (the voxel size).
    pub pixel_mm: f64,
    /// Image Orientation (Patient): the direction along a row (increasing
    /// column), then along a column (increasing row).
    pub orientation: [f64; 6],
    /// Image Position (Patient) of each slice: centre of its first pixel.
    pub positions: Vec<[f64; 3]>,
    /// RSP, slice after slice, row after row.
    pub data: Vec<f32>,
    /// Length at the far end of the slice axis that did not fill a slice.
    pub leftover_mm: f64,
}

/// The native slices that one slice averages, each with its weight.
type Slab = Vec<(usize, f64)>;

/// For each slice, the native slices it averages and their weights (which
/// add up to 1), and the length that is left over at the far end.
///
/// A slice is the mean of the volume over its thickness: a native slice
/// counts by the part of it that lies inside. That is exact for any
/// thickness - 2 mm voxels cut into 3 mm slices take 2/3 of one voxel and
/// 1/3 of the next - and invents nothing: thinner slices than the voxels
/// repeat values, they do not interpolate.
fn slabs(n: usize, voxel_mm: f64, thickness_mm: f64) -> Result<(Vec<Slab>, f64), String> {
    // In units of one voxel.
    let t = thickness_mm / voxel_mm;
    let length = n as f64;
    if !(t.is_finite() && t > 0.0) {
        return Err(format!(
            "a slice thickness of {thickness_mm} mm is not usable"
        ));
    }
    let count = length / t + SNAP;
    if count < 1.0 {
        return Err(format!(
            "a slice thickness of {thickness_mm} mm is more than the volume has along the \
             slice axis ({} mm)",
            length * voxel_mm
        ));
    }
    if count > MAX_SLICES as f64 {
        return Err(format!(
            "a slice thickness of {thickness_mm} mm would give {} slices (at most {MAX_SLICES})",
            count.floor()
        ));
    }
    let count = count.floor() as usize;
    let snap = |b: f64| {
        let r = b.round();
        if (b - r).abs() < SNAP { r } else { b }
    };
    let mut weights = Vec::with_capacity(count);
    for k in 0..count {
        let lo = snap(k as f64 * t);
        let hi = snap((k + 1) as f64 * t).min(length);
        let mut w = Vec::new();
        let mut j = lo.floor() as usize;
        while (j as f64) < hi && j < n {
            let part = hi.min((j + 1) as f64) - lo.max(j as f64);
            if part > 0.0 {
                w.push((j, part));
            }
            j += 1;
        }
        let total: f64 = w.iter().map(|(_, p)| p).sum();
        for (_, p) in &mut w {
            *p /= total;
        }
        weights.push(w);
    }
    let leftover = snap(length - count as f64 * t).max(0.0) * voxel_mm;
    Ok((weights, leftover))
}

/// The grid axis that lies along `target` (a unit vector in the patient),
/// and whether it runs the other way.
fn axis_along(dirs: &[[f64; 3]; 3], target: [f64; 3]) -> (usize, bool) {
    for (a, d) in dirs.iter().enumerate() {
        let dot: f64 = (0..3).map(|i| d[i] * target[i]).sum();
        if dot.abs() > 0.5 {
            return (a, dot < 0.0);
        }
    }
    unreachable!("the three grid axes lie on the three patient axes")
}

/// Cut the volume into slices of `thickness_mm` along the configured axis
/// and lay each one out the way its plane is conventionally shown:
///
/// * transverse (slices along head-feet): patient's left on the right of
///   the image, posterior at the bottom;
/// * coronal (slices along front-back): left on the right, feet at the bottom;
/// * sagittal (slices along left-right): posterior on the right, feet at
///   the bottom.
pub fn slice(vol: &Volume, layout: &Layout, thickness_mm: f64) -> Result<Slices, String> {
    let dirs = layout.patient_axes.map(|d| d.vector());
    let normal_axis = layout.slice_axis.index();
    let (across, down) = match layout.patient_axes[normal_axis].patient_axis() {
        2 => ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        1 => ([1.0, 0.0, 0.0], [0.0, 0.0, -1.0]),
        _ => ([0.0, 1.0, 0.0], [0.0, 0.0, -1.0]),
    };
    let (col_axis, col_reversed) = axis_along(&dirs, across);
    let (row_axis, row_reversed) = axis_along(&dirs, down);
    let cols = vol.dims[col_axis];
    let rows = vol.dims[row_axis];

    let thickness_mm = if thickness_mm == 0.0 {
        vol.voxel_mm
    } else {
        thickness_mm
    };
    let (weights, leftover_mm) = slabs(vol.dims[normal_axis], vol.voxel_mm, thickness_mm)?;
    let count = weights.len();

    // Voxel index along an in-plane axis for a pixel index.
    let pick = |i: usize, n: usize, reversed: bool| if reversed { n - 1 - i } else { i };
    let [_, ny, nz] = vol.dims;
    let mut data = Vec::with_capacity(count * rows * cols);
    let mut voxel = [0usize; 3];
    for w in &weights {
        for r in 0..rows {
            voxel[row_axis] = pick(r, rows, row_reversed);
            for c in 0..cols {
                voxel[col_axis] = pick(c, cols, col_reversed);
                let mut sum = 0.0f64;
                for (j, part) in w {
                    voxel[normal_axis] = *j;
                    let k = (voxel[0] * ny + voxel[1]) * nz + voxel[2];
                    sum += part * f64::from(vol.data[k]);
                }
                data.push(sum as f32);
            }
        }
    }

    // Centre of the first pixel (row 0, column 0) of each slice: along the
    // in-plane axes the centre of a voxel, along the slice axis the middle
    // of the slice.
    let centre = |axis: usize, i: usize| vol.edge_mm[axis] + (i as f64 + 0.5) * vol.voxel_mm;
    let mut positions = Vec::with_capacity(count);
    for k in 0..count {
        let mut along = [0.0; 3];
        along[col_axis] = centre(col_axis, pick(0, cols, col_reversed));
        along[row_axis] = centre(row_axis, pick(0, rows, row_reversed));
        along[normal_axis] = vol.edge_mm[normal_axis] + (k as f64 + 0.5) * thickness_mm;
        let mut p = [0.0; 3];
        for (a, d) in dirs.iter().enumerate() {
            for i in 0..3 {
                p[i] += d[i] * along[a];
            }
        }
        positions.push(p);
    }

    Ok(Slices {
        rows,
        cols,
        count,
        thickness_mm,
        pixel_mm: vol.voxel_mm,
        orientation: [across[0], across[1], across[2], down[0], down[1], down[2]],
        positions,
        data,
        leftover_mm,
    })
}

/// What a CT series says about itself besides its slices.
pub struct Series<'a> {
    pub output: Scale,
    /// The HU-to-RSP calibration curve, points [HU, RSP], for `Scale::Hu`.
    pub hu_to_rsp: &'a [[f64; 2]],
    /// RSP per pixel value for `Scale::Rsp` (HU are stored as 1 HU per
    /// pixel value); either is raised to the next power of ten that fits
    /// when the volume would not fit into 16 signed bits.
    pub rescale_slope: f64,
    /// Rescale Type (0028,1054); empty: "RSP" / "HU".
    pub rescale_type: &'a str,
    /// Display window [centre, width] in the stored unit; empty: RSP 0..2,
    /// HU -1000..1000.
    pub window: &'a [f64],
    /// Patient Position (0018,5100).
    pub patient_position: &'a str,
    pub series_number: i32,
    pub series_description: &'a str,
    /// Derivation Description (0008,2111): where the volume came from.
    pub derivation: &'a str,
}

/// What was written, for the console report.
#[derive(Debug, Clone)]
pub struct Summary {
    pub files: usize,
    /// Smallest and largest RSP in the slices.
    pub min: f64,
    pub max: f64,
    /// RSP or HU per pixel value that was used.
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

/// RSP or HU per pixel value: the configured one, or - when the volume does
/// not fit into 16 signed bits with it - the next power of ten that does.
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

/// Write `slices` as a CT series into `dir`, one file per slice named
/// [`slice_file_name`]`(stem, n)`.
pub fn write_ct_series(
    slices: &Slices,
    series: &Series<'_>,
    who: &Identity<'_>,
    ctx: &SeriesContext,
    dir: &Path,
    stem: &str,
) -> Result<Summary, String> {
    // ---- pixel scale, the same for every slice ------------------------------
    // A 16-bit pixel has no NaN and no infinity. The readers refuse them;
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
    // The stored quantity: the RSP, or the HU the curve gives it. The curve
    // rises, so the extremes of the HU are those of the RSP.
    let curve = match series.output {
        Scale::Rsp => None,
        Scale::Hu => {
            Some(HuCurve::new(series.hu_to_rsp).map_err(|e| format!("the HU-to-RSP curve {e}"))?)
        }
    };
    let stored = |rsp: f64| curve.as_ref().map_or(rsp, |c| c.hu(rsp));
    let (configured, default_type, default_window) = match series.output {
        Scale::Rsp => (series.rescale_slope, "RSP", [1.0, 2.0]),
        Scale::Hu => (1.0, "HU", [0.0, 2000.0]),
    };
    let (slope, slope_increased) = fit_slope(configured, stored(min), stored(max));
    let rescale_type = if series.rescale_type.is_empty() {
        default_type
    } else {
        series.rescale_type
    };
    let window = if series.window.len() == 2 {
        [series.window[0], series.window[1]]
    } else {
        default_window
    };

    let series_uid = new_uid();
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
            let p = (stored(f64::from(*v)) / slope).round() as i16;
            bytes.extend_from_slice(&p.to_le_bytes());
        }

        let mut o = InMemDicomObject::new_empty();
        put_common(&mut o, who, ctx, uids::CT_IMAGE_STORAGE, &new_uid());
        let mut s = |tag: Tag, vr: VR, v: &str| {
            o.put_str(tag, vr, v.to_string());
        };

        // General Series
        s(tags::MODALITY, VR::CS, "CT");
        s(tags::SERIES_INSTANCE_UID, VR::UI, &series_uid);
        s(
            tags::SERIES_NUMBER,
            VR::IS,
            &series.series_number.to_string(),
        );
        s(tags::SERIES_DATE, VR::DA, &ctx.date);
        s(tags::SERIES_TIME, VR::TM, &ctx.time);
        s(tags::SERIES_DESCRIPTION, VR::LO, series.series_description);
        s(tags::OPERATORS_NAME, VR::PN, &who.study.operator);
        s(tags::PATIENT_POSITION, VR::CS, series.patient_position);

        // General Image
        s(tags::INSTANCE_NUMBER, VR::IS, &(k + 1).to_string());
        s(tags::CONTENT_DATE, VR::DA, &ctx.date);
        s(tags::CONTENT_TIME, VR::TM, &ctx.time);
        s(tags::DERIVATION_DESCRIPTION, VR::ST, series.derivation);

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
        s(tags::RESCALE_INTERCEPT, VR::DS, "0");
        s(tags::RESCALE_SLOPE, VR::DS, &ds(slope));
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

        write_file(o, &dir.join(slice_file_name(stem, k + 1)), who.product)?;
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

    /// X to the patient's left, Y to the head, Z to the back; slices along Y.
    fn default_layout() -> Layout {
        Layout {
            slice_axis: Axis::Y,
            patient_axes: [Direction::L, Direction::S, Direction::P],
        }
    }

    /// A volume whose value tells the voxel: 100 x + 10 y + z.
    fn labelled(dims: [usize; 3]) -> Volume {
        let [nx, ny, nz] = dims;
        let mut data = Vec::new();
        for x in 0..nx {
            for y in 0..ny {
                for z in 0..nz {
                    data.push((100 * x + 10 * y + z) as f32);
                }
            }
        }
        Volume {
            dims,
            voxel_mm: 2.0,
            edge_mm: [-4.0; 3],
            data,
        }
    }

    #[test]
    fn the_native_thickness_copies_the_voxels() {
        let (w, left) = slabs(150, 2.0, 2.0).unwrap();
        assert_eq!(w.len(), 150);
        assert!(w.iter().enumerate().all(|(k, w)| w == &[(k, 1.0)]));
        assert_eq!(left, 0.0);
        // Also when the voxel size is not a binary fraction.
        let (w, left) = slabs(7, 0.3, 0.3).unwrap();
        assert!(w.iter().enumerate().all(|(k, w)| w == &[(k, 1.0)]));
        assert_eq!(left, 0.0);
    }

    #[test]
    fn thicker_slices_average_by_overlap() {
        // Twice the voxel: two halves.
        let (w, left) = slabs(150, 2.0, 4.0).unwrap();
        assert_eq!(w.len(), 75);
        assert_eq!(w[3], [(6, 0.5), (7, 0.5)]);
        assert_eq!(left, 0.0);

        // 2 mm voxels in 3 mm slices: 2/3 + 1/3, then 1/3 + 2/3.
        let (w, left) = slabs(150, 2.0, 3.0).unwrap();
        assert_eq!(w.len(), 100);
        let close = |a: &[(usize, f64)], b: &[(usize, f64)]| {
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|(a, b)| a.0 == b.0 && (a.1 - b.1).abs() < 1e-12)
        };
        assert!(
            close(&w[0], &[(0, 2.0 / 3.0), (1, 1.0 / 3.0)]),
            "{:?}",
            w[0]
        );
        assert!(
            close(&w[1], &[(1, 1.0 / 3.0), (2, 2.0 / 3.0)]),
            "{:?}",
            w[1]
        );
        assert!(close(&w[99], &[(148, 1.0 / 3.0), (149, 2.0 / 3.0)]));
        assert_eq!(left, 0.0);
        for w in &w {
            assert!((w.iter().map(|(_, p)| p).sum::<f64>() - 1.0).abs() < 1e-12);
        }

        // What does not fill a slice is left over, not squeezed in.
        let (w, left) = slabs(3, 2.0, 4.0).unwrap();
        assert_eq!(w, [vec![(0, 0.5), (1, 0.5)]]);
        assert_eq!(left, 2.0);
        let (w, left) = slabs(150, 2.0, 7.0).unwrap();
        assert_eq!(w.len(), 42);
        assert!((left - 6.0).abs() < 1e-9, "{left}");
    }

    #[test]
    fn thinner_slices_repeat_voxels() {
        let (w, left) = slabs(3, 2.0, 1.0).unwrap();
        assert_eq!(
            w,
            [0, 0, 1, 1, 2, 2].map(|j| vec![(j, 1.0)]),
            "no interpolation"
        );
        assert_eq!(left, 0.0);
    }

    #[test]
    fn an_impossible_thickness_is_refused() {
        assert!(
            slabs(3, 2.0, 6.5)
                .unwrap_err()
                .contains("more than the volume")
        );
        assert!(slabs(150, 2.0, 0.01).unwrap_err().contains("30000 slices"));
        assert!(slabs(3, 2.0, f64::NAN).is_err());
        assert!(slabs(3, 2.0, -2.0).is_err());
        // All of the volume in one slice is fine.
        assert_eq!(slabs(3, 2.0, 6.0).unwrap().0.len(), 1);
    }

    #[test]
    fn the_default_layout_is_a_transverse_image_seen_from_the_feet() {
        // X to the left, Y to the head, Z to the back; slices along Y.
        let cfg = default_layout();
        let s = slice(&labelled([4, 3, 5]), &cfg, 0.0).unwrap();
        assert_eq!((s.cols, s.rows, s.count), (4, 5, 3));
        assert_eq!(s.orientation, [1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        assert_eq!((s.thickness_mm, s.pixel_mm, s.leftover_mm), (2.0, 2.0, 0.0));
        for k in 0..3 {
            for r in 0..5 {
                for c in 0..4 {
                    // Columns are x, rows are z (the front, z = 0, on top),
                    // slices are y.
                    let expected = (100 * c + 10 * k + r) as f32;
                    assert_eq!(s.data[(k * 5 + r) * 4 + c], expected, "{k} {r} {c}");
                }
            }
        }
        // First pixel: x = 0 and z = 0, both 3 mm on the negative side;
        // slices from y = -3 mm upwards.
        assert_eq!(
            s.positions,
            [[-3.0, -3.0, -3.0], [-3.0, -3.0, -1.0], [-3.0, -3.0, 1.0]]
        );
    }

    #[test]
    fn a_grid_with_z_to_the_front_is_turned_to_the_same_view() {
        // The IEC patient system: the front is the highest z, and still on top.
        let mut cfg = default_layout();
        cfg.patient_axes = [Direction::L, Direction::S, Direction::A];
        let s = slice(&labelled([4, 3, 5]), &cfg, 0.0).unwrap();
        assert_eq!(s.orientation, [1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        assert_eq!(s.data[0], 4.0);
        assert_eq!(s.data[4 * 4], 0.0);
        // z = 4 is 5 mm to the front, which is -5 in DICOM.
        assert_eq!(s.positions[0], [-3.0, -5.0, -3.0]);
    }

    #[test]
    fn every_pixel_is_where_its_voxel_is_for_every_orientation() {
        use Direction::*;
        let vol = labelled([4, 3, 5]);
        let mut cfg = default_layout();
        let mut checked = 0;
        for lr in [L, R] {
            for ap in [A, P] {
                for si in [S, I] {
                    for order in [
                        [0, 1, 2],
                        [0, 2, 1],
                        [1, 0, 2],
                        [1, 2, 0],
                        [2, 0, 1],
                        [2, 1, 0],
                    ] {
                        let on = [lr, ap, si];
                        cfg.patient_axes = order.map(|i| on[i]);
                        for axis in [Axis::X, Axis::Y, Axis::Z] {
                            cfg.slice_axis = axis;
                            check_geometry(&vol, &cfg);
                            checked += 1;
                        }
                    }
                }
            }
        }
        assert_eq!(checked, 48 * 3);
    }

    /// The patient position DICOM gives a pixel - Image Position plus rows
    /// and columns along Image Orientation - has to be the position of the
    /// voxel the pixel value came from, computed from the grid alone.
    fn check_geometry(vol: &Volume, cfg: &Layout) {
        let what = format!("{:?} slices along {:?}", cfg.patient_axes, cfg.slice_axis);
        let s = slice(vol, cfg, 0.0).unwrap();
        let dirs = cfg.patient_axes.map(|d| d.vector());
        let (across, down) = (&s.orientation[..3], &s.orientation[3..]);

        // The conventional view of each plane.
        match cfg.patient_axes[cfg.slice_axis.index()].patient_axis() {
            2 => assert_eq!(s.orientation, [1.0, 0.0, 0.0, 0.0, 1.0, 0.0], "{what}"),
            1 => assert_eq!(s.orientation, [1.0, 0.0, 0.0, 0.0, 0.0, -1.0], "{what}"),
            _ => assert_eq!(s.orientation, [0.0, 1.0, 0.0, 0.0, 0.0, -1.0], "{what}"),
        }
        assert_eq!(s.count * s.rows * s.cols, vol.data.len(), "{what}");

        let mut seen = vec![false; vol.data.len()];
        for k in 0..s.count {
            for r in 0..s.rows {
                for c in 0..s.cols {
                    let label = s.data[(k * s.rows + r) * s.cols + c] as usize;
                    let voxel = [label / 100, label / 10 % 10, label % 10];
                    let n = (voxel[0] * vol.dims[1] + voxel[1]) * vol.dims[2] + voxel[2];
                    assert!(!seen[n], "{what}: voxel {voxel:?} twice");
                    seen[n] = true;
                    for i in 0..3 {
                        let dicom = s.positions[k][i]
                            + c as f64 * s.pixel_mm * across[i]
                            + r as f64 * s.pixel_mm * down[i];
                        let grid: f64 = (0..3)
                            .map(|a| {
                                dirs[a][i]
                                    * (vol.edge_mm[a] + (voxel[a] as f64 + 0.5) * vol.voxel_mm)
                            })
                            .sum();
                        assert!(
                            (dicom - grid).abs() < 1e-9,
                            "{what}: voxel {voxel:?} at slice {k} row {r} column {c}: \
                             {dicom} != {grid} on patient axis {i}"
                        );
                    }
                }
            }
        }
        assert!(seen.iter().all(|s| *s), "{what}");
    }

    #[test]
    fn slices_can_be_cut_along_any_axis_and_averaged() {
        let mut cfg = default_layout();
        cfg.slice_axis = Axis::Z;
        // Slices along Z (front-back): a coronal view, x across, y up.
        let s = slice(&labelled([4, 3, 5]), &cfg, 4.0).unwrap();
        assert_eq!((s.cols, s.rows, s.count), (4, 3, 2));
        assert_eq!(s.orientation, [1.0, 0.0, 0.0, 0.0, 0.0, -1.0]);
        assert_eq!(s.leftover_mm, 2.0);
        // z = 0 and 1 averaged: 0.5; the top row is the head, y = 2.
        assert_eq!(s.data[0], 20.5);
        assert_eq!(s.data[(3 + 2) * 4 + 3], 302.5);
        // Middle of the slice: -4 + 2 mm along Z, which points to the back.
        assert_eq!(s.positions[0], [-3.0, -2.0, 1.0]);
        assert_eq!(s.positions[1], [-3.0, 2.0, 1.0]);
    }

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

    #[test]
    fn the_curve_is_read_backwards_between_and_beyond_its_points() {
        let curve = HuCurve::new(&[[-1000.0, 0.0], [0.0, 1.0], [1000.0, 1.5]]).unwrap();
        let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
        for (rsp, hu) in [(0.0, -1000.0), (0.5, -500.0), (1.0, 0.0), (1.25, 500.0)] {
            assert!(close(curve.hu(rsp), hu), "RSP {rsp}: {}", curve.hu(rsp));
            assert!(close(curve.rsp(hu), rsp), "HU {hu}: {}", curve.rsp(hu));
        }
        // Beyond the ends along the first and the last segment.
        assert!(close(curve.hu(-0.1), -1100.0));
        assert!(close(curve.hu(2.0), 2000.0));
        assert!(close(curve.rsp(3000.0), 2.5));
    }

    #[test]
    fn a_planning_system_with_the_same_curve_reads_the_rsp_back() {
        // The curve of the TOPAS Schneider conversion (the default).
        let curve = HuCurve::new(&[
            [-1000.0, 0.0101],
            [-120.0, 0.8836],
            [40.0, 1.0444],
            [2000.0, 2.0369],
            [2995.0, 2.5713],
        ])
        .unwrap();
        assert!(curve.hu(1.0).abs() < 5.0, "water {}", curve.hu(1.0));
        // Stored as whole HU, the RSP comes back to within half an HU of the
        // steepest segment (0.1608 RSP over 160 HU).
        for i in 0..=3000 {
            let rsp = f64::from(i) * 0.001;
            let back = curve.rsp(curve.hu(rsp).round());
            assert!((back - rsp).abs() <= 0.000503, "RSP {rsp}: {back}");
        }
    }

    #[test]
    fn a_curve_that_does_not_rise_in_both_columns_is_refused() {
        for (points, expected) in [
            (vec![[0.0, 1.0]], "at least two points"),
            (vec![[0.0, 1.0], [0.0, 1.1]], "must rise"),
            (vec![[0.0, 1.0], [100.0, 1.0]], "must rise"),
            (vec![[0.0, 1.0], [-100.0, 1.1]], "must rise"),
            (vec![[-1000.0, -0.1], [0.0, 1.0]], "negative RSP"),
            (vec![[0.0, f64::NAN], [100.0, 1.0]], "not two numbers"),
        ] {
            let err = HuCurve::new(&points).unwrap_err();
            assert!(err.contains(expected), "{points:?}: {err}");
        }
    }
}
