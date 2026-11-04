//! Per-event tracking shared by `radiograph` and `filter`: fibre indices to
//! hit positions, angle bin, entry and exit points through the object and
//! the track position at the image plane.

use crate::config::Context;
use crate::entry_exit::{EntryExit, entry_exit};
use crate::events::Events;
use crate::rng::Rng;
use crate::scatter::mlp_plane;
use crate::tracker::Tracker;
use rayon::prelude::*;

/// One accepted event.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Track {
    /// Angle bin and angle (degrees, 0 .. 360).
    pub bin: u32,
    pub angle: f32,
    /// Beam energy as recorded (MeV).
    pub e0: f32,
    /// WEPL (cm), with the offset of the options applied.
    pub wepl: f32,
    /// Hit positions in the tracker planes (cm).
    pub xu: f32,
    pub yu: f32,
    pub xd: f32,
    pub yd: f32,
    /// Position at the image plane (cm).
    pub xi: f32,
    pub yi: f32,
    /// Entry and exit points `[x0, y0, z0, x2, y2, z2]`; None when the track
    /// did not enter the object.
    pub path: Option<[f32; 6]>,
}

#[derive(Debug, Clone, Copy)]
pub struct TraceOptions {
    /// z of the image plane (cm).
    pub plane: f64,
    /// Drop events with chi2 above this (0: no cut).
    pub chi2_cut: f64,
    /// Subtracted from every WEPL (cm).
    pub wepl_offset: f64,
    /// Drop events with both hits outside ±half of this (cm) vertically.
    pub field_size_y: Option<f64>,
}

const CHUNK: usize = 4096;

/// Trace all events in parallel; the result keeps the input order (minus
/// the rejected events). Dither is reproducible for a given seed whatever
/// the number of threads.
pub fn trace_events(
    ctx: &Context,
    tracker: &Tracker,
    ev: &Events,
    opt: &TraceOptions,
) -> Vec<Track> {
    let n = ev.len();
    let g = &ctx.geometry;
    let rt = &ctx.range;
    let angles = &ctx.cfg.angles;
    let hull = ctx.hull.as_ref();
    let seed = ctx.cfg.tracker.seed;
    let (xaxis, zaxis) = (angles.axis_x_cm, angles.axis_z_cm);

    let chunks: Vec<Vec<Track>> = (0..n.div_ceil(CHUNK))
        .into_par_iter()
        .map(|c| {
            let mut rng = Rng::new(seed ^ (c as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let mut out = Vec::with_capacity(CHUNK);
            for i in c * CHUNK..((c + 1) * CHUNK).min(n) {
                if opt.chi2_cut > 0.0 && ev.chi2[i] as f64 > opt.chi2_cut {
                    continue;
                }
                let Some([xu, yu, xd, yd]) =
                    tracker.hits(&mut rng, ev.xmu[i], ev.ymu[i], ev.xmd[i], ev.ymd[i])
                else {
                    continue;
                };
                if let Some(fy) = opt.field_size_y {
                    if yu.abs() > 0.5 * fy && yd.abs() > 0.5 * fy {
                        continue;
                    }
                }
                let wepl = ev.wepl[i] as f64 - opt.wepl_offset;
                let e0 = ctx.entry_energy(ev.e0[i] as f64);
                let angle = angles.angle_of(ev.t[i] as f64);
                let Some(bin) = angles.bin_of(angle) else {
                    continue;
                };
                let (sinth, costh) = angle.to_radians().sin_cos();
                let ee = entry_exit(
                    g, rt, hull, xu, yu, xd, yd, e0, wepl, xaxis, zaxis, sinth, costh,
                );
                let (xi, yi, path) = match ee {
                    EntryExit::NoEntry { x, y } => (x, y, None),
                    EntryExit::Path {
                        x0,
                        y0,
                        z0,
                        x2,
                        y2,
                        z2,
                    } => {
                        let (x, y) =
                            mlp_plane(g, rt, x0, y0, z0, x2, y2, z2, xd, yd, e0, wepl, opt.plane);
                        (
                            x,
                            y,
                            Some([
                                x0 as f32, y0 as f32, z0 as f32, x2 as f32, y2 as f32, z2 as f32,
                            ]),
                        )
                    }
                };
                out.push(Track {
                    bin: bin as u32,
                    angle: angle as f32,
                    e0: ev.e0[i],
                    wepl: wepl as f32,
                    xu: xu as f32,
                    yu: yu as f32,
                    xd: xd as f32,
                    yd: yd as f32,
                    xi: xi as f32,
                    yi: yi as f32,
                    path,
                });
            }
            out
        })
        .collect();
    chunks.into_iter().flatten().collect()
}

/// The tracks of each angle bin, as indices into `tracks`.
pub fn by_bin(tracks: &[Track], n_bins: usize) -> Vec<Vec<usize>> {
    let mut bins = vec![Vec::new(); n_bins];
    for (i, t) in tracks.iter().enumerate() {
        bins[t.bin as usize].push(i);
    }
    bins
}

/// Apply the configured event selection to the tracks of one bin; returns
/// the kept indices (into `tracks`).
pub fn select(
    ctx: &Context,
    tracks: &[Track],
    members: &[usize],
    n_bins_x: usize,
    n_bins_y: usize,
) -> Vec<usize> {
    use crate::cuts::{TrackSample, energy_layers, statistical_cuts};
    let sel = &ctx.cfg.selection;
    if members.is_empty() {
        return Vec::new();
    }
    let xs: Vec<f32> = members
        .iter()
        .map(|&i| tracks[i].xd - tracks[i].xu)
        .collect();
    let ys: Vec<f32> = members
        .iter()
        .map(|&i| tracks[i].yd - tracks[i].yu)
        .collect();
    let xi: Vec<f32> = members.iter().map(|&i| tracks[i].xi).collect();
    let yi: Vec<f32> = members.iter().map(|&i| tracks[i].yi).collect();
    let wpl: Vec<f32> = members.iter().map(|&i| tracks[i].wepl).collect();
    let sample = TrackSample {
        xs: &xs,
        ys: &ys,
        xi: &xi,
        yi: &yi,
        wpl: &wpl,
    };
    let kept: Vec<usize> = if sel.energy_layers {
        let en: Vec<f32> = members.iter().map(|&i| tracks[i].e0).collect();
        energy_layers(
            &ctx.range,
            &en,
            &sample,
            n_bins_x,
            n_bins_y,
            sel.cut_pixel_size_cm,
            sel.sigma_cut,
            sel.min_residual_range_cm,
            sel.max_residual_range_cm,
            sel.count_cut,
        )
    } else if sel.sigma_cut > 0.0 {
        statistical_cuts(
            &sample,
            n_bins_x,
            n_bins_y,
            sel.cut_pixel_size_cm,
            sel.sigma_cut,
        )
    } else {
        (0..members.len()).collect()
    };
    kept.into_iter().map(|k| members[k]).collect()
}
