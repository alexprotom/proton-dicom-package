//! Where a proton was in the image plane: its most likely path between the
//! two trackers, as `Radiograph_MLP.C` and its helpers (`EntryExit.C`,
//! `MLI.C`, `MLP_plane.C`, `SigmaMatrix.C`, `K_to_R.C`, `R_to_K.C`) compute it.
//!
//! The object is not known - a radiograph is all there is - so it is taken
//! as a slab of water as thick as the proton's WEPL, centred on
//! `object_centre`. The proton enters the slab on the straight line from the
//! beam source through its upstream hit, scatters inside (Gaussian multiple
//! scattering, Penfold's most-likely-path formalism), and leaves towards its
//! downstream hit. All lengths are in cm, energies in MeV, z along the beam.
//!
//! Nothing here reads a file or keeps state: pure functions of numbers, so
//! every event can be computed on any thread.

use crate::range_table::RANGE_CM;

/// Radiation length of water, cm.
const RADIATION_LENGTH_CM: f64 = 36.1;
/// The 13.6 MeV of the multiple-scattering formula (Highland).
const SCATTERING_ENERGY_MEV: f64 = 13.6;
/// Below this WEPL (cm) there is no object to speak of: the path is the
/// straight line between the two hits.
const MIN_OBJECT_WEPL_CM: f64 = 0.1;
/// How close (cm) to the faces of the slab the image plane may be and still
/// count as being inside it.
const FACE_MARGIN_CM: f64 = 0.001;

/// Highest energy of the range table, MeV.
pub const MAX_ENERGY_MEV: f64 = (RANGE_CM.len() - 1) as f64;

/// Range in water (cm) of a proton of `energy` MeV; `None` outside the
/// table (0 to 330 MeV) and for anything that is not a number.
pub fn range_of(energy: f64) -> Option<f64> {
    if !(0.0..=MAX_ENERGY_MEV).contains(&energy) {
        return None;
    }
    // One row per MeV: the row below is the integer part.
    let i = (energy as usize).min(RANGE_CM.len() - 2);
    let f = energy - i as f64;
    Some(RANGE_CM[i] + (RANGE_CM[i + 1] - RANGE_CM[i]) * f)
}

/// Energy (MeV) of a proton that still has `range` cm of water to go;
/// `None` when it has none left (it stopped) or more than the table holds.
pub fn energy_at(range: f64) -> Option<f64> {
    let last = RANGE_CM.len() - 1;
    if range.is_nan() || range <= 0.0 || range > RANGE_CM[last] {
        return None;
    }
    // First row with a range of at least `range`: 1..=last, as row 0 is 0.
    let i = RANGE_CM.partition_point(|r| *r < range);
    let (lo, hi) = (RANGE_CM[i - 1], RANGE_CM[i]);
    Some((i - 1) as f64 + (range - lo) / (hi - lo))
}

/// The beam, the trackers and the particle, as the path needs them.
#[derive(Debug, Clone, Copy)]
pub struct Setup {
    /// Distance of the virtual source of the horizontal / vertical scanning
    /// magnet from the origin.
    pub source_x: f64,
    pub source_y: f64,
    /// z of the layer that measures x / y in the upstream tracker.
    pub upstream_zx: f64,
    pub upstream_zy: f64,
    /// The same for the downstream tracker.
    pub downstream_zx: f64,
    pub downstream_zy: f64,
    /// Rest energy of the particle, MeV.
    pub rest_energy: f64,
    /// z of the image plane.
    pub plane: f64,
    /// z of the middle of the object.
    pub object_centre: f64,
}

/// One particle: where it hit the two trackers.
#[derive(Debug, Clone, Copy)]
pub struct Hits {
    pub xu: f64,
    pub yu: f64,
    pub xd: f64,
    pub yd: f64,
}

/// What became of a particle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Path {
    /// x and y in the image plane.
    At(f64, f64),
    /// Its WEPL is not below its range: it would have stopped in the object
    /// and cannot have been measured behind it.
    BeyondRange,
    /// The numbers do not give a position (a degenerate geometry).
    NotFinite,
}

/// Symmetric 2 x 2 matrix `[[a, b], [b, c]]` of position and angle.
#[derive(Debug, Clone, Copy)]
struct Sym {
    a: f64,
    b: f64,
    c: f64,
}

/// The inverse of the scattering covariance matrix collected between the
/// depths `from` and `to` (cm of path in the slab) by a particle that
/// enters the slab with `range_in` cm of range left. `density` is the WEPL
/// per cm of path, 1 for water. The integrals over 1 / (p v)^2 are taken by
/// Simpson's rule on the two ends and the middle, as in `SigmaMatrix.C`.
///
/// `None`: the particle has no energy left somewhere on the way.
fn inverse_scattering(
    from: f64,
    to: f64,
    range_in: f64,
    density: f64,
    rest_energy: f64,
) -> Option<Sym> {
    let middle = (from + to) / 2.0;
    let h = (to - from) / 6.0;
    // 1 / (p v)^2 at a depth.
    let weight = |depth: f64| {
        let e = energy_at(range_in - depth * density)?;
        let pv = (e + 2.0 * rest_energy) * e / (e + rest_energy);
        Some(1.0 / (pv * pv))
    };
    let (fa, fb, fc) = (weight(from)?, weight(to)?, weight(middle)?);

    let log_term = 1.0 + 0.038 * ((to - from) / RADIATION_LENGTH_CM).ln();
    let term =
        SCATTERING_ENERGY_MEV * SCATTERING_ENERGY_MEV / RADIATION_LENGTH_CM * log_term * log_term;

    // Angle variance, covariance and position variance at `to`: the weight
    // times (to - depth)^0, ^1, ^2. At `to` itself the lever arm is zero.
    let angle = term * h * (fa + 4.0 * fc + fb);
    let (la, lc) = (to - from, to - middle);
    let covariance = term * h * (fa * la + 4.0 * fc * lc);
    let position = term * h * (fa * la * la + 4.0 * fc * lc * lc);

    // Invert [[position, covariance], [covariance, angle]].
    let det = position * angle - covariance * covariance;
    if det == 0.0 || !det.is_finite() {
        return None;
    }
    Some(Sym {
        a: angle / det,
        b: -covariance / det,
        c: position / det,
    })
}

/// Where a particle most likely left the slab (`MLI.C`), given where it
/// entered (`x0`, `y0` at `z0`) and where it hit the downstream tracker.
/// Returns x and y at the exit face `z2`.
fn exit_point(
    s: &Setup,
    (x0, y0, z0): (f64, f64, f64),
    z2: f64,
    hits: &Hits,
    range_in: f64,
) -> Option<(f64, f64)> {
    let tan_x = x0 / (s.source_x + z0);
    let tan_y = y0 / (s.source_y + z0);
    let (theta_x, theta_y) = (tan_x.atan(), tan_y.atan());
    let depth = z2 - z0;
    let path = depth * (1.0 + tan_x * tan_x + tan_y * tan_y).sqrt();
    let sigma = inverse_scattering(0.0, path, range_in, 1.0, s.rest_energy)?;

    // Two estimates of the exit point - the entry carried forward and the
    // downstream hit carried back, both along the entry direction - weighted
    // by how much the scattering in the slab lets each of them be off.
    let weighted = |p0: f64, theta: f64, hit: f64, to_tracker: f64| {
        let c1 = (sigma.a * to_tracker - sigma.b) * to_tracker;
        let c2 = sigma.c - sigma.b * to_tracker;
        (c1 * (p0 + theta * depth) + c2 * (hit - theta * to_tracker)) / (c1 + c2)
    };
    Some((
        weighted(x0, theta_x, hits.xd, s.downstream_zx - z2),
        weighted(y0, theta_y, hits.yd, s.downstream_zy - z2),
    ))
}

/// The slab a particle crossed (`EntryExit.C` without a hull): entered on
/// the line from the source through its upstream hit, left at its most
/// likely exit point (`MLI.C`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slab {
    /// Entry point, on the upstream face of the slab.
    pub x0: f64,
    pub y0: f64,
    pub z0: f64,
    /// Exit point, on the downstream face.
    pub x2: f64,
    pub y2: f64,
    pub z2: f64,
}

/// How a particle went through the object.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Crossing {
    /// Its WEPL is too small for an object to speak of: a straight line
    /// from one hit to the other.
    Straight,
    Slab(Slab),
}

/// Whether and where the particle crossed the object: a slab of water as
/// thick as its WEPL along its path, centred on `s.object_centre`.
///
/// `range_in` is the range the particle has left when it reaches the
/// object, `wepl` what the object took of it. The error is what becomes of
/// a particle without a path: [`Path::BeyondRange`] or [`Path::NotFinite`].
pub fn crossing(s: &Setup, hits: &Hits, range_in: f64, wepl: f64) -> Result<Crossing, Path> {
    // A hit that is not a number has no path. Said here, before it turns
    // up further down as an energy that cannot be looked up.
    if ![hits.xu, hits.yu, hits.xd, hits.yd]
        .iter()
        .all(|v| v.is_finite())
    {
        return Err(Path::NotFinite);
    }
    if wepl < MIN_OBJECT_WEPL_CM {
        return Ok(Crossing::Straight);
    }
    // The last point of the slab has to be reached with energy to spare.
    if wepl.is_nan() || range_in.is_nan() || range_in <= wepl {
        return Err(Path::BeyondRange);
    }

    // Direction from the source through the upstream hit, and the slab of
    // water it meets: `wepl` long along the path, centred on the object.
    let tan_x = hits.xu / (s.source_x + s.upstream_zx);
    let tan_y = hits.yu / (s.source_y + s.upstream_zy);
    let slant = (1.0 + tan_x * tan_x + tan_y * tan_y).sqrt();
    let dz = wepl / slant;
    let z0 = s.object_centre - 0.5 * dz;
    let z2 = z0 + dz;
    let x0 = hits.xu + tan_x * (z0 - s.upstream_zx);
    let y0 = hits.yu + tan_y * (z0 - s.upstream_zy);

    let Some((x2, y2)) = exit_point(s, (x0, y0, z0), z2, hits, range_in) else {
        return Err(Path::BeyondRange);
    };
    Ok(Crossing::Slab(Slab {
        x0,
        y0,
        z0,
        x2,
        y2,
        z2,
    }))
}

/// x and y at depth `z` of the straight line from one hit to the other.
pub fn straight_at(s: &Setup, hits: &Hits, z: f64) -> (f64, f64) {
    let tan_x = (hits.xd - hits.xu) / (s.downstream_zx - s.upstream_zx);
    let tan_y = (hits.yd - hits.yu) / (s.downstream_zy - s.upstream_zy);
    (
        hits.xu + tan_x * (z - s.upstream_zx),
        hits.yu + tan_y * (z - s.upstream_zy),
    )
}

/// `Path::At`, when both are numbers.
fn at(x: f64, y: f64) -> Path {
    if x.is_finite() && y.is_finite() {
        Path::At(x, y)
    } else {
        Path::NotFinite
    }
}

/// Position of the particle in the image plane.
///
/// `range_in` is the range the particle has left when it reaches the
/// object, `wepl` what the object took of it.
pub fn position_in_plane(s: &Setup, hits: &Hits, range_in: f64, wepl: f64) -> Path {
    match crossing(s, hits, range_in, wepl) {
        Err(path) => path,
        Ok(Crossing::Straight) => {
            // Nothing in the way: straight from one hit to the other. (The
            // macro takes this line at the object centre; taken at the image
            // plane it is the same point whenever the two coincide, and the
            // right one when they do not.)
            let (x, y) = straight_at(s, hits, s.plane);
            at(x, y)
        }
        Ok(Crossing::Slab(slab)) => slab_position(s, hits, &slab, range_in, wepl),
    }
}

/// Directions in which a particle enters and leaves its slab, as tangents:
/// from the source through the entry point, and from the exit point to the
/// downstream hit.
struct Directions {
    tan_x0: f64,
    tan_y0: f64,
    tan_x2: f64,
    tan_y2: f64,
}

impl Directions {
    fn of(s: &Setup, hits: &Hits, slab: &Slab) -> Directions {
        Directions {
            tan_x0: slab.x0 / (s.source_x + slab.z0),
            tan_y0: slab.y0 / (s.source_y + slab.z0),
            tan_x2: (hits.xd - slab.x2) / (s.downstream_zx - slab.z2),
            tan_y2: (hits.yd - slab.y2) / (s.downstream_zy - slab.z2),
        }
    }
}

/// `MLP_plane.C`: the most likely position in the image plane of a
/// particle that crossed `slab`.
pub fn slab_position(s: &Setup, hits: &Hits, slab: &Slab, range_in: f64, wepl: f64) -> Path {
    let Slab {
        x0,
        y0,
        z0,
        x2,
        y2,
        z2,
    } = *slab;
    let d = Directions::of(s, hits, slab);
    if s.plane < z0 + FACE_MARGIN_CM {
        // In front of the object: still on the line from the source.
        return at(
            x0 * (s.source_x + s.plane) / (s.source_x + z0),
            y0 * (s.source_y + s.plane) / (s.source_y + z0),
        );
    }
    if s.plane >= z2 - FACE_MARGIN_CM {
        // Behind it: already on the line to the downstream hit.
        return at(
            x2 + (s.plane - z2) * d.tan_x2,
            y2 + (s.plane - z2) * d.tan_y2,
        );
    }
    inside(s, slab, &d, range_in, wepl, s.plane)
}

/// The most likely position at depth `plane` inside the slab, given entry
/// and exit, each with its direction, and the scattering before and after
/// the plane.
fn inside(s: &Setup, slab: &Slab, d: &Directions, range_in: f64, wepl: f64, plane: f64) -> Path {
    let Slab {
        x0,
        y0,
        z0,
        x2,
        y2,
        z2,
    } = *slab;
    let dz1 = plane - z0;
    let dz2 = z2 - plane;
    let path = (z2 - z0) * (1.0 + d.tan_x0 * d.tan_x0 + d.tan_y0 * d.tan_y0).sqrt();
    let density = wepl / path;
    let d1 = path * (dz1 / (z2 - z0));
    let (Some(s1), Some(s2)) = (
        inverse_scattering(0.0, d1, range_in, density, s.rest_energy),
        inverse_scattering(d1, path, range_in, density, s.rest_energy),
    ) else {
        return Path::BeyondRange;
    };

    // With R0 = [[1, dz1], [0, 1]] and R1 = [[1, dz2], [0, 1]]:
    //   (s1 + R1' s2 R1) (position, angle)' = s1 R0 (entry)' + R1' s2 (exit)'
    // R1' s2, written out:
    let (r10, r11) = (dz2 * s2.a + s2.b, dz2 * s2.b + s2.c);
    // The left-hand matrix, s1 + R1' s2 R1 (symmetric):
    let (ma, mb, mc) = (s1.a + s2.a, s1.b + r10, s1.c + r10 * dz2 + r11);
    let det = ma * mc - mb * mb;
    if det == 0.0 || !det.is_finite() {
        return Path::NotFinite;
    }
    let solve = |p0: f64, theta0: f64, p2: f64, theta2: f64| {
        let forward = p0 + dz1 * theta0;
        let v0 = s1.a * forward + s1.b * theta0 + s2.a * p2 + s2.b * theta2;
        let v1 = s1.b * forward + s1.c * theta0 + r10 * p2 + r11 * theta2;
        (mc * v0 - mb * v1) / det
    };
    at(
        solve(x0, d.tan_x0.atan(), x2, d.tan_x2.atan()),
        solve(y0, d.tan_y0.atan(), y2, d.tan_y2.atan()),
    )
}

/// Depths (cm) closer than this to the exit face get no point of their own
/// in [`mlp_steps`], as in `MLP_Calc.C`.
const STEP_MARGIN_CM: f64 = 0.001;

/// `MLP_Calc.C`: the most likely path inside the slab, one point every
/// `step` cm of depth from the entry face - `z0 + step`, `z0 + 2 step`, ...
/// as long as the exit face is more than 0.001 cm further. The points are
/// appended to `out` as `[x, y, z]`; none for a slab thinner than a step.
///
/// The direction of entry is that of the line from the source through the
/// entry point, as in `MLP_plane.C` (`Save_MLP_steps.C` divides the entry
/// point by the distance of the source from the *tracker* instead, which
/// tilts the direction by a few per cent).
pub fn mlp_steps(
    s: &Setup,
    hits: &Hits,
    slab: &Slab,
    range_in: f64,
    wepl: f64,
    step: f64,
    out: &mut Vec<[f64; 3]>,
) -> Result<(), Path> {
    let steps = ((slab.z2 - slab.z0 - STEP_MARGIN_CM) / step).floor();
    if steps.is_nan() || steps < 1.0 {
        return Ok(());
    }
    let d = Directions::of(s, hits, slab);
    for j in 1..=steps as u64 {
        let z = slab.z0 + j as f64 * step;
        match inside(s, slab, &d, range_in, wepl, z) {
            Path::At(x, y) => out.push([x, y, z]),
            other => return Err(other),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> Setup {
        Setup {
            source_x: 660.0,
            source_y: 730.0,
            upstream_zx: -28.6,
            upstream_zy: -29.4,
            downstream_zx: 29.1,
            downstream_zy: 28.9,
            rest_energy: 938.272,
            plane: 0.0,
            object_centre: 0.0,
        }
    }

    /// The hits of a particle that flies straight from the source through
    /// (`x`, `y`) in the plane z = 0.
    fn straight(s: &Setup, x: f64, y: f64) -> Hits {
        let at = |source: f64, p: f64, z: f64| p * (source + z) / source;
        Hits {
            xu: at(s.source_x, x, s.upstream_zx),
            yu: at(s.source_y, y, s.upstream_zy),
            xd: at(s.source_x, x, s.downstream_zx),
            yd: at(s.source_y, y, s.downstream_zy),
        }
    }

    fn close(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    #[test]
    fn the_range_table_grows_with_the_energy() {
        assert_eq!(RANGE_CM[0], 0.0);
        assert!(RANGE_CM.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn range_and_energy_are_inverse_to_each_other() {
        // Rows of the table and points between them.
        assert_eq!(range_of(100.0), Some(RANGE_CM[100]));
        assert_eq!(range_of(330.0), Some(RANGE_CM[330]));
        assert_eq!(range_of(0.0), Some(0.0));
        let half = range_of(100.5).unwrap();
        assert!(close(half, (RANGE_CM[100] + RANGE_CM[101]) / 2.0, 1e-12));
        for e in [0.3, 1.0, 37.25, 100.0, 229.999, 300.0, 330.0] {
            let back = energy_at(range_of(e).unwrap()).unwrap();
            assert!(close(back, e, 1e-9), "{e} -> {back}");
        }
        // About 7.7 cm at 100 MeV and 26 cm at 200 MeV, as every table says.
        assert!(close(range_of(100.0).unwrap(), 7.72, 0.01));
        assert!(close(range_of(200.0).unwrap(), 25.96, 0.1));
    }

    #[test]
    fn nothing_outside_the_range_table_has_a_value() {
        for e in [-1.0, 330.0001, 1e9, f64::NAN, f64::INFINITY] {
            assert_eq!(range_of(e), None, "{e}");
        }
        for r in [0.0, -0.5, RANGE_CM[330] + 1e-6, f64::NAN, f64::INFINITY] {
            assert_eq!(energy_at(r), None, "{r}");
        }
        assert!(energy_at(1e-9).unwrap() > 0.0);
    }

    #[test]
    fn the_inverse_scattering_matrix_is_the_inverse_of_the_integrals() {
        let (from, to, range_in, rest) = (2.0, 9.0, 20.0, 938.272);
        let s = inverse_scattering(from, to, range_in, 1.0, rest).unwrap();

        // The same integrals with many steps instead of Simpson's three
        // points: within a few per cent, and the matrix times its inverse
        // is the unit matrix.
        let n = 20_000;
        let (mut angle, mut cov, mut pos) = (0.0, 0.0, 0.0);
        for i in 0..n {
            let depth = from + (to - from) * (i as f64 + 0.5) / n as f64;
            let e = energy_at(range_in - depth).unwrap();
            let pv = (e + 2.0 * rest) * e / (e + rest);
            let w = (to - from) / n as f64 / (pv * pv);
            angle += w;
            cov += w * (to - depth);
            pos += w * (to - depth) * (to - depth);
        }
        let log_term = 1.0 + 0.038 * ((to - from) / 36.1f64).ln();
        let k = 13.6 * 13.6 / 36.1 * log_term * log_term;
        let (angle, cov, pos) = (k * angle, k * cov, k * pos);
        // The inverse of the inverse is the covariance matrix again.
        let det = s.a * s.c - s.b * s.b;
        let (angle_s, cov_s, pos_s) = (s.a / det, -s.b / det, s.c / det);
        assert!(close(angle_s / angle, 1.0, 0.02), "{}", angle_s / angle);
        assert!(close(cov_s / cov, 1.0, 0.02), "{}", cov_s / cov);
        assert!(close(pos_s / pos, 1.0, 0.02), "{}", pos_s / pos);

        // Scattering angle of some mrad after 7 cm of water at ~150 MeV.
        let sigma_theta = angle_s.sqrt();
        assert!((0.005..0.03).contains(&sigma_theta), "{sigma_theta}");
    }

    #[test]
    fn a_particle_that_stops_inside_has_no_scattering_matrix() {
        assert!(inverse_scattering(0.0, 10.0, 10.0, 1.0, 938.272).is_none());
        assert!(inverse_scattering(0.0, 10.0, 10.5, 1.0, 938.272).is_some());
    }

    #[test]
    fn a_straight_track_is_found_where_it_went() {
        // A particle that is not scattered at all goes through the plane on
        // the line from the source - whatever its WEPL, wherever the plane.
        // To a few micrometres: the formalism is one of small angles, in
        // which an angle and its tangent are the same thing.
        let range_in = range_of(200.0).unwrap();
        for (x, y) in [(0.0, 0.0), (3.2, -1.7), (-15.0, 12.5)] {
            for wepl in [0.05, 0.5, 5.0, 20.0, 25.5] {
                for plane in [-14.0, -3.0, 0.0, 2.5, 14.0] {
                    let mut s = setup();
                    s.plane = plane;
                    let hits = straight(&setup(), x, y);
                    let Path::At(px, py) = position_in_plane(&s, &hits, range_in, wepl) else {
                        panic!("no position for ({x}, {y}), WEPL {wepl}, plane {plane}");
                    };
                    let ex = x * (s.source_x + plane) / s.source_x;
                    let ey = y * (s.source_y + plane) / s.source_y;
                    assert!(
                        close(px, ex, 1e-3) && close(py, ey, 1e-3),
                        "({x}, {y}), WEPL {wepl}, plane {plane}: ({px}, {py}) != ({ex}, {ey})"
                    );
                }
            }
        }
    }

    #[test]
    fn a_scattered_track_lies_between_the_two_straight_guesses() {
        // Downstream hit 1 cm off the straight line: the particle was
        // deflected in the object. In the middle of the object it is
        // somewhere between "not deflected yet" and "on the line of the
        // two hits".
        let s = setup();
        let range_in = range_of(200.0).unwrap();
        let mut hits = straight(&s, 2.0, -1.0);
        hits.xd += 1.0;
        let Path::At(x, y) = position_in_plane(&s, &hits, range_in, 15.0) else {
            panic!("no position");
        };
        let chord = hits.xu
            + (hits.xd - hits.xu) * (0.0 - s.upstream_zx) / (s.downstream_zx - s.upstream_zx);
        assert!(x > 2.0 + 1e-3 && x < chord - 1e-3, "{x} not in 2..{chord}");
        // y was not deflected and stays where it was.
        assert!(close(y, -1.0, 1e-6), "{y}");

        // The same deflection without an object is a straight line.
        let Path::At(x, _) = position_in_plane(&s, &hits, range_in, 0.01) else {
            panic!("no position");
        };
        assert!(close(x, chord, 1e-12), "{x} != {chord}");
    }

    #[test]
    fn the_position_is_continuous_across_the_faces_of_the_slab() {
        // In front of, inside and behind the slab three formulas apply;
        // where they meet they have to agree.
        let range_in = range_of(200.0).unwrap();
        let mut hits = straight(&setup(), 4.0, 3.0);
        hits.xd += 0.6;
        hits.yd -= 0.4;
        let wepl = 10.0;
        let slant = {
            let s = setup();
            let tx = hits.xu / (s.source_x + s.upstream_zx);
            let ty = hits.yu / (s.source_y + s.upstream_zy);
            (1.0 + tx * tx + ty * ty).sqrt()
        };
        let half = 0.5 * wepl / slant;
        for face in [-half, half] {
            let at = |plane: f64| {
                let mut s = setup();
                s.plane = plane;
                match position_in_plane(&s, &hits, range_in, wepl) {
                    Path::At(x, y) => (x, y),
                    other => panic!("{other:?} at {plane}"),
                }
            };
            let (a, b) = (at(face - 0.002), at(face + 0.002));
            assert!(
                close(a.0, b.0, 1e-3) && close(a.1, b.1, 1e-3),
                "{a:?} and {b:?} around {face}"
            );
        }
    }

    #[test]
    fn a_wepl_at_or_beyond_the_range_is_refused() {
        let s = setup();
        let hits = straight(&s, 1.0, 1.0);
        let range_in = range_of(100.0).unwrap();
        assert_eq!(
            position_in_plane(&s, &hits, range_in, range_in),
            Path::BeyondRange
        );
        assert_eq!(
            position_in_plane(&s, &hits, range_in, range_in + 3.0),
            Path::BeyondRange
        );
        assert_eq!(
            position_in_plane(&s, &hits, range_in, f64::NAN),
            Path::BeyondRange
        );
        assert!(matches!(
            position_in_plane(&s, &hits, range_in, range_in - 0.01),
            Path::At(..)
        ));
    }

    #[test]
    fn numbers_that_are_no_position_are_reported_as_such() {
        let s = setup();
        let mut hits = straight(&s, 1.0, 1.0);
        hits.xd = f64::INFINITY;
        let range_in = range_of(100.0).unwrap();
        assert_eq!(position_in_plane(&s, &hits, range_in, 5.0), Path::NotFinite);
        assert_eq!(position_in_plane(&s, &hits, range_in, 0.0), Path::NotFinite);
    }

    #[test]
    fn the_slab_is_as_thick_as_the_wepl_and_centred_on_the_object() {
        let s = setup();
        let range_in = range_of(200.0).unwrap();
        let hits = straight(&s, 0.0, 0.0);
        let Ok(Crossing::Slab(slab)) = crossing(&s, &hits, range_in, 12.0) else {
            panic!("no slab");
        };
        assert!(close(slab.z0, -6.0, 1e-12) && close(slab.z2, 6.0, 1e-12));
        assert!(close(slab.x0, 0.0, 1e-12) && close(slab.x2, 0.0, 1e-12));
        // Almost no WEPL: no object, a straight line.
        assert_eq!(crossing(&s, &hits, range_in, 0.05), Ok(Crossing::Straight));
        assert_eq!(
            crossing(&s, &hits, range_in, range_in),
            Err(Path::BeyondRange)
        );
    }

    #[test]
    fn the_mlp_steps_are_the_positions_in_planes_at_those_depths() {
        let mut s = setup();
        let range_in = range_of(200.0).unwrap();
        let mut hits = straight(&s, 2.0, -1.0);
        hits.xd += 0.8;
        hits.yd -= 0.3;
        let Ok(Crossing::Slab(slab)) = crossing(&s, &hits, range_in, 15.0) else {
            panic!("no slab");
        };
        let mut steps = Vec::new();
        mlp_steps(&s, &hits, &slab, range_in, 15.0, 1.0, &mut steps).unwrap();
        // 15 cm of depth (a little less along z): a point every cm, none on
        // the exit face.
        let depth = slab.z2 - slab.z0;
        assert_eq!(steps.len(), ((depth - 0.001) / 1.0).floor() as usize);
        for p in &steps {
            s.plane = p[2];
            let Path::At(x, y) = slab_position(&s, &hits, &slab, range_in, 15.0) else {
                panic!("no position at {}", p[2]);
            };
            assert!(close(x, p[0], 1e-12) && close(y, p[1], 1e-12), "{p:?}");
        }
        // The path bends from the entry towards the exit.
        assert!(steps.first().unwrap()[0] < steps.last().unwrap()[0]);
        // A slab thinner than a step has no point inside.
        mlp_steps(&s, &hits, &slab, range_in, 15.0, 20.0, &mut steps).unwrap();
        assert_eq!(steps.len(), ((depth - 0.001) / 1.0).floor() as usize);
    }
}
