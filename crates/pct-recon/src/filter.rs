//! The first step, `Filter.C`: from the entries of the ROOT file to the
//! particles the reconstruction uses, with the entry and exit points of
//! the slab each one crossed.
//!
//! The file is read in blocks, each a job of its own ([`rds_pct_core::parallel`]):
//! read and unpack the columns, drop what the plain cuts drop, trace the
//! rest to the plane of the rotation axis. Then every projection (angle
//! bin) goes through the statistical cuts on its own. The result is the
//! content of `FilteredData.root`, in its order: projection after
//! projection, and the particles of each in the order of the file.

use crate::config::Config;
use rds_pct_core::cuts::{self, Particles};
use rds_pct_core::parallel;
use rds_pct_core::physics::{self, Crossing, Path};
use rds_pct_core::rootfile::{Column, RootFile, Tree};
use rds_pct_core::tracker::Dither;
use std::fs::File;
use std::path::PathBuf;

/// Entries per job: a few dozen baskets of a file written by ROOT.
const BLOCK: u64 = 1 << 17;

/// The particles that were traced, one entry per particle in each vector,
/// in single precision as `FilteredData.root` keeps them.
#[derive(Debug, Default)]
pub struct Filtered {
    /// Beam energy, MeV, as it is in the file.
    pub energy: Vec<f32>,
    /// WEPL, cm (less the fibres' WET for simulated data).
    pub wepl: Vec<f32>,
    /// Angle of the object, degrees.
    pub angle: Vec<f32>,
    /// Entry and exit point of the slab. For a particle without an object
    /// to speak of (a tiny WEPL), the entry point is its upstream hit at the
    /// z of the upstream tracker and the exit point is 0, as in `Filter.C`.
    pub x0: Vec<f32>,
    pub y0: Vec<f32>,
    pub z0: Vec<f32>,
    pub x2: Vec<f32>,
    pub y2: Vec<f32>,
    pub z2: Vec<f32>,
    /// Downstream hit.
    pub xd: Vec<f32>,
    pub yd: Vec<f32>,
    /// The particles that passed the cuts, as indices into the vectors
    /// above, in the order of `FilteredData.root`.
    pub order: Vec<u32>,
}

/// What the cuts look at besides what is kept: deflection, the most
/// likely position at the rotation axis, and the angle bin.
#[derive(Debug, Default)]
struct CutColumns {
    scatter_x: Vec<f32>,
    scatter_y: Vec<f32>,
    x: Vec<f32>,
    y: Vec<f32>,
    bin: Vec<u16>,
}

/// What happened to the entries of the files, for the report.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Counts {
    pub read: u64,
    /// chi2 above the limit, or not a number.
    pub chi2: u64,
    /// At an angle no bin covers (a step that does not divide 360).
    pub angle: u64,
    /// WEPL outside `cuts.wepl_range_cm`.
    pub wepl_range: u64,
    /// Both hits further from the middle than half the field in y.
    pub field_y: u64,
    /// WEPL not below the range of the particle.
    pub beyond_range: u64,
    /// A hit, the WEPL or the traced position is not a finite number.
    pub not_finite: u64,
    /// Traced to a point at the rotation axis outside the field.
    pub outside: u64,
    /// Traced: the particles the cuts look at.
    pub traced: u64,
    /// Passed the cuts.
    pub kept: u64,
}

impl Counts {
    fn add(&mut self, o: &Counts) {
        self.read += o.read;
        self.chi2 += o.chi2;
        self.angle += o.angle;
        self.wepl_range += o.wepl_range;
        self.field_y += o.field_y;
        self.beyond_range += o.beyond_range;
        self.not_finite += o.not_finite;
        self.outside += o.outside;
        self.traced += o.traced;
    }
}

/// One projection, for the report.
#[derive(Debug, Clone, Copy)]
pub struct Projection {
    pub bin: u16,
    pub traced: usize,
    pub kept: usize,
    /// Beam energies told apart (0 without energy layers).
    pub energies: usize,
}

/// One input file: its path and the description of its ntuple.
pub struct Input {
    pub path: PathBuf,
    pub tree: Tree,
}

impl Input {
    /// Open the file and check that the ntuple has the columns that will
    /// be read - before any work is done on a file that lacks one.
    pub fn open(path: &std::path::Path, cfg: &Config) -> Result<Input, String> {
        let mut file = RootFile::open(path)?;
        let tree = file.tree(&cfg.input.ntuple)?;
        for name in column_names(cfg) {
            tree.branch(name)?;
        }
        Ok(Input {
            path: path.to_path_buf(),
            tree,
        })
    }
}

/// The columns that are read, in the order [`Tracer::trace_block`] takes them.
fn column_names(cfg: &Config) -> [&str; 8] {
    let i = &cfg.input;
    [
        &i.energy_column,
        &i.upstream_x_column,
        &i.upstream_y_column,
        &i.downstream_x_column,
        &i.downstream_y_column,
        &i.wepl_column,
        &i.chi2_column,
        &i.time_column,
    ]
}

/// The traced particles of one block of entries.
#[derive(Default)]
struct Part {
    kept: Filtered,
    cut: CutColumns,
    counts: Counts,
}

/// Everything a block needs that does not change from block to block.
struct Tracer<'a> {
    cfg: &'a Config,
    setup: physics::Setup,
    grid: cuts::CutGrid,
}

impl Tracer<'_> {
    /// Trace the entries `start..start + columns[0].len()` of input
    /// `input`, whose columns are in `columns` (see [`column_names`]).
    fn trace_block(&self, input: usize, start: u64, columns: &[Vec<f32>]) -> Result<Part, String> {
        let cfg = self.cfg;
        let [energy, xmu, ymu, xmd, ymd, wepl, chi2, time] = columns else {
            unreachable!("eight columns are always read");
        };
        let turn = cfg.angles.turn();
        let half_field_y = 0.5 * cfg.filter.field_size_cm[1];
        let s = &self.setup;
        let mut p = Part::default();
        p.counts.read = energy.len() as u64;
        let n = &mut p.counts;

        for k in 0..energy.len() {
            if !cfg.cuts.chi2_passes(f64::from(chi2[k])) {
                n.chi2 += 1;
                continue;
            }
            let angle = turn.angle(f64::from(time[k]));
            let Some(bin) = turn.bin(angle) else {
                n.angle += 1;
                continue;
            };
            let mut w = f64::from(wepl[k]);
            if !w.is_finite() {
                n.not_finite += 1;
                continue;
            }
            if cfg.filter.simulation {
                // The simulated WEPL includes the tracker fibres.
                w -= cfg.filter.fiber_wet_cm;
            }
            if !cfg.cuts.wepl_passes(w) {
                n.wepl_range += 1;
                continue;
            }

            // Range left when the particle reaches the object. An energy
            // the table does not have is not something to guess around:
            // the file is not what this configuration expects.
            let e0 = f64::from(energy[k]);
            let Some(range) = physics::range_of(e0).filter(|_| e0 > 0.0) else {
                return Err(format!(
                    "entry {}: the energy ({}) is {e0} MeV, outside the range table \
                     (above 0, up to {} MeV)",
                    start + k as u64,
                    cfg.input.energy_column,
                    physics::MAX_ENERGY_MEV
                ));
            };
            let range_in = range - cfg.beam.upstream_range_loss_cm;

            let channels = [xmu[k], ymu[k], xmd[k], ymd[k]].map(f64::from);
            let mut dither = cfg
                .filter
                .dither
                .then(|| Dither::new(cfg.filter.dither_seed, input, start + k as u64));
            let hits = cfg.tracker.hits(channels, dither.as_mut());
            if hits.yu.abs() > half_field_y && hits.yd.abs() > half_field_y {
                n.field_y += 1;
                continue;
            }

            let (entry, exit, at_axis) = match physics::crossing(s, &hits, range_in, w) {
                Ok(Crossing::Straight) => {
                    let (x, y) = physics::straight_at(s, &hits, s.plane);
                    (
                        [hits.xu, hits.yu, cfg.tracker.upstream_z_cm],
                        [0.0; 3],
                        Path::At(x, y),
                    )
                }
                Ok(Crossing::Slab(slab)) => (
                    [slab.x0, slab.y0, slab.z0],
                    [slab.x2, slab.y2, slab.z2],
                    physics::slab_position(s, &hits, &slab, range_in, w),
                ),
                Err(path) => ([0.0; 3], [0.0; 3], path),
            };
            let (x, y) = match at_axis {
                Path::At(x, y) => (x as f32, y as f32),
                Path::BeyondRange => {
                    n.beyond_range += 1;
                    continue;
                }
                Path::NotFinite => {
                    n.not_finite += 1;
                    continue;
                }
            };
            if !(x.is_finite() && y.is_finite()) {
                n.not_finite += 1;
                continue;
            }
            // The stored, single-precision position decides, as the cuts
            // see it.
            if !self.grid.covers(x, y) {
                n.outside += 1;
                continue;
            }
            n.traced += 1;
            let f = &mut p.kept;
            f.energy.push(energy[k]);
            f.wepl.push(w as f32);
            f.angle.push(angle as f32);
            f.x0.push(entry[0] as f32);
            f.y0.push(entry[1] as f32);
            f.z0.push(entry[2] as f32);
            f.x2.push(exit[0] as f32);
            f.y2.push(exit[1] as f32);
            f.z2.push(exit[2] as f32);
            f.xd.push(hits.xd as f32);
            f.yd.push(hits.yd as f32);
            let c = &mut p.cut;
            c.scatter_x.push((hits.xd - hits.xu) as f32);
            c.scatter_y.push((hits.yd - hits.yu) as f32);
            c.x.push(x);
            c.y.push(y);
            c.bin.push(bin);
        }
        Ok(p)
    }
}

/// Read every input, trace its particles and cut every projection.
pub fn filter(
    inputs: &[Input],
    cfg: &Config,
    threads: usize,
) -> Result<(Filtered, Counts, Vec<Projection>), String> {
    filter_in_blocks(inputs, cfg, threads, BLOCK)
}

/// [`filter`] with jobs of `block` entries. The result does not depend on
/// the block or on the number of threads.
fn filter_in_blocks(
    inputs: &[Input],
    cfg: &Config,
    threads: usize,
    block: u64,
) -> Result<(Filtered, Counts, Vec<Projection>), String> {
    let tracer = Tracer {
        cfg,
        setup: cfg.setup(),
        grid: cfg.cut_grid(),
    };
    let names = column_names(cfg);

    // Job number -> input and block: `first_job[i]` is the first job of
    // input i.
    let mut first_job = Vec::with_capacity(inputs.len() + 1);
    let mut jobs = 0u64;
    for input in inputs {
        first_job.push(jobs);
        jobs = jobs
            .checked_add(input.tree.entries.div_ceil(block))
            .ok_or("the inputs claim more entries than can be counted")?;
    }
    first_job.push(jobs);
    let jobs = usize::try_from(jobs).map_err(|_| "too many entries for this computer")?;

    let parts = parallel::run(
        jobs,
        threads,
        // Each thread opens the files it works on, once.
        || -> Vec<Option<RootFile<File>>> { inputs.iter().map(|_| None).collect() },
        |files, job| {
            let i = first_job.partition_point(|first| *first <= job as u64) - 1;
            let input = &inputs[i];
            let in_file = |e: String| format!("{}: {e}", input.path.display());
            let start = (job as u64 - first_job[i]) * block;
            let len = (input.tree.entries - start).min(block) as usize;
            let file = match &mut files[i] {
                Some(file) => file,
                slot => slot.insert(RootFile::open(&input.path).map_err(in_file)?),
            };
            let mut columns = Vec::with_capacity(names.len());
            for name in names {
                let mut values = vec![0.0f32; len];
                Column::new(input.tree.branch(name).map_err(in_file)?)
                    .read(file, start, &mut values)
                    .map_err(in_file)?;
                columns.push(values);
            }
            tracer.trace_block(i, start, &columns).map_err(in_file)
        },
    )?;

    // The cuts and the blocks refer to particles by 32-bit numbers.
    let total: usize = parts.iter().map(|p| p.kept.energy.len()).sum();
    if total >= u32::MAX as usize {
        return Err(format!(
            "{total} particles are more than this tool handles in one run"
        ));
    }
    // A scan can hold hundreds of millions of particles: the blocks are
    // moved into lists that have their final size from the start, and each
    // is freed as soon as it is in.
    let mut f = Filtered::default();
    let mut c = CutColumns::default();
    for v in [
        &mut f.energy,
        &mut f.wepl,
        &mut f.angle,
        &mut f.x0,
        &mut f.y0,
        &mut f.z0,
        &mut f.x2,
        &mut f.y2,
        &mut f.z2,
        &mut f.xd,
        &mut f.yd,
        &mut c.scatter_x,
        &mut c.scatter_y,
        &mut c.x,
        &mut c.y,
    ] {
        v.reserve_exact(total);
    }
    c.bin.reserve_exact(total);
    let mut counts = Counts::default();
    for mut p in parts {
        let k = &mut p.kept;
        f.energy.append(&mut k.energy);
        f.wepl.append(&mut k.wepl);
        f.angle.append(&mut k.angle);
        f.x0.append(&mut k.x0);
        f.y0.append(&mut k.y0);
        f.z0.append(&mut k.z0);
        f.x2.append(&mut k.x2);
        f.y2.append(&mut k.y2);
        f.z2.append(&mut k.z2);
        f.xd.append(&mut k.xd);
        f.yd.append(&mut k.yd);
        c.scatter_x.append(&mut p.cut.scatter_x);
        c.scatter_y.append(&mut p.cut.scatter_y);
        c.x.append(&mut p.cut.x);
        c.y.append(&mut p.cut.y);
        c.bin.append(&mut p.cut.bin);
        counts.add(&p.counts);
    }

    let (order, projections) = select(&f, &c, cfg, threads)?;
    counts.kept = order.len() as u64;
    f.order = order;
    Ok((f, counts, projections))
}

/// The particles of each angle bin that has any, in the order of the
/// file, bins in ascending order.
fn by_bin(bins: &[u16], count: usize) -> Vec<(u16, Vec<u32>)> {
    let mut n = vec![0usize; count];
    for &b in bins {
        n[b as usize] += 1;
    }
    let mut slot = vec![usize::MAX; count];
    let mut groups = Vec::new();
    for (b, n) in n.iter().enumerate().filter(|(_, n)| **n > 0) {
        slot[b] = groups.len();
        groups.push((b as u16, Vec::with_capacity(*n)));
    }
    for (i, &b) in bins.iter().enumerate() {
        groups[slot[b as usize]].1.push(i as u32);
    }
    groups
}

/// The cuts, projection by projection: the order of `FilteredData.root`.
fn select(
    f: &Filtered,
    c: &CutColumns,
    cfg: &Config,
    threads: usize,
) -> Result<(Vec<u32>, Vec<Projection>), String> {
    let particles = Particles {
        energy: &f.energy,
        scatter_x: &c.scatter_x,
        scatter_y: &c.scatter_y,
        x: &c.x,
        y: &c.y,
        wepl: &f.wepl,
    };
    let grid = cfg.cut_grid();
    let groups = by_bin(&c.bin, cfg.angles.turn().bins());
    // Projections side by side, and the threads that are left over inside
    // each: the cuts of one projection do not depend on any other.
    let n = groups.len();
    let (outer, inner) = if n > 1 {
        (threads.min(n), (threads / n).max(1))
    } else {
        (1, threads)
    };
    let selected = parallel::run(
        n,
        outer,
        || (),
        |(), k| {
            let (bin, subset) = &groups[k];
            let (kept, energies) = cuts::select(&particles, subset, &grid, &cfg.cuts, inner)?;
            Ok::<_, String>((
                kept,
                Projection {
                    bin: *bin,
                    traced: subset.len(),
                    kept: 0,
                    energies,
                },
            ))
        },
    )?;
    let mut order = Vec::with_capacity(selected.iter().map(|(k, _)| k.len()).sum());
    let mut projections = Vec::with_capacity(n);
    for (kept, mut p) in selected {
        p.kept = kept.len();
        order.extend_from_slice(&kept);
        projections.push(p);
    }
    Ok((order, projections))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tracer(cfg: &Config) -> Tracer<'_> {
        Tracer {
            cfg,
            setup: cfg.setup(),
            grid: cfg.cut_grid(),
        }
    }

    /// Columns of `rows`: energy, Xmu, Ymu, Xmd, Ymd, wepl, chi2, t.
    fn columns(rows: &[[f32; 8]]) -> Vec<Vec<f32>> {
        (0..8)
            .map(|c| rows.iter().map(|r| r[c]).collect())
            .collect()
    }

    /// A particle through the middle of both trackers, 5 cm of WEPL.
    const CENTRE: [f32; 8] = [200.0, 383.5, 383.5, 383.5, 383.5, 5.0, 0.0, 0.0];

    #[test]
    fn a_particle_through_the_middle_crosses_a_slab_around_the_axis() {
        let cfg = Config::default_config();
        let p = tracer(&cfg).trace_block(0, 0, &columns(&[CENTRE])).unwrap();
        assert_eq!(p.counts.traced, 1);
        let f = &p.kept;
        assert!((f.z0[0] + 2.5).abs() < 1e-6 && (f.z2[0] - 2.5).abs() < 1e-6);
        assert!(f.x0[0].abs() < 1e-6 && f.x2[0].abs() < 1e-6);
        assert!(p.cut.x[0].abs() < 1e-6 && p.cut.y[0].abs() < 1e-6);
        assert_eq!((f.wepl[0], f.angle[0], p.cut.bin[0]), (5.0, 0.0, 0));
    }

    #[test]
    fn the_time_gives_angle_and_bin() {
        let mut cfg = Config::default_config();
        cfg.angles.deg_per_time = 10.0;
        let mut row = CENTRE;
        row[7] = 4.0;
        let p = tracer(&cfg).trace_block(0, 0, &columns(&[row])).unwrap();
        assert_eq!((p.kept.angle[0], p.cut.bin[0]), (40.0, 4));
    }

    #[test]
    fn simulated_data_loses_the_fibres() {
        let mut cfg = Config::default_config();
        cfg.filter.simulation = true;
        let p = tracer(&cfg).trace_block(0, 0, &columns(&[CENTRE])).unwrap();
        assert_eq!(p.kept.wepl[0], 4.5);
    }

    #[test]
    fn a_particle_without_an_object_keeps_its_hit_as_entry_point() {
        let cfg = Config::default_config();
        let mut row = CENTRE;
        row[5] = 0.05;
        row[3] = 393.5; // 10 channels = 0.505 cm further in x downstream
        let p = tracer(&cfg).trace_block(0, 0, &columns(&[row])).unwrap();
        let f = &p.kept;
        assert_eq!((f.z0[0], f.x2[0], f.y2[0], f.z2[0]), (-29.0, 0.0, 0.0, 0.0));
        // Halfway between the trackers, half the deflection.
        assert!((p.cut.x[0] - 0.2525).abs() < 0.01, "{}", p.cut.x[0]);
    }

    #[test]
    fn what_the_plain_cuts_drop_is_counted() {
        let cfg = Config::default_config(); // field 12 x 12 cm
        let mut bad_chi2 = CENTRE;
        bad_chi2[6] = 11.0;
        let mut high = CENTRE; // y of 7 cm in both trackers
        high[2] = 383.5 + 7.0 / 0.0505;
        high[4] = high[2];
        let mut wide = CENTRE; // x of 7 cm: outside the field at the axis
        wide[1] = 383.5 + 7.0 / 0.0505;
        wide[3] = wide[1];
        let mut stops = CENTRE;
        stops[5] = 30.0;
        let p = tracer(&cfg)
            .trace_block(0, 0, &columns(&[bad_chi2, high, wide, stops, CENTRE]))
            .unwrap();
        let n = p.counts;
        assert_eq!(
            (
                n.read,
                n.chi2,
                n.field_y,
                n.outside,
                n.beyond_range,
                n.traced
            ),
            (5, 1, 1, 1, 1, 1)
        );
    }

    #[test]
    fn projections_are_kept_in_order_and_cut_on_their_own() {
        let mut cfg = Config::default_config();
        cfg.angles.deg_per_time = 10.0;
        cfg.cuts.cell_size_cm = 1.0;
        // Two projections, interleaved in the file; in each, 40 particles
        // of 5 cm and one of 9 cm in the same cell.
        let mut rows = Vec::new();
        for k in 0..82 {
            let mut r = CENTRE;
            r[7] = (k % 2) as f32;
            r[5] = if k >= 80 {
                9.0
            } else {
                5.0 + 0.01 * (k / 2) as f32
            };
            rows.push(r);
        }
        let p = tracer(&cfg).trace_block(0, 0, &columns(&rows)).unwrap();
        let (order, projections) = select(&p.kept, &p.cut, &cfg, 2).unwrap();
        assert_eq!(projections.len(), 2);
        assert_eq!((projections[0].traced, projections[0].kept), (41, 40));
        // Projection 0 first, in the order of the file; the outliers 80
        // and 81 are cut.
        let first: Vec<u32> = (0..40).map(|k| 2 * k).collect();
        assert_eq!(&order[..40], &first[..]);
        assert!(order[40..].iter().all(|i| i % 2 == 1));
        assert!(!order.contains(&80) && !order.contains(&81));
    }
}
