//! The single-event input: one row per proton, as written by the WEPLator
//! (`WEPLator.root`, TNtuple `E0:Xmu:Ymu:Xmd:Ymd:wepl:wepl_e:chi2:t`).
//!
//! * `E0` — beam energy (MeV),
//! * `Xmu`, `Ymu`, `Xmd`, `Ymd` — fibre indices hit in the upstream (u) and
//!   downstream (d) trackers (0 .. 767, half-fibre steps),
//! * `wepl` — water-equivalent path length (cm), `wepl_e` an alternative
//!   estimate that the reconstruction does not use,
//! * `chi2` — quality of the residual-range fit,
//! * `t` — projection index / time (converted to the gantry angle).

use crate::table::Table;
use serde::Deserialize;
use std::path::Path;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventColumns {
    pub e0: String,
    pub xmu: String,
    pub ymu: String,
    pub xmd: String,
    pub ymd: String,
    pub wepl: String,
    pub chi2: String,
    pub t: String,
}

#[derive(Debug, Clone, Default)]
pub struct Events {
    pub e0: Vec<f32>,
    pub xmu: Vec<f32>,
    pub ymu: Vec<f32>,
    pub xmd: Vec<f32>,
    pub ymd: Vec<f32>,
    pub wepl: Vec<f32>,
    pub chi2: Vec<f32>,
    pub t: Vec<f32>,
}

impl Events {
    pub fn len(&self) -> usize {
        self.e0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.e0.is_empty()
    }

    pub fn load(path: &Path, cols: &EventColumns) -> Result<Events, String> {
        let t = Table::read(path)?;
        Events::from_table(&t, cols).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn from_table(t: &Table, cols: &EventColumns) -> Result<Events, String> {
        Ok(Events {
            e0: t.column(&cols.e0)?,
            xmu: t.column(&cols.xmu)?,
            ymu: t.column(&cols.ymu)?,
            xmd: t.column(&cols.xmd)?,
            ymd: t.column(&cols.ymd)?,
            wepl: t.column(&cols.wepl)?,
            chi2: t.column(&cols.chi2)?,
            t: t.column(&cols.t)?,
        })
    }

    pub fn to_table(&self) -> Table {
        let mut t = Table::new(&["E0", "Xmu", "Ymu", "Xmd", "Ymd", "wepl", "chi2", "t"]);
        for i in 0..self.len() {
            t.push_row(&[
                self.e0[i],
                self.xmu[i],
                self.ymu[i],
                self.xmd[i],
                self.ymd[i],
                self.wepl[i],
                self.chi2[i],
                self.t[i],
            ]);
        }
        t
    }
}
