//! From the entries of the ROOT file to particles with a place in the
//! image: the first half of `Radiograph_MLP.C`.
//!
//! The file is read in blocks. Each block is a job of its own - read and
//! unpack the columns, drop what the plain cuts drop, trace the rest to the
//! image plane - and the jobs run on all threads at once
//! ([`crate::parallel`]). Only the particles that land in the image are
//! kept, with six numbers each; a file is never in memory as a whole.

use crate::config::Config;
use crate::image::Grid;
use crate::parallel;
use crate::physics::{self, Hits, Path};
use pdp_core::rootfile::{Column, RootFile, Tree};
use std::fs::File;
use std::path::PathBuf;

/// Entries per job: a few dozen baskets of a file written by ROOT, small
/// enough to give every thread something to do on a short file.
const BLOCK: u64 = 1 << 17;

/// The particles of the image, one entry per particle in each vector.
/// Single precision, as the macro keeps them: the file has no more.
#[derive(Debug, Default)]
pub struct Events {
    /// Beam energy, MeV, as it is in the file.
    pub energy: Vec<f32>,
    /// Deflection: downstream minus upstream hit, x and y.
    pub scatter_x: Vec<f32>,
    pub scatter_y: Vec<f32>,
    /// Position in the image plane.
    pub x: Vec<f32>,
    pub y: Vec<f32>,
    pub wepl: Vec<f32>,
    /// Angle bin of the particle ([`crate::config::ProjectionsCfg::bin_of`]);
    /// 0 for all without projections.
    pub bin: Vec<u16>,
}

impl Events {
    pub fn len(&self) -> usize {
        self.x.len()
    }

    fn append(&mut self, other: &mut Events) {
        self.energy.append(&mut other.energy);
        self.scatter_x.append(&mut other.scatter_x);
        self.scatter_y.append(&mut other.scatter_y);
        self.x.append(&mut other.x);
        self.y.append(&mut other.y);
        self.wepl.append(&mut other.wepl);
        self.bin.append(&mut other.bin);
    }

    /// The particles of each angle bin that has any, in the order of the
    /// file, bins in ascending order. `bins` is the number of bins.
    pub fn by_bin(&self, bins: usize) -> Vec<(u16, Vec<u32>)> {
        let mut count = vec![0usize; bins];
        for &b in &self.bin {
            count[b as usize] += 1;
        }
        let mut slot = vec![usize::MAX; bins];
        let mut groups = Vec::new();
        for (b, n) in count.iter().enumerate().filter(|(_, n)| **n > 0) {
            slot[b] = groups.len();
            groups.push((b as u16, Vec::with_capacity(*n)));
        }
        for (i, &b) in self.bin.iter().enumerate() {
            groups[slot[b as usize]].1.push(i as u32);
        }
        groups
    }

    fn reserve(&mut self, n: usize) {
        self.energy.reserve_exact(n);
        self.scatter_x.reserve_exact(n);
        self.scatter_y.reserve_exact(n);
        self.x.reserve_exact(n);
        self.y.reserve_exact(n);
        self.wepl.reserve_exact(n);
        self.bin.reserve_exact(n);
    }
}

/// What happened to the entries of the files, for the report.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Counts {
    pub read: u64,
    /// chi2 above the limit, or not a number.
    pub chi2: u64,
    /// Not one of the selected projections.
    pub time: u64,
    /// At an angle no projection covers (a step that does not divide 360).
    pub angle: u64,
    /// WEPL outside `cuts.wepl_range_cm`.
    pub wepl_range: u64,
    /// WEPL not below the range of the particle.
    pub beyond_range: u64,
    /// A hit, the WEPL or the traced position is not a finite number.
    pub not_finite: u64,
    /// Traced to a point outside the image.
    pub outside: u64,
}

impl Counts {
    fn add(&mut self, o: &Counts) {
        self.read += o.read;
        self.chi2 += o.chi2;
        self.time += o.time;
        self.angle += o.angle;
        self.wepl_range += o.wepl_range;
        self.beyond_range += o.beyond_range;
        self.not_finite += o.not_finite;
        self.outside += o.outside;
    }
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

/// The columns that are read, in the order [`trace_block`] takes them.
/// The time column is last and only there when projections are selected
/// or made.
fn column_names(cfg: &Config) -> Vec<&str> {
    let i = &cfg.input;
    let mut names = vec![
        i.energy_column.as_str(),
        i.upstream_x_column.as_str(),
        i.upstream_y_column.as_str(),
        i.downstream_x_column.as_str(),
        i.downstream_y_column.as_str(),
        i.wepl_column.as_str(),
        i.chi2_column.as_str(),
    ];
    if !cfg.reconstruction.time.is_empty() || cfg.projections.enabled() {
        names.push(i.time_column.as_str());
    }
    names
}

/// Uniform numbers in [0, 1) for the dither of one particle: SplitMix64
/// started from the seed, the file and the entry. Which thread traces the
/// particle, and in what order, does not enter.
struct Dither(u64);

impl Dither {
    fn new(seed: u64, input: usize, entry: u64) -> Dither {
        let mut d = Dither(seed ^ (input as u64).wrapping_mul(0xD6E8_FEB8_6659_FD93));
        d.0 = d.next_u64() ^ entry;
        d
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in [-half, half).
    fn uniform(&mut self, half: f64) -> f64 {
        let unit = (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64;
        (2.0 * unit - 1.0) * half
    }
}

/// Everything a block needs that does not change from block to block.
struct Tracer<'a> {
    cfg: &'a Config,
    setup: physics::Setup,
    grid: Grid,
}

impl Tracer<'_> {
    /// Trace the entries `start..start + columns[0].len()` of input
    /// `input`, whose columns are in `columns` (see [`column_names`]).
    fn trace_block(
        &self,
        input: usize,
        start: u64,
        columns: &[Vec<f32>],
    ) -> Result<(Events, Counts), String> {
        let cfg = self.cfg;
        let t = &cfg.tracker;
        let [energy, xmu, ymu, xmd, ymd, wepl, chi2, ..] = columns else {
            unreachable!("seven columns are always read");
        };
        let time = columns.get(7);
        let mut ev = Events::default();
        let mut n = Counts {
            read: energy.len() as u64,
            ..Counts::default()
        };
        let half_channel = 0.25 * t.fiber_width_cm;

        for k in 0..energy.len() {
            // A chi2 that is not a number is not a good chi2.
            let chi2_k = f64::from(chi2[k]);
            if chi2_k.is_nan() || chi2_k > cfg.cuts.chi2_max {
                n.chi2 += 1;
                continue;
            }
            let t_k = time.map_or(0.0, |time| f64::from(time[k]));
            if !cfg.reconstruction.time.is_empty() && !cfg.reconstruction.time.contains(&t_k) {
                n.time += 1;
                continue;
            }
            let Some(bin) = cfg.projections.bin_of(t_k) else {
                n.angle += 1;
                continue;
            };
            let w = f64::from(wepl[k]);
            if !w.is_finite() {
                n.not_finite += 1;
                continue;
            }
            if let [low, high] = cfg.cuts.wepl_range_cm[..] {
                if !(w > low && w < high) {
                    n.wepl_range += 1;
                    continue;
                }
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

            let mut hits = Hits {
                xu: t.channel_position(f64::from(xmu[k])),
                yu: t.channel_position(f64::from(ymu[k])),
                xd: t.channel_position(f64::from(xmd[k])),
                yd: t.channel_position(f64::from(ymd[k])),
            };
            if cfg.reconstruction.dither {
                let mut d = Dither::new(cfg.reconstruction.dither_seed, input, start + k as u64);
                hits.xu += d.uniform(half_channel);
                hits.yu += d.uniform(half_channel);
                hits.xd += d.uniform(half_channel);
                hits.yd += d.uniform(half_channel);
            }
            hits.xu += t.upstream_offset_cm[0];
            hits.yu += t.upstream_offset_cm[1];
            hits.xd += t.downstream_offset_cm[0];
            hits.yd += t.downstream_offset_cm[1];

            let (x, y) = match physics::position_in_plane(&self.setup, &hits, range_in, w) {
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
            // The stored, single-precision position decides: it is the one
            // the image is filled from.
            if self.grid.pixel_of(x, y).is_none() {
                n.outside += 1;
                continue;
            }
            ev.energy.push(energy[k]);
            ev.scatter_x.push((hits.xd - hits.xu) as f32);
            ev.scatter_y.push((hits.yd - hits.yu) as f32);
            ev.x.push(x);
            ev.y.push(y);
            ev.wepl.push(wepl[k]);
            ev.bin.push(bin);
        }
        Ok((ev, n))
    }
}

/// Read every input and trace its particles to the image plane.
pub fn trace(inputs: &[Input], cfg: &Config, threads: usize) -> Result<(Events, Counts), String> {
    trace_in_blocks(inputs, cfg, threads, BLOCK)
}

/// [`trace`] with jobs of `block` entries. The particles come out in the
/// order of the files and their entries, whatever the block and the number
/// of threads.
fn trace_in_blocks(
    inputs: &[Input],
    cfg: &Config,
    threads: usize,
    block: u64,
) -> Result<(Events, Counts), String> {
    let tracer = Tracer {
        cfg,
        setup: cfg.setup(),
        grid: Grid::new(cfg),
    };
    let names = column_names(cfg);

    // Job number -> input and block: `first_job[i]` is the first job of
    // input i. Not a list of blocks - their number comes from the file.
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

    let results = parallel::run(
        jobs,
        threads,
        // Each thread opens the files it works on, once: reading at two
        // places of a file at the same time needs two handles.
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
            for name in &names {
                let mut values = vec![0.0f32; len];
                Column::new(input.tree.branch(name).map_err(in_file)?)
                    .read(file, start, &mut values)
                    .map_err(in_file)?;
                columns.push(values);
            }
            tracer.trace_block(i, start, &columns).map_err(in_file)
        },
    )?;

    // The cuts refer to particles by 32-bit numbers.
    let total: usize = results.iter().map(|(ev, _)| ev.len()).sum();
    if total >= u32::MAX as usize {
        return Err(format!(
            "{total} particles in the image are more than this tool handles in one run \
             (select projections with reconstruction.time, or use fewer files)"
        ));
    }
    // A scan can hold hundreds of millions of particles: the blocks are
    // moved into one list that has its final size from the start, and each
    // is freed as soon as it is in.
    let mut events = Events::default();
    events.reserve(total);
    let mut counts = Counts::default();
    for (mut ev, n) in results {
        events.append(&mut ev);
        counts.add(&n);
    }
    Ok((events, counts))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tracer(cfg: &Config) -> Tracer<'_> {
        Tracer {
            cfg,
            setup: cfg.setup(),
            grid: Grid::new(cfg),
        }
    }

    /// Columns of `rows`: energy, Xmu, Ymu, Xmd, Ymd, wepl, chi2, t.
    fn columns(rows: &[[f32; 8]], with_time: bool) -> Vec<Vec<f32>> {
        let n = if with_time { 8 } else { 7 };
        (0..n)
            .map(|c| rows.iter().map(|r| r[c]).collect())
            .collect()
    }

    /// A particle through the middle of both trackers, 5 cm of WEPL.
    const CENTRE: [f32; 8] = [200.0, 383.5, 383.5, 383.5, 383.5, 5.0, 0.0, 0.0];

    #[test]
    fn a_particle_through_the_middle_lands_in_the_middle() {
        let cfg = Config::default_config();
        let (ev, n) = tracer(&cfg)
            .trace_block(0, 0, &columns(&[CENTRE], false))
            .unwrap();
        assert_eq!(ev.len(), 1);
        assert!(ev.x[0].abs() < 1e-6 && ev.y[0].abs() < 1e-6);
        assert_eq!((ev.scatter_x[0], ev.scatter_y[0]), (0.0, 0.0));
        assert_eq!((ev.energy[0], ev.wepl[0]), (200.0, 5.0));
        assert_eq!(
            n,
            Counts {
                read: 1,
                ..Counts::default()
            }
        );
    }

    #[test]
    fn the_tracker_offsets_move_the_particle() {
        let mut cfg = Config::default_config();
        cfg.tracker.upstream_offset_cm = [1.0, -2.0];
        cfg.tracker.downstream_offset_cm = [1.0, -2.0];
        let (ev, _) = tracer(&cfg)
            .trace_block(0, 0, &columns(&[CENTRE], false))
            .unwrap();
        // Both trackers moved alike: the particle is about there too. Not
        // exactly: it entered on a line from the source, which diverges.
        assert!((ev.x[0] - 1.0).abs() < 0.15, "{}", ev.x[0]);
        assert!((ev.y[0] + 2.0).abs() < 0.15, "{}", ev.y[0]);
        assert_eq!((ev.scatter_x[0], ev.scatter_y[0]), (0.0, 0.0));
    }

    #[test]
    fn every_reason_to_drop_a_particle_is_counted() {
        let mut cfg = Config::default_config();
        cfg.reconstruction.time = vec![0.0];
        cfg.cuts.wepl_range_cm = vec![-1.0, 20.0];
        let with = |change: &dyn Fn(&mut [f32; 8])| {
            let mut row = CENTRE;
            change(&mut row);
            row
        };
        let rows = [
            CENTRE,
            with(&|r| r[6] = 10.5),          // chi2 above 10
            with(&|r| r[6] = f32::NAN),      // chi2 not a number
            with(&|r| r[7] = 1.0),           // another projection
            with(&|r| r[5] = 20.0),          // WEPL on the edge of the range cut
            with(&|r| r[5] = f32::INFINITY), // WEPL not finite
            with(&|r| r[0] = 60.0),          // 60 MeV: 3 cm of range, 5 cm of WEPL
            with(&|r| r[1] = f32::NAN),      // a hit that is not a number
            with(&|r| {
                r[1] = 900.0; // 26 cm off the axis, the image ends at 20 cm
                r[3] = 900.0;
            }),
            CENTRE,
        ];
        let (ev, n) = tracer(&cfg)
            .trace_block(0, 0, &columns(&rows, true))
            .unwrap();
        assert_eq!(ev.len(), 2);
        assert_eq!(
            n,
            Counts {
                read: 10,
                chi2: 2,
                time: 1,
                angle: 0,
                wepl_range: 1,
                beyond_range: 1,
                not_finite: 2,
                outside: 1,
            }
        );
    }

    #[test]
    fn every_particle_gets_the_angle_bin_of_its_time() {
        // Steps of 7 degrees, the time is the angle: bins up to 357, the
        // rest of the turn is in none.
        let mut cfg = Config::default_config();
        cfg.projections.step_deg = 7.0;
        cfg.reconstruction.time = vec![];
        let at = |t: f32| {
            let mut row = CENTRE;
            row[7] = t;
            row
        };
        let rows = [
            at(0.0),
            at(6.9),
            at(7.0),
            at(358.0),
            at(-7.0),
            at(14.5),
            at(0.0),
        ];
        let (ev, n) = tracer(&cfg)
            .trace_block(0, 0, &columns(&rows, true))
            .unwrap();
        assert_eq!(ev.bin, [0, 0, 1, 50, 2, 0]);
        assert_eq!(n.angle, 1);
        assert_eq!(n.time, 0);

        // Sorted by bin, in the order of the file within a bin.
        let groups = ev.by_bin(cfg.projections.bins());
        assert_eq!(
            groups,
            [
                (0, vec![0, 1, 5]),
                (1, vec![2]),
                (2, vec![4]),
                (50, vec![3])
            ]
        );

        // Projections and a selection of times work together.
        cfg.reconstruction.time = vec![7.0, 358.0];
        let (ev, n) = tracer(&cfg)
            .trace_block(0, 0, &columns(&rows, true))
            .unwrap();
        assert_eq!(ev.bin, [1]);
        assert_eq!((n.time, n.angle), (5, 1));
    }

    #[test]
    fn an_energy_outside_the_range_table_fails_the_file() {
        let cfg = Config::default_config();
        for bad in [0.0, -5.0, 400.0, f32::NAN] {
            let mut row = CENTRE;
            row[0] = bad;
            let err = tracer(&cfg)
                .trace_block(0, 262144, &columns(&[CENTRE, row], false))
                .unwrap_err();
            assert!(
                err.contains("entry 262145") && err.contains("E0") && err.contains("330"),
                "{err}"
            );
        }
        // ... but not when the entry is dropped anyway.
        let mut row = CENTRE;
        row[0] = 400.0;
        row[6] = 99.0;
        assert!(
            tracer(&cfg)
                .trace_block(0, 0, &columns(&[row], false))
                .is_ok()
        );
    }

    #[test]
    fn dither_spreads_a_hit_over_its_channel_and_repeats_itself() {
        let mut cfg = Config::default_config();
        cfg.reconstruction.dither = true;
        let rows = vec![CENTRE; 2000];
        let t = tracer(&cfg);
        let (a, _) = t.trace_block(0, 0, &columns(&rows, false)).unwrap();
        let (b, _) = t.trace_block(0, 0, &columns(&rows, false)).unwrap();
        // The same entries give the same image ...
        assert_eq!(a.x, b.x);
        // ... wherever the block they are read in starts ...
        let (c, _) = t
            .trace_block(0, 1000, &columns(&rows[..1000], false))
            .unwrap();
        assert_eq!(a.x[1000..], c.x[..]);
        // ... and another seed or another file gives other numbers.
        let (d, _) = t.trace_block(1, 0, &columns(&rows, false)).unwrap();
        assert_ne!(a.x, d.x);

        // A quarter of a fibre to either side (a little more in the image
        // plane, where the beam is wider than at the upstream tracker),
        // and all of it is used.
        let quarter = 0.25 * cfg.tracker.fiber_width_cm as f32;
        let (lo, hi) =
            a.x.iter()
                .fold((f32::MAX, f32::MIN), |(lo, hi), x| (lo.min(*x), hi.max(*x)));
        assert!(lo >= -1.1 * quarter && hi <= 1.1 * quarter, "{lo}..{hi}");
        assert!(lo < -0.8 * quarter && hi > 0.8 * quarter, "{lo}..{hi}");
        let mean: f32 = a.x.iter().sum::<f32>() / a.x.len() as f32;
        assert!(mean.abs() < 0.1 * quarter, "{mean}");
        // The deflection is the difference of two dithered hits.
        assert!(a.scatter_x.iter().any(|s| *s != 0.0));
    }

    /// The ROOT file of the tests (tests/data/make-fixtures.C): 3600
    /// particles in baskets of 1000.
    fn fixture() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/weplator-2energies.root")
    }

    #[test]
    fn a_file_gives_the_same_particles_in_any_blocks_on_any_threads() {
        let mut cfg = Config::default_config();
        cfg.reconstruction.dither = true;
        let inputs = [Input::open(&fixture(), &cfg).unwrap()];
        assert_eq!(inputs[0].tree.entries, 3600);
        let (whole, counts) = trace_in_blocks(&inputs, &cfg, 1, 1 << 17).unwrap();
        assert_eq!(counts.read, 3600);
        assert_eq!(counts.chi2, 92);
        assert!(whole.len() > 3000, "{}", whole.len());
        // Blocks that end inside baskets, at their ends, and one entry each.
        for (threads, block) in [(1, 700), (4, 1000), (7, 333), (32, 1), (3, 3600), (2, 3599)] {
            let (ev, n) = trace_in_blocks(&inputs, &cfg, threads, block).unwrap();
            assert_eq!(n, counts, "{threads} threads, blocks of {block}");
            assert_eq!(ev.x, whole.x, "{threads} threads, blocks of {block}");
            assert_eq!(ev.y, whole.y);
            assert_eq!(ev.wepl, whole.wepl);
            assert_eq!(ev.energy, whole.energy);
            assert_eq!(ev.scatter_x, whole.scatter_x);
            assert_eq!(ev.scatter_y, whole.scatter_y);
        }
    }

    #[test]
    fn several_files_are_read_one_after_the_other() {
        let cfg = Config::default_config();
        let one = [Input::open(&fixture(), &cfg).unwrap()];
        let two = [
            Input::open(&fixture(), &cfg).unwrap(),
            Input::open(&fixture(), &cfg).unwrap(),
        ];
        let (a, na) = trace_in_blocks(&one, &cfg, 3, 500).unwrap();
        let (b, nb) = trace_in_blocks(&two, &cfg, 5, 500).unwrap();
        assert_eq!(nb.read, 2 * na.read);
        assert_eq!(b.len(), 2 * a.len());
        assert_eq!(b.x[..a.len()], a.x[..]);
        assert_eq!(b.x[a.len()..], a.x[..]);
    }

    #[test]
    fn projections_are_selected_by_the_time_column() {
        let mut cfg = Config::default_config();
        let all = trace(&[Input::open(&fixture(), &cfg).unwrap()], &cfg, 2).unwrap();
        assert_eq!(all.1.time, 0);
        cfg.reconstruction.time = vec![0.0];
        let first = trace(&[Input::open(&fixture(), &cfg).unwrap()], &cfg, 2).unwrap();
        cfg.reconstruction.time = vec![1.0];
        let second = trace(&[Input::open(&fixture(), &cfg).unwrap()], &cfg, 2).unwrap();
        assert!(first.1.time > 0 && second.1.time > first.1.time);
        assert_eq!(first.0.len() + second.0.len(), all.0.len());
        cfg.reconstruction.time = vec![1.0, 0.0];
        let both = trace(&[Input::open(&fixture(), &cfg).unwrap()], &cfg, 2).unwrap();
        assert_eq!(both.0.x, all.0.x);
    }

    #[test]
    fn a_file_without_the_columns_is_refused_before_it_is_read() {
        let mut cfg = Config::default_config();
        cfg.input.wepl_column = "wepl_x".into();
        let err = Input::open(&fixture(), &cfg).err().unwrap();
        assert!(
            err.contains("no column 'wepl_x'") && err.contains("wepl_e"),
            "{err}"
        );
        // The time column is only asked for when it is used.
        let mut cfg = Config::default_config();
        cfg.input.time_column = "angle".into();
        assert!(Input::open(&fixture(), &cfg).is_ok());
        cfg.reconstruction.time = vec![0.0];
        assert!(Input::open(&fixture(), &cfg).is_err());
        cfg.input.ntuple = "events".into();
        let err = Input::open(&fixture(), &cfg).err().unwrap();
        assert!(err.contains("no object 'events'"), "{err}");
    }
}
