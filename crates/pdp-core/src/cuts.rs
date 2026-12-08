//! Which particles are used: the statistical cuts of `Statistical_Cuts.C`
//! and the choice of beam energies of `EnergyLayers.C`, which the
//! radiographs of radiograph-mlp and the `Filter` step of pct-recon both
//! apply.
//!
//! Both work on cells that are coarser than the pixels. The statistics of
//! one cell do not depend on any other cell, so the cells are handed to all
//! threads ([`crate::parallel`]); inside a cell the particles are taken in
//! the order of the file, which makes the result the same for any number of
//! threads.

use crate::config::finite;
use crate::parallel;
use crate::physics;
use serde::Deserialize;

/// The `[cuts]` section: the plain cuts on single particles and the
/// statistical ones on the particles of a cell.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CutsCfg {
    pub chi2_max: f64,
    pub wepl_range_cm: Vec<f64>,
    pub sigma: f64,
    pub cell_size_cm: f64,
    pub energy_layers: bool,
    pub min_residual_range_cm: f64,
    pub max_residual_range_cm: f64,
    pub min_events: u32,
}

impl CutsCfg {
    pub fn validate(&self) -> Result<(), String> {
        finite("cuts.chi2_max", &[self.chi2_max])?;
        finite("cuts.wepl_range_cm", &self.wepl_range_cm)?;
        match self.wepl_range_cm[..] {
            [] => {}
            [low, high] if low < high => {}
            _ => return Err("cuts.wepl_range_cm must be [] or [low, high] with low < high".into()),
        }
        if !self.sigma.is_finite() || self.sigma < 0.0 {
            return Err("cuts.sigma must be 0 (no cut) or more".into());
        }
        if !self.cell_size_cm.is_finite() || self.cell_size_cm <= 0.0 {
            return Err("cuts.cell_size_cm must be > 0".into());
        }
        if !self.min_residual_range_cm.is_finite()
            || !self.max_residual_range_cm.is_finite()
            || self.min_residual_range_cm < 0.0
            || self.max_residual_range_cm < self.min_residual_range_cm
        {
            return Err(
                "cuts.min_residual_range_cm must be 0 or more and not above \
                 cuts.max_residual_range_cm"
                    .into(),
            );
        }
        Ok(())
    }

    /// Whether a particle with this chi2 and WEPL passes the plain cuts.
    /// A chi2 that is not a number is not a good chi2.
    pub fn chi2_passes(&self, chi2: f64) -> bool {
        !chi2.is_nan() && chi2 <= self.chi2_max
    }

    /// Whether a WEPL is inside `wepl_range_cm` (always, without a range).
    pub fn wepl_passes(&self, wepl: f64) -> bool {
        match self.wepl_range_cm[..] {
            [low, high] => wepl > low && wepl < high,
            _ => true,
        }
    }
}

/// What the cuts look at: one entry per particle in every column. The
/// tools keep more about a particle; these are the columns the cuts read.
#[derive(Debug, Clone, Copy)]
pub struct Particles<'a> {
    /// Beam energy, MeV, as it is in the file.
    pub energy: &'a [f32],
    /// Deflection: downstream minus upstream hit, x and y.
    pub scatter_x: &'a [f32],
    pub scatter_y: &'a [f32],
    /// Position in the plane of the cells.
    pub x: &'a [f32],
    pub y: &'a [f32],
    pub wepl: &'a [f32],
}

/// Range of the histograms the macro takes its means from: a value outside
/// is not part of a mean or a standard deviation.
const SCATTER_LIMIT_CM: f64 = 40.0;
const WEPL_LIMIT_CM: f64 = 60.0;
/// Smallest standard deviations the cuts work with (cm): a cell whose
/// particles all agree would otherwise cut every one of them.
const MIN_SCATTER_SIGMA_CM: f64 = 0.01;
const MIN_WEPL_SIGMA_CM: f64 = 0.1;
/// While the mean WEPL of a cell is estimated, nothing more than this
/// above the current mean counts (cm): the tail towards large WEPL is long.
const WEPL_TAIL_CM: f64 = 1.5;
/// How often the means are taken again from the particles inside the cuts.
const ITERATIONS: usize = 9;
/// Cells handed to a thread at a time.
const CELLS_PER_JOB: usize = 256;
/// Most energy-and-cell combinations the energy layers keep sums for.
const MAX_LAYER_CELLS: u64 = 1 << 26;

/// The cells of the cuts: squares of `cuts.cell_size_cm`, centred on the
/// beam axis like the image.
///
/// The macros have a number of whole cells - as many as fit into the image
/// (`Radiograph_MLP.C`), or as many as cover the field (`Filter.C`) - and
/// let the rim that is left over fall where it may (dropped on two sides,
/// added to the first cell on the other two). Here the cells have the same
/// edges, and one more row of them all around takes the rim, so that every
/// particle of the image is in a cell of its own neighbourhood.
#[derive(Debug, Clone, Copy)]
pub struct CutGrid {
    /// Cells across and down, the rim included.
    nx: usize,
    ny: usize,
    cell: f64,
    /// Lower edge of the first whole cell.
    x_low: f64,
    y_low: f64,
}

impl CutGrid {
    /// `whole_x` x `whole_y` whole cells of `cell` cm, centred on the beam
    /// axis, and the rim around them.
    pub fn new(whole_x: u64, whole_y: u64, cell: f64) -> CutGrid {
        CutGrid {
            nx: whole_x as usize + 2,
            ny: whole_y as usize + 2,
            cell,
            x_low: -0.5 * whole_x as f64 * cell,
            y_low: -0.5 * whole_y as f64 * cell,
        }
    }

    pub fn cells(&self) -> usize {
        self.nx * self.ny
    }

    /// Whether a point lies in one of the whole cells, not in the rim.
    pub fn covers(&self, x: f32, y: f32) -> bool {
        let inside = |p: f32, low: f64, n: usize| {
            let k = ((f64::from(p) - low) / self.cell).floor();
            k >= 0.0 && k < (n - 2) as f64
        };
        inside(x, self.x_low, self.nx) && inside(y, self.y_low, self.ny)
    }

    /// The cell of a point of the image.
    fn cell_of(&self, x: f32, y: f32) -> usize {
        // Whole cells are 1..=n - 2; 0 and n - 1 are the rim. The image is
        // less than one cell wider than the whole cells on each side, so
        // the clamp only guards against a point that is not in the image.
        let index = |p: f32, low: f64, n: usize| {
            (((f64::from(p) - low) / self.cell).floor() + 1.0).clamp(0.0, (n - 1) as f64) as usize
        };
        index(x, self.x_low, self.nx) * self.ny + index(y, self.y_low, self.ny)
    }
}

/// Mean and standard deviation as ROOT's `TH1` gives them for the values
/// filled into it: from running sums, values outside the axis left out.
#[derive(Default)]
struct Moments {
    n: f64,
    sum: f64,
    sum2: f64,
}

impl Moments {
    fn add(&mut self, v: f64, limit: f64) {
        if v >= -limit && v < limit {
            self.n += 1.0;
            self.sum += v;
            self.sum2 += v * v;
        }
    }
    fn mean(&self) -> f64 {
        if self.n == 0.0 {
            0.0
        } else {
            self.sum / self.n
        }
    }
    fn sigma(&self, at_least: f64) -> f64 {
        if self.n == 0.0 {
            return at_least;
        }
        let mean = self.mean();
        (self.sum2 / self.n - mean * mean)
            .abs()
            .sqrt()
            .max(at_least)
    }
}

/// What the particles of one cell have to be close to.
#[derive(Debug, Clone, Copy, Default)]
struct Window {
    scatter_x: (f64, f64),
    scatter_y: (f64, f64),
    wepl: (f64, f64),
}

impl Window {
    /// Mean and sigma of the deflections and of the WEPL of the particles
    /// `members` of one cell, each taken ten times: first from all
    /// particles, then from those within `sigma` standard deviations of
    /// the last estimate.
    fn of(ev: &Particles<'_>, members: &[u32], sigma: f64) -> Window {
        let scatter = |i: u32| {
            (
                f64::from(ev.scatter_x[i as usize]),
                f64::from(ev.scatter_y[i as usize]),
            )
        };
        let (mut mx, mut my) = (Moments::default(), Moments::default());
        for &i in members {
            let (sx, sy) = scatter(i);
            mx.add(sx, SCATTER_LIMIT_CM);
            my.add(sy, SCATTER_LIMIT_CM);
        }
        let mut x = (mx.mean(), mx.sigma(MIN_SCATTER_SIGMA_CM));
        let mut y = (my.mean(), my.sigma(MIN_SCATTER_SIGMA_CM));
        let inside = |v: f64, (mean, s): (f64, f64)| v >= mean - sigma * s && v <= mean + sigma * s;
        for _ in 0..ITERATIONS {
            let (mut mx, mut my) = (Moments::default(), Moments::default());
            for &i in members {
                let (sx, sy) = scatter(i);
                if inside(sx, x) && inside(sy, y) {
                    mx.add(sx, SCATTER_LIMIT_CM);
                    my.add(sy, SCATTER_LIMIT_CM);
                }
            }
            x = (mx.mean(), mx.sigma(MIN_SCATTER_SIGMA_CM));
            y = (my.mean(), my.sigma(MIN_SCATTER_SIGMA_CM));
        }

        // The WEPL of the particles that were not deflected much.
        let straight = |i: u32| {
            let (sx, sy) = scatter(i);
            inside(sx, x) && inside(sy, y)
        };
        let mut mw = Moments::default();
        for &i in members {
            if straight(i) {
                mw.add(f64::from(ev.wepl[i as usize]), WEPL_LIMIT_CM);
            }
        }
        let mut w = (mw.mean(), mw.sigma(MIN_WEPL_SIGMA_CM));
        for _ in 0..ITERATIONS {
            let mut mw = Moments::default();
            for &i in members {
                let v = f64::from(ev.wepl[i as usize]);
                if straight(i) && inside(v, w) && v <= w.0 + WEPL_TAIL_CM {
                    mw.add(v, WEPL_LIMIT_CM);
                }
            }
            w = (mw.mean(), mw.sigma(MIN_WEPL_SIGMA_CM));
        }
        Window {
            scatter_x: x,
            scatter_y: y,
            wepl: w,
        }
    }

    /// Strictly within `sigma` standard deviations in all three.
    fn keeps(&self, ev: &Particles<'_>, i: u32, sigma: f64) -> bool {
        let inside = |v: f32, (mean, s): (f64, f64)| {
            let v = f64::from(v);
            v > mean - sigma * s && v < mean + sigma * s
        };
        let i = i as usize;
        inside(ev.scatter_x[i], self.scatter_x)
            && inside(ev.scatter_y[i], self.scatter_y)
            && inside(ev.wepl[i], self.wepl)
    }
}

/// The particles `subset`, sorted into their cells.
struct Cells {
    /// Cell of each particle of `subset`.
    cell: Vec<u32>,
    /// The particles of cell `c` are `members[start[c]..start[c + 1]]`, in
    /// the order of `subset`.
    start: Vec<usize>,
    members: Vec<u32>,
}

impl Cells {
    fn new(ev: &Particles<'_>, grid: &CutGrid, subset: &[u32]) -> Cells {
        let cell: Vec<u32> = subset
            .iter()
            .map(|&i| grid.cell_of(ev.x[i as usize], ev.y[i as usize]) as u32)
            .collect();
        let mut start = vec![0usize; grid.cells() + 1];
        for &c in &cell {
            start[c as usize + 1] += 1;
        }
        for c in 0..grid.cells() {
            start[c + 1] += start[c];
        }
        let mut next = start.clone();
        let mut members = vec![0u32; subset.len()];
        for (&i, &c) in subset.iter().zip(&cell) {
            members[next[c as usize]] = i;
            next[c as usize] += 1;
        }
        Cells {
            cell,
            start,
            members,
        }
    }

    fn of(&self, c: usize) -> &[u32] {
        &self.members[self.start[c]..self.start[c + 1]]
    }
}

/// `Statistical_Cuts.C`: of the particles `subset`, those that are within
/// `sigma` standard deviations of their cell in deflection and in WEPL.
/// The result is in the order of `subset`.
fn statistical(
    ev: &Particles<'_>,
    grid: &CutGrid,
    subset: &[u32],
    sigma: f64,
    threads: usize,
) -> Vec<u32> {
    let cells = Cells::new(ev, grid, subset);
    let jobs = grid.cells().div_ceil(CELLS_PER_JOB);
    let windows: Vec<Window> = parallel::run(
        jobs,
        threads,
        || (),
        |(), job| {
            let first = job * CELLS_PER_JOB;
            let last = (first + CELLS_PER_JOB).min(grid.cells());
            Ok::<_, std::convert::Infallible>(
                (first..last)
                    .map(|c| match cells.of(c) {
                        [] => Window::default(),
                        members => Window::of(ev, members, sigma),
                    })
                    .collect::<Vec<_>>(),
            )
        },
    )
    .unwrap_or_else(|never| match never {})
    .into_iter()
    .flatten()
    .collect();

    subset
        .iter()
        .zip(&cells.cell)
        .filter(|&(&i, &c)| windows[c as usize].keeps(ev, i, sigma))
        .map(|(&i, _)| i)
        .collect()
}

/// The particles of one beam energy.
struct Layer {
    /// Energy of the first particle of the layer, MeV, and its range, cm.
    energy: f64,
    range: f64,
    particles: Vec<u32>,
}

/// Sort the particles `subset` by beam energy. Energies that agree in their
/// whole MeV are one energy (300 and 299.99997 MeV are the same beam).
fn layers(ev: &Particles<'_>, subset: &[u32]) -> Result<Vec<Layer>, String> {
    let mut layers: Vec<Layer> = Vec::new();
    let mut by_key = std::collections::HashMap::new();
    for &i in subset {
        let e = ev.energy[i as usize];
        let key = (f64::from(e) + 0.001).floor() as i64;
        let l = *by_key.entry(key).or_insert_with(|| {
            layers.push(Layer {
                energy: f64::from(e),
                range: 0.0,
                particles: Vec::new(),
            });
            layers.len() - 1
        });
        layers[l].particles.push(i);
    }
    for l in &mut layers {
        // Every energy was looked up once already, when the particle was traced.
        l.range = physics::range_of(l.energy)
            .ok_or_else(|| format!("energy {} MeV is outside the range table", l.energy))?;
    }
    Ok(layers)
}

/// `EnergyLayers.C`: per cell, keep the beam energies whose particles
/// stop in the range detector with a residual range between
/// `min_residual_range_cm` and `max_residual_range_cm`.
///
/// The WEPL of a cell is taken from the lowest energy that gets through it
/// with the minimum residual range to spare and has at least `min_events`
/// particles there; a cell without such an energy is dropped. The lowest
/// energy of the scan is also used with more than the maximum residual
/// range: there is nothing better for the thinnest parts.
fn energy_layers(
    ev: &Particles<'_>,
    subset: &[u32],
    grid: &CutGrid,
    cuts: &CutsCfg,
    threads: usize,
) -> Result<(Vec<u32>, usize), String> {
    let layers = layers(ev, subset)?;
    let cells = grid.cells();
    if layers.len() as u64 * cells as u64 > MAX_LAYER_CELLS {
        return Err(format!(
            "{} beam energies and {cells} cut cells are too many for the energy layers \
             (use a larger cuts.cell_size_cm, or set cuts.energy_layers = false)",
            layers.len()
        ));
    }
    let all = |l: &Layer| l.particles.clone();

    // Mean WEPL and number of particles of each energy in each cell, after
    // the statistical cuts within that energy.
    let mut kept = Vec::with_capacity(layers.len());
    let mut mean = vec![0.0f64; layers.len() * cells];
    let mut count = vec![0u32; layers.len() * cells];
    for (l, layer) in layers.iter().enumerate() {
        let passing = if cuts.sigma > 0.0 {
            statistical(ev, grid, &layer.particles, cuts.sigma, threads)
        } else {
            all(layer)
        };
        for &i in &passing {
            let k = l * cells + grid.cell_of(ev.x[i as usize], ev.y[i as usize]);
            mean[k] += f64::from(ev.wepl[i as usize]);
            count[k] += 1;
        }
        kept.push(passing);
    }
    for (m, c) in mean.iter_mut().zip(&count) {
        if *c > 0 {
            *m /= f64::from(*c);
        }
    }

    // Energies from the lowest up.
    let mut ascending: Vec<usize> = (0..layers.len()).collect();
    ascending.sort_by(|a, b| layers[*a].energy.total_cmp(&layers[*b].energy));
    let lowest = ascending.first().copied();

    let mut good = vec![false; layers.len() * cells];
    for c in 0..cells {
        let wepl = ascending.iter().copied().find_map(|l| {
            let k = l * cells + c;
            (mean[k] < layers[l].range - cuts.min_residual_range_cm && count[k] >= cuts.min_events)
                .then_some(mean[k])
        });
        let Some(wepl) = wepl else { continue };
        for (l, layer) in layers.iter().enumerate() {
            good[l * cells + c] = layer.range > wepl + cuts.min_residual_range_cm
                && (layer.range < wepl + cuts.max_residual_range_cm || Some(l) == lowest);
        }
    }

    // What is left of all energies together goes through the statistical
    // cuts once more: the layers of a cell have to agree with each other.
    let mut union = Vec::new();
    for (l, passing) in kept.iter().enumerate() {
        union.extend(
            passing
                .iter()
                .copied()
                .filter(|&i| good[l * cells + grid.cell_of(ev.x[i as usize], ev.y[i as usize])]),
        );
    }
    let selected = if cuts.sigma > 0.0 {
        statistical(ev, grid, &union, cuts.sigma, threads)
    } else {
        union
    };
    Ok((selected, layers.len()))
}

/// Of the particles `subset` (one radiograph: all particles, or those of
/// one projection), the ones that pass the cuts, and how many beam
/// energies were told apart (0 when the energy layers are off).
pub fn select(
    ev: &Particles<'_>,
    subset: &[u32],
    grid: &CutGrid,
    cuts: &CutsCfg,
    threads: usize,
) -> Result<(Vec<u32>, usize), String> {
    if cuts.energy_layers {
        energy_layers(ev, subset, grid, cuts, threads)
    } else if cuts.sigma > 0.0 {
        Ok((statistical(ev, grid, subset, cuts.sigma, threads), 0))
    } else {
        Ok((subset.to_vec(), 0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The particles of a test, kept as the tools keep them.
    #[derive(Default)]
    struct Events {
        energy: Vec<f32>,
        scatter_x: Vec<f32>,
        scatter_y: Vec<f32>,
        x: Vec<f32>,
        y: Vec<f32>,
        wepl: Vec<f32>,
    }

    impl Events {
        fn len(&self) -> usize {
            self.x.len()
        }
        fn view(&self) -> Particles<'_> {
            Particles {
                energy: &self.energy,
                scatter_x: &self.scatter_x,
                scatter_y: &self.scatter_y,
                x: &self.x,
                y: &self.y,
                wepl: &self.wepl,
            }
        }
    }

    /// The cut cells and the `[cuts]` section of a test.
    #[derive(Clone)]
    struct Config {
        grid: CutGrid,
        cuts: CutsCfg,
    }

    /// The defaults of radiograph-mlp on `whole` x `whole` cells of `cell` cm.
    fn cells(whole: u64, cell: f64) -> Config {
        Config {
            grid: CutGrid::new(whole, whole, cell),
            cuts: CutsCfg {
                chi2_max: 10.0,
                wepl_range_cm: Vec::new(),
                sigma: 3.0,
                cell_size_cm: cell,
                energy_layers: true,
                min_residual_range_cm: 2.0,
                max_residual_range_cm: 11.0,
                min_events: 10,
            },
        }
    }

    /// A 2 x 2 cm image in cells of 1 cm: four whole cells, no rim in use.
    fn config() -> Config {
        cells(2, 1.0)
    }

    fn select(
        ev: &Events,
        subset: &[u32],
        cfg: &Config,
        threads: usize,
    ) -> Result<(Vec<u32>, usize), String> {
        super::select(&ev.view(), subset, &cfg.grid, &cfg.cuts, threads)
    }

    fn all(ev: &Events) -> Vec<u32> {
        (0..ev.len() as u32).collect()
    }

    fn push(ev: &mut Events, energy: f32, x: f32, y: f32, scatter: (f32, f32), wepl: f32) {
        ev.energy.push(energy);
        ev.x.push(x);
        ev.y.push(y);
        ev.scatter_x.push(scatter.0);
        ev.scatter_y.push(scatter.1);
        ev.wepl.push(wepl);
    }

    /// `n` particles in the cell around (`x`, `y`) whose deflections and
    /// WEPL are spread evenly by a few hundredths around 0 and `wepl`.
    fn fill(ev: &mut Events, energy: f32, (x, y): (f32, f32), wepl: f32, n: usize) {
        for k in 0..n {
            let f = k as f32 / (n - 1) as f32 - 0.5; // -0.5 .. 0.5
            let g = ((k * 7) % n) as f32 / (n - 1) as f32 - 0.5;
            push(ev, energy, x, y, (0.1 * f, 0.1 * g), wepl + 0.4 * g);
        }
    }

    #[test]
    fn the_cut_cells_have_the_edges_of_the_macro_and_a_rim_around_them() {
        // 40 cm in cells of 0.15 cm: 266 whole cells from -19.95 to 19.95,
        // and the 0.05 cm on either side are the rim.
        let grid = CutGrid::new(266, 266, 0.15);
        assert_eq!((grid.nx, grid.ny), (268, 268));
        // The whole cells, not the rim, are what a field covers.
        assert!(grid.covers(-19.94, 0.0) && grid.covers(19.94, -19.94));
        assert!(!grid.covers(-19.96, 0.0) && !grid.covers(0.0, 19.96));
        assert!((grid.x_low + 19.95).abs() < 1e-12);
        let column = |x: f32| grid.cell_of(x, 0.0) / grid.ny;
        assert_eq!(column(-19.99), 0);
        assert_eq!(column(-19.94), 1);
        assert_eq!(column(-19.81), 1);
        assert_eq!(column(-19.79), 2);
        assert_eq!(column(0.01), 134);
        assert_eq!(column(19.94), 266);
        assert_eq!(column(19.96), 267);
        // Rows count the same way.
        assert_eq!(grid.cell_of(0.01, 19.96) % grid.ny, 267);
        // A point that is not in the image still has a cell.
        assert_eq!(column(1e9), 267);
        assert_eq!(column(-1e9), 0);
    }

    #[test]
    fn mean_and_sigma_leave_out_what_is_off_the_axis() {
        let mut m = Moments::default();
        for v in [1.0, 2.0, 3.0, 40.0, -40.5, 1e6] {
            m.add(v, 40.0);
        }
        // 40 is the upper edge and outside; -40 would be inside.
        assert_eq!(m.n, 3.0);
        assert_eq!(m.mean(), 2.0);
        assert!((m.sigma(0.0) - (2.0f64 / 3.0).sqrt()).abs() < 1e-12);
        assert_eq!(m.sigma(5.0), 5.0);
        let empty = Moments::default();
        assert_eq!((empty.mean(), empty.sigma(0.01)), (0.0, 0.01));
    }

    #[test]
    fn outliers_of_a_cell_are_cut_and_the_rest_is_kept() {
        let cfg = config();
        let mut ev = Events::default();
        fill(&mut ev, 200.0, (0.5, 0.5), 10.0, 200);
        let good = ev.len() as u32;
        push(&mut ev, 200.0, 0.5, 0.5, (3.0, 0.0), 10.0); // deflected in x
        push(&mut ev, 200.0, 0.5, 0.5, (0.0, -3.0), 10.0); // deflected in y
        push(&mut ev, 200.0, 0.5, 0.5, (0.0, 0.0), 17.0); // too much WEPL
        push(&mut ev, 200.0, 0.5, 0.5, (0.0, 0.0), 2.0); // too little
        let (kept, energies) = {
            let mut cfg = cfg.clone();
            cfg.cuts.energy_layers = false;
            select(&ev, &all(&ev), &cfg, 4).unwrap()
        };
        assert_eq!(kept, (0..good).collect::<Vec<u32>>());
        assert_eq!(energies, 0);
    }

    #[test]
    fn a_cell_is_judged_by_its_own_particles() {
        // The same WEPL is normal in one cell and far off in the next.
        let mut cfg = config();
        cfg.cuts.energy_layers = false;
        let mut ev = Events::default();
        fill(&mut ev, 200.0, (0.5, 0.5), 10.0, 100);
        fill(&mut ev, 200.0, (-0.5, 0.5), 20.0, 100);
        push(&mut ev, 200.0, 0.5, 0.5, (0.0, 0.0), 20.0);
        push(&mut ev, 200.0, -0.5, 0.5, (0.0, 0.0), 20.0);
        let (kept, _) = select(&ev, &all(&ev), &cfg, 2).unwrap();
        assert!(!kept.contains(&200));
        assert!(kept.contains(&201));
        assert_eq!(kept.len(), 201);
    }

    #[test]
    fn particles_that_all_agree_are_not_cut_by_a_zero_sigma() {
        let mut cfg = config();
        cfg.cuts.energy_layers = false;
        let mut ev = Events::default();
        for _ in 0..50 {
            push(&mut ev, 200.0, 0.5, 0.5, (0.02, -0.02), 10.0);
        }
        let (kept, _) = select(&ev, &all(&ev), &cfg, 1).unwrap();
        assert_eq!(kept.len(), 50);
    }

    #[test]
    fn without_cuts_every_particle_is_used() {
        let mut cfg = config();
        cfg.cuts.energy_layers = false;
        cfg.cuts.sigma = 0.0;
        let mut ev = Events::default();
        fill(&mut ev, 200.0, (0.5, 0.5), 10.0, 20);
        push(&mut ev, 200.0, 0.5, 0.5, (30.0, 30.0), 55.0);
        let (kept, _) = select(&ev, &all(&ev), &cfg, 3).unwrap();
        assert_eq!(kept.len(), 21);
    }

    #[test]
    fn the_result_does_not_depend_on_the_number_of_threads() {
        // 10 x 10 cm in cells of 0.7 cm: 14 whole cells and a rim.
        let cfg = cells(14, 0.7);
        let mut ev = Events::default();
        // Particles all over a 10 x 10 cm image, three energies, a bit of
        // everything in every cell - and cells that do not divide the
        // image, so that the rim is in use too.
        let mut state = 12345u64;
        let mut next = || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((state >> 33) as f32) / (1u64 << 31) as f32
        };
        for _ in 0..40_000 {
            let energy = [150.0, 175.0, 200.0][(next() * 3.0) as usize % 3];
            let (x, y) = (next() * 9.9 - 4.95, next() * 9.9 - 4.95);
            let scatter = (next() - 0.5, next() * 0.6 - 0.3);
            push(&mut ev, energy, x, y, scatter, 8.0 + x.abs() + 2.0 * next());
        }
        let one = select(&ev, &all(&ev), &cfg, 1).unwrap();
        assert!(
            one.0.len() > 5_000 && one.0.len() < 40_000,
            "{}",
            one.0.len()
        );
        assert_eq!(one.1, 3);
        for threads in [2, 5, 32] {
            assert_eq!(
                select(&ev, &all(&ev), &cfg, threads).unwrap(),
                one,
                "{threads} threads"
            );
        }
    }

    #[test]
    fn a_projection_is_cut_as_if_its_particles_were_alone() {
        // Two projections in one list, interleaved: each must be judged by
        // its own particles only - here the same cell holds WEPL 10 in one
        // projection and 20 in the other.
        let cfg = config();
        let mut both = Events::default();
        let (mut first, mut second) = (Events::default(), Events::default());
        let (mut in_first, mut in_second) = (Vec::new(), Vec::new());
        let mut state = 99u64;
        let mut next = || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((state >> 33) as f32) / (1u64 << 31) as f32
        };
        for k in 0..600 {
            let (x, y) = (next() * 1.9 - 0.95, next() * 1.9 - 0.95);
            let scatter = (next() * 0.2 - 0.1, next() * 0.2 - 0.1);
            let outlier = k % 37 == 0;
            let base = if k % 2 == 0 { 10.0 } else { 20.0 };
            let wepl = base + next() - if outlier { 4.0 } else { 0.0 };
            push(&mut both, 200.0, x, y, scatter, wepl);
            let (alone, list) = if k % 2 == 0 {
                (&mut first, &mut in_first)
            } else {
                (&mut second, &mut in_second)
            };
            list.push(both.len() as u32 - 1);
            push(alone, 200.0, x, y, scatter, wepl);
        }
        for (alone, subset) in [(&first, &in_first), (&second, &in_second)] {
            let (kept_alone, _) = select(alone, &all(alone), &cfg, 1).unwrap();
            let (kept, _) = select(&both, subset, &cfg, 3).unwrap();
            // The same particles, by their numbers in the two lists.
            let back: Vec<u32> = kept_alone.iter().map(|&i| subset[i as usize]).collect();
            assert_eq!(kept, back);
            assert!(kept.len() < subset.len() && kept.len() > subset.len() / 2);
        }
    }

    #[test]
    fn beam_energies_within_a_mev_are_one_layer() {
        let mut ev = Events::default();
        for e in [300.0, 299.99997, 300.00003, 150.0, 300.0, 150.4, 151.2] {
            push(&mut ev, e, 0.0, 0.0, (0.0, 0.0), 1.0);
        }
        let l = layers(&ev.view(), &all(&ev)).unwrap();
        // In the order they first appear. 299.99997 is the 300 MeV beam as
        // a simulation writes it; 151.2 MeV is another beam than 150.
        assert_eq!(l.len(), 3);
        assert_eq!(l[0].particles, [0, 1, 2, 4]);
        assert_eq!(l[1].particles, [3, 5]);
        assert_eq!(l[2].particles, [6]);
        assert_eq!(l[0].energy, 300.0);
        assert!((l[1].range - physics::range_of(150.0).unwrap()).abs() < 1e-12);
    }

    /// Range of the energies the layer tests use: about 15.8, 20.6 and 26 cm.
    fn range(e: f64) -> f64 {
        physics::range_of(e).unwrap()
    }

    #[test]
    fn a_single_energy_keeps_the_cells_it_gets_through() {
        let cfg = config();
        let r = range(150.0) as f32;
        let mut ev = Events::default();
        fill(&mut ev, 150.0, (0.5, 0.5), 5.0, 40); // fine
        fill(&mut ev, 150.0, (-0.5, 0.5), r - 1.0, 40); // 1 cm of range left: too thick
        fill(&mut ev, 150.0, (0.5, -0.5), 5.0, 9); // fewer than min_events
        fill(&mut ev, 150.0, (-0.5, -0.5), 1.0, 40); // 14 cm left: more than the maximum,
        // but it is the lowest energy
        let (kept, energies) = select(&ev, &all(&ev), &cfg, 2).unwrap();
        assert_eq!(energies, 1);
        let cells: std::collections::BTreeSet<(bool, bool)> = kept
            .iter()
            .map(|&i| (ev.x[i as usize] > 0.0, ev.y[i as usize] > 0.0))
            .collect();
        assert_eq!(
            cells.into_iter().collect::<Vec<_>>(),
            [(false, false), (true, true)]
        );
        assert!(kept.len() > 60, "{}", kept.len());
    }

    #[test]
    fn each_cell_uses_the_energies_with_the_right_residual_range() {
        let cfg = config();
        assert!(range(150.0) < 16.0 && range(175.0) > 20.0 && range(200.0) > 25.5);
        let mut ev = Events::default();
        // A thin cell, WEPL 5: 150 MeV has 10.8 cm left (used), 175 MeV
        // 15.6 and 200 MeV 21 (both above the maximum of 11).
        for e in [150.0, 175.0, 200.0] {
            fill(&mut ev, e, (0.5, 0.5), 5.0, 40);
        }
        // A thick cell, WEPL 17: 150 MeV does not get through (it reports
        // nonsense there), 175 MeV has 3.6 cm left (used), 200 MeV 9 (used).
        fill(&mut ev, 150.0, (-0.5, 0.5), 15.5, 40);
        fill(&mut ev, 175.0, (-0.5, 0.5), 17.0, 40);
        fill(&mut ev, 200.0, (-0.5, 0.5), 17.0, 40);
        let (kept, energies) = select(&ev, &all(&ev), &cfg, 2).unwrap();
        assert_eq!(energies, 3);
        let used = |thin: bool| -> Vec<i32> {
            let mut e: Vec<i32> = kept
                .iter()
                .filter(|&&i| (ev.x[i as usize] > 0.0) == thin)
                .map(|&i| ev.energy[i as usize] as i32)
                .collect();
            e.sort();
            e.dedup();
            e
        };
        assert_eq!(used(true), [150]);
        assert_eq!(used(false), [175, 200]);
    }

    #[test]
    fn the_lowest_energy_is_the_lowest_whatever_the_order_of_the_scan() {
        // The exception for the lowest energy must not go to whichever
        // energy happens to come first in the file.
        let cfg = config();
        for order in [
            [150.0, 175.0, 200.0],
            [200.0, 150.0, 175.0],
            [175.0, 200.0, 150.0],
        ] {
            let mut ev = Events::default();
            for e in order {
                fill(&mut ev, e, (0.5, 0.5), 1.0, 40); // 14.8 cm left even at 150 MeV
            }
            let (kept, _) = select(&ev, &all(&ev), &cfg, 1).unwrap();
            assert!(!kept.is_empty(), "{order:?}");
            assert!(
                kept.iter().all(|&i| ev.energy[i as usize] == 150.0),
                "{order:?}"
            );
        }
    }
}
