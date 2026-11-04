//! `Filter`: the selected events of every angle bin with their entry and
//! exit points, the input of the MLP step calculation (`FilteredData.root`:
//! `E0:x0:y0:z0:x2:y2:z2:xd:yd:wepl:Angle`).

use crate::config::Context;
use crate::table::Table;
use crate::trace::{Track, by_bin, select};
use std::path::Path;

pub const COLUMNS: [&str; 11] = [
    "E0", "x0", "y0", "z0", "x2", "y2", "z2", "xd", "yd", "wepl", "Angle",
];

#[derive(Debug, Clone, Default, PartialEq)]
pub struct FilteredEvents {
    pub e0: Vec<f32>,
    pub x0: Vec<f32>,
    pub y0: Vec<f32>,
    pub z0: Vec<f32>,
    pub x2: Vec<f32>,
    pub y2: Vec<f32>,
    pub z2: Vec<f32>,
    pub xd: Vec<f32>,
    pub yd: Vec<f32>,
    pub wepl: Vec<f32>,
    pub angle: Vec<f32>,
}

impl FilteredEvents {
    pub fn len(&self) -> usize {
        self.e0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.e0.is_empty()
    }

    fn push(&mut self, ctx: &Context, t: &Track) {
        self.e0.push(t.e0);
        match t.path {
            Some([x0, y0, z0, x2, y2, z2]) => {
                self.x0.push(x0);
                self.y0.push(y0);
                self.z0.push(z0);
                self.x2.push(x2);
                self.y2.push(y2);
                self.z2.push(z2);
            }
            None => {
                // no entry: the upstream hit at the tracker, no exit
                self.x0.push(t.xu);
                self.y0.push(t.yu);
                self.z0.push(ctx.geometry.upstream_tracker_z_cm as f32);
                self.x2.push(0.0);
                self.y2.push(0.0);
                self.z2.push(0.0);
            }
        }
        self.xd.push(t.xd);
        self.yd.push(t.yd);
        self.wepl.push(t.wepl);
        self.angle.push(t.angle);
    }

    pub fn to_table(&self) -> Table {
        let mut t = Table::new(&COLUMNS);
        for i in 0..self.len() {
            t.push_row(&[
                self.e0[i],
                self.x0[i],
                self.y0[i],
                self.z0[i],
                self.x2[i],
                self.y2[i],
                self.z2[i],
                self.xd[i],
                self.yd[i],
                self.wepl[i],
                self.angle[i],
            ]);
        }
        t
    }

    pub fn from_table(t: &Table) -> Result<FilteredEvents, String> {
        Ok(FilteredEvents {
            e0: t.column("E0")?,
            x0: t.column("x0")?,
            y0: t.column("y0")?,
            z0: t.column("z0")?,
            x2: t.column("x2")?,
            y2: t.column("y2")?,
            z2: t.column("z2")?,
            xd: t.column("xd")?,
            yd: t.column("yd")?,
            wepl: t.column("wepl")?,
            angle: t.column("Angle")?,
        })
    }

    pub fn write(&self, path: &Path) -> Result<(), String> {
        self.to_table().write_binary(path)
    }

    pub fn read(path: &Path) -> Result<FilteredEvents, String> {
        FilteredEvents::from_table(&Table::read(path)?)
            .map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// Apply the selection per angle bin on the cut grid of the field size;
/// the result is ordered by angle bin.
pub fn filter(ctx: &Context, tracks: &[Track]) -> (FilteredEvents, Vec<usize>) {
    let f = &ctx.cfg.filter;
    let cps = ctx.cfg.selection.cut_pixel_size_cm;
    let cut_bins_x = (f.field_size_x_cm / cps).ceil() as usize;
    let cut_bins_y = (f.field_size_y_cm / cps).ceil() as usize;
    let bins = by_bin(tracks, ctx.cfg.angles.n_bins());
    let mut out = FilteredEvents::default();
    let mut counts = Vec::with_capacity(bins.len());
    for members in &bins {
        let kept = select(ctx, tracks, members, cut_bins_x, cut_bins_y);
        counts.push(kept.len());
        for i in kept {
            out.push(ctx, &tracks[i]);
        }
    }
    (out, counts)
}
