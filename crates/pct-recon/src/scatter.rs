//! Multiple-Coulomb-scattering model and most-likely-path (MLP) formulas of
//! `SigmaMatrix.C`, `MLI.C`, `MLP_plane.C` and `MLP_Calc.C`: the MLP
//! formalism of Schulte et al. / Penfold's thesis (sec. 8.4) with the Highland
//! formula integrated by Simpson's rule over the path through the object.
//!
//! Depths `a`, `b` are path lengths (cm) along the track; `density` is the
//! mean RSP along the track, so that `depth * density` is the water-equivalent
//! depth used to look up the residual energy.

use crate::geometry::Geometry;
use crate::range::RangeTable;

/// Proton rest energy (MeV).
pub const PROTON_MASS_MEV: f64 = 938.272;
/// Radiation length of water (cm).
pub const X0_WATER_CM: f64 = 36.1;
/// E0^2 / X0 of the Highland formula with E0 = 13.6 MeV.
const HIGHLAND_C1: f64 = 5.1235;

/// A 2 x 2 matrix, row-major.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mat2(pub [[f64; 2]; 2]);

impl Mat2 {
    pub fn identity() -> Mat2 {
        Mat2([[1.0, 0.0], [0.0, 1.0]])
    }
    /// Drift over a distance `dz`: position += angle * dz.
    pub fn drift(dz: f64) -> Mat2 {
        Mat2([[1.0, dz], [0.0, 1.0]])
    }
    pub fn transpose(&self) -> Mat2 {
        let m = self.0;
        Mat2([[m[0][0], m[1][0]], [m[0][1], m[1][1]]])
    }
    pub fn inverse(&self) -> Mat2 {
        let m = self.0;
        let det = m[0][0] * m[1][1] - m[0][1] * m[1][0];
        Mat2([
            [m[1][1] / det, -m[0][1] / det],
            [-m[1][0] / det, m[0][0] / det],
        ])
    }
    pub fn mul(&self, o: &Mat2) -> Mat2 {
        let a = self.0;
        let b = o.0;
        Mat2([
            [
                a[0][0] * b[0][0] + a[0][1] * b[1][0],
                a[0][0] * b[0][1] + a[0][1] * b[1][1],
            ],
            [
                a[1][0] * b[0][0] + a[1][1] * b[1][0],
                a[1][0] * b[0][1] + a[1][1] * b[1][1],
            ],
        ])
    }
    pub fn add(&self, o: &Mat2) -> Mat2 {
        let a = self.0;
        let b = o.0;
        Mat2([
            [a[0][0] + b[0][0], a[0][1] + b[0][1]],
            [a[1][0] + b[1][0], a[1][1] + b[1][1]],
        ])
    }
    pub fn mul_vec(&self, v: [f64; 2]) -> [f64; 2] {
        let a = self.0;
        [
            a[0][0] * v[0] + a[0][1] * v[1],
            a[1][0] * v[0] + a[1][1] * v[1],
        ]
    }
}

/// `SigmaMatrix`: the inverse of the scattering covariance matrix (position,
/// angle) accumulated between depths `a` and `b` along the track for a proton
/// entering the object with energy `e0`.
pub fn sigma_matrix(rt: &RangeTable, a: f64, b: f64, e0: f64, density: f64) -> Mat2 {
    let c = 0.5 * (a + b);
    let h = (b - a) / 6.0;
    let r0 = rt.k_to_r(e0);
    let ea = rt.r_to_k(r0 - a * density);
    let eb = rt.r_to_k(r0 - b * density);
    let ec = rt.r_to_k(r0 - c * density);
    let ep = PROTON_MASS_MEV;
    let f = |e: f64| ((e + ep) / ((e + 2.0 * ep) * e)).powi(2);
    let mut fa = f(ea);
    let fb = f(eb);
    let mut fc = f(ec);
    let term = HIGHLAND_C1 * (1.0 + 0.038 * ((b - a) / X0_WATER_CM).ln()).powi(2);

    let s11 = term * h * (fa + 4.0 * fc + fb);
    fa *= b - a;
    fc *= b - c;
    let s01 = term * h * (fa + 4.0 * fc);
    fa *= b - a;
    fc *= b - c;
    let s00 = term * h * (fa + 4.0 * fc);

    Mat2([[s00, s01], [s01, s11]]).inverse()
}

/// The most likely position at the plane splitting the object path into
/// `dz1` (from the entry) and `dz2` (to the exit), given the inverse
/// covariances of the two parts and the entry / exit (position, angle) states.
#[allow(clippy::too_many_arguments)]
fn mlp_point(
    dz1: f64,
    dz2: f64,
    sigma_1: &Mat2,
    sigma_2: &Mat2,
    x_in: [f64; 2],
    x_out: [f64; 2],
    y_in: [f64; 2],
    y_out: [f64; 2],
) -> (f64, f64) {
    let r0 = Mat2::drift(dz1);
    let r1 = Mat2::drift(dz2);
    let r1t = r1.transpose();
    let m1 = sigma_1.add(&r1t.mul(sigma_2).mul(&r1)).inverse();
    let s1r0 = sigma_1.mul(&r0);
    let r1ts2 = r1t.mul(sigma_2);
    let fx = {
        let a = s1r0.mul_vec(x_in);
        let b = r1ts2.mul_vec(x_out);
        m1.mul_vec([a[0] + b[0], a[1] + b[1]])
    };
    let fy = {
        let a = s1r0.mul_vec(y_in);
        let b = r1ts2.mul_vec(y_out);
        m1.mul_vec([a[0] + b[0], a[1] + b[1]])
    };
    (fx[0], fy[0])
}

/// `MLI`: the most likely exit point (x2, y2) at depth `z2`, from the entry
/// point (x0, y0, z0) with the divergent-beam direction, the downstream hit
/// (xd, yd) and the scattering inside the object between z0 and z2.
#[allow(clippy::too_many_arguments)]
pub fn mli(
    g: &Geometry,
    rt: &RangeTable,
    x0: f64,
    y0: f64,
    z0: f64,
    z2: f64,
    xd: f64,
    yd: f64,
    e0: f64,
    density: f64,
) -> (f64, f64) {
    let tan_x = x0 / (g.source_distance_x_cm + z0);
    let tan_y = y0 / (g.source_distance_y_cm + z0);
    let theta_x = tan_x.atan();
    let theta_y = tan_y.atan();
    let dz1 = z2 - z0;
    let d1 = dz1 * (1.0 + tan_x * tan_x + tan_y * tan_y).sqrt();
    let s = sigma_matrix(rt, 0.0, d1, e0, density).0;
    let (a1, a2, a3) = (s[0][0], s[0][1], s[1][1]);

    let mut dz2 = g.z_dx() - z2;
    let mut c1 = (a1 * dz2 - a2) * dz2;
    let mut c2 = a3 - a2 * dz2;
    let x2 = (c1 * (x0 + theta_x * dz1) + c2 * (xd - theta_x * dz2)) / (c1 + c2);

    dz2 += g.downstream_plane_gap_cm;
    c1 = (a1 * dz2 - a2) * dz2;
    c2 = a3 - a2 * dz2;
    let y2 = (c1 * (y0 + theta_y * dz1) + c2 * (yd - theta_y * dz2)) / (c1 + c2);
    (x2, y2)
}

/// `MLP_plane`: the most likely (x, y) of the track at the plane z = `plane`.
/// Before the entry (z0) the divergent beam line is used, after the exit (z2)
/// the straight line to the downstream hit, in between the MLP.
#[allow(clippy::too_many_arguments)]
pub fn mlp_plane(
    g: &Geometry,
    rt: &RangeTable,
    x0: f64,
    y0: f64,
    z0: f64,
    x2: f64,
    y2: f64,
    z2: f64,
    xd: f64,
    yd: f64,
    e0: f64,
    wepl: f64,
    plane: f64,
) -> (f64, f64) {
    let sx = g.source_distance_x_cm;
    let sy = g.source_distance_y_cm;
    let tan_x0 = x0 / (sx + z0);
    let tan_y0 = y0 / (sy + z0);
    let tan_x2 = (xd - x2) / (g.z_dx() - z2);
    let tan_y2 = (yd - y2) / (g.z_dy() - z2);

    if plane < z0 + 0.001 {
        (x0 * (sx + plane) / (sx + z0), y0 * (sy + plane) / (sy + z0))
    } else if plane < z2 - 0.001 {
        let dz1 = plane - z0;
        let dz2 = z2 - plane;
        let dz = z2 - z0;
        let sep = dz * (1.0 + tan_x0 * tan_x0 + tan_y0 * tan_y0).sqrt();
        let density = wepl / sep;
        let d1 = sep * (dz1 / dz);
        let sigma_1 = sigma_matrix(rt, 0.0, d1, e0, density);
        let sigma_2 = sigma_matrix(rt, d1, sep, e0, density);
        mlp_point(
            dz1,
            dz2,
            &sigma_1,
            &sigma_2,
            [x0, tan_x0.atan()],
            [x2, tan_x2.atan()],
            [y0, tan_y0.atan()],
            [y2, tan_y2.atan()],
        )
    } else {
        (x2 + (plane - z2) * tan_x2, y2 + (plane - z2) * tan_y2)
    }
}

/// `MLP_Calc`: MLP points at z0 + j * step_length (j = 1 ..) strictly inside
/// the object path, each as `[x, y, z]`. Empty when the path is shorter than
/// a step.
#[allow(clippy::too_many_arguments)]
pub fn mlp_calc(
    rt: &RangeTable,
    x0: f64,
    y0: f64,
    z0: f64,
    theta0_x: f64,
    theta0_y: f64,
    x2: f64,
    y2: f64,
    z2: f64,
    theta2_x: f64,
    theta2_y: f64,
    e0: f64,
    wepl: f64,
    step_length: f64,
) -> Vec<[f64; 3]> {
    let dz = z2 - z0;
    let n_steps = ((dz - 0.001) / step_length).trunc().max(0.0) as usize;
    if n_steps == 0 {
        return Vec::new();
    }
    let sep = dz * (1.0 + theta0_x.tan().powi(2) + theta0_y.tan().powi(2)).sqrt();
    let density = wepl / sep;
    let x_in = [x0, theta0_x];
    let y_in = [y0, theta0_y];
    let x_out = [x2, theta2_x];
    let y_out = [y2, theta2_y];
    let mut out = Vec::with_capacity(n_steps);
    for j in 1..=n_steps {
        let z1 = z0 + j as f64 * step_length;
        let dz1 = z1 - z0;
        let dz2 = z2 - z1;
        let d1 = sep * (dz1 / dz);
        let sigma_1 = sigma_matrix(rt, 0.0, d1, e0, density);
        let sigma_2 = sigma_matrix(rt, d1, sep, e0, density);
        let (x1, y1) = mlp_point(dz1, dz2, &sigma_1, &sigma_2, x_in, x_out, y_in, y_out);
        out.push([x1, y1, z1]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geometry() -> Geometry {
        Geometry {
            source_distance_x_cm: 660.0,
            source_distance_y_cm: 730.0,
            upstream_tracker_z_cm: -26.0,
            downstream_tracker_z_cm: 26.0,
            upstream_plane_gap_cm: -0.8,
            downstream_plane_gap_cm: -0.2,
            upstream_offset_x_cm: 0.0,
            upstream_offset_y_cm: 0.0,
            downstream_offset_x_cm: 0.0,
            downstream_offset_y_cm: 0.0,
            fiber_width_cm: 0.101,
        }
    }

    #[test]
    fn mat2_inverse_and_products() {
        let m = Mat2([[4.0, 7.0], [2.0, 6.0]]);
        let p = m.mul(&m.inverse());
        for i in 0..2 {
            for j in 0..2 {
                let want = if i == j { 1.0 } else { 0.0 };
                assert!((p.0[i][j] - want).abs() < 1e-12);
            }
        }
        assert_eq!(Mat2::drift(3.0).mul_vec([1.0, 2.0]), [7.0, 2.0]);
        assert_eq!(m.transpose().0, [[4.0, 2.0], [7.0, 6.0]]);
    }

    #[test]
    fn scattering_grows_with_depth_and_falls_with_energy() {
        let rt = RangeTable::water();
        // the covariance (inverse of what sigma_matrix returns) of the angle
        let var = |a: f64, b: f64, e: f64| sigma_matrix(&rt, a, b, e, 1.0).inverse().0[1][1];
        assert!(var(0.0, 10.0, 200.0) > var(0.0, 5.0, 200.0));
        assert!(var(0.0, 10.0, 150.0) > var(0.0, 10.0, 230.0));
        // ~ 10 cm of water at 200 MeV: a few mrad of scattering
        let s = var(0.0, 10.0, 200.0).sqrt();
        assert!(s > 0.005 && s < 0.03, "{s}");
        // symmetric, positive definite
        let m = sigma_matrix(&rt, 0.0, 10.0, 200.0, 1.0).0;
        assert_eq!(m[0][1], m[1][0]);
        assert!(m[0][0] > 0.0 && m[1][1] > 0.0);
    }

    #[test]
    fn a_central_straight_track_stays_straight() {
        let g = geometry();
        let rt = RangeTable::water();
        let (x, y) = mlp_plane(
            &g, &rt, 0.0, 0.0, -5.0, 0.0, 0.0, 5.0, 0.0, 0.0, 200.0, 10.0, 0.0,
        );
        assert!(x.abs() < 1e-12 && y.abs() < 1e-12);
        let pts = mlp_calc(
            &rt, 0.0, 0.0, -5.0, 0.0, 0.0, 0.0, 0.0, 5.0, 0.0, 0.0, 200.0, 10.0, 1.0,
        );
        assert_eq!(pts.len(), 9);
        assert_eq!(pts[0][2], -4.0);
        assert!(pts.iter().all(|p| p[0].abs() < 1e-12 && p[1].abs() < 1e-12));
        let (x2, y2) = mli(&g, &rt, 0.0, 0.0, -5.0, 5.0, 0.0, 0.0, 200.0, 1.0);
        assert!(x2.abs() < 1e-12 && y2.abs() < 1e-12);
    }

    #[test]
    fn the_mlp_interpolates_between_entry_and_exit() {
        let g = geometry();
        let rt = RangeTable::water();
        // entry at x = 1 going straight, exit measured at x = 1.2: the MLP in
        // the middle is between the two and close to the straight line
        let (x0, z0, x2, z2) = (1.0, -5.0, 1.2, 5.0);
        let xd = x2 + (x2 - x0) / (z2 - z0) * (g.z_dx() - z2);
        let (xm, _) = mlp_plane(&g, &rt, x0, 0.0, z0, x2, 0.0, z2, xd, 0.0, 200.0, 10.0, 0.0);
        assert!(xm > 1.0 && xm < 1.2, "{xm}");
        // outside the object: straight lines
        let (xb, _) = mlp_plane(
            &g, &rt, x0, 0.0, z0, x2, 0.0, z2, xd, 0.0, 200.0, 10.0, -10.0,
        );
        assert!((xb - x0 * (660.0 - 10.0) / (660.0 - 5.0)).abs() < 1e-12);
        let (xa, _) = mlp_plane(
            &g, &rt, x0, 0.0, z0, x2, 0.0, z2, xd, 0.0, 200.0, 10.0, 10.0,
        );
        assert!((xa - (x2 + 5.0 * (xd - x2) / (g.z_dx() - z2))).abs() < 1e-12);
    }
}
