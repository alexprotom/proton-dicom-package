//! `EntryExit`: where a track enters and leaves the object.
//!
//! Without a hull the object is a slab of water-equivalent thickness `wepl`
//! centred on the rotation axis plane `z = zaxis`. With a hull the track is
//! stepped through the hull volume (in the rotated reconstruction frame) to
//! find the entry, and the exit is searched backwards from the far side so
//! that the most likely exit point (`MLI`) falls on the object boundary.

use crate::geometry::Geometry;
use crate::hull::HullVolume;
use crate::range::RangeTable;
use crate::scatter::mli;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EntryExit {
    /// The track missed the object (or has no measurable WEPL); the position
    /// where its straight line crosses the rotation-axis plane.
    NoEntry { x: f64, y: f64 },
    /// Entry point (x0, y0, z0) and most likely exit point (x2, y2, z2).
    Path {
        x0: f64,
        y0: f64,
        z0: f64,
        x2: f64,
        y2: f64,
        z2: f64,
    },
}

/// Straight line through the two tracker hits, at `z = zaxis`.
fn straight_through(g: &Geometry, xu: f64, yu: f64, xd: f64, yd: f64, zaxis: f64) -> EntryExit {
    let tan_x = (xd - xu) / (g.z_dx() - g.z_ux());
    let tan_y = (yd - yu) / (g.z_dy() - g.z_uy());
    EntryExit::NoEntry {
        x: xu + tan_x * (zaxis - g.z_ux()),
        y: yu + tan_y * (zaxis - g.z_uy()),
    }
}

/// Rotate a point of the tracker frame into the reconstruction frame (the
/// object rotates about the y axis through (xaxis, zaxis)).
#[inline]
pub fn to_object_frame(
    x: f64,
    z: f64,
    xaxis: f64,
    zaxis: f64,
    sinth: f64,
    costh: f64,
) -> (f64, f64) {
    (
        (x - xaxis) * costh - (z - zaxis) * sinth,
        (x - xaxis) * sinth + (z - zaxis) * costh,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn entry_exit(
    g: &Geometry,
    rt: &RangeTable,
    hull: Option<&HullVolume>,
    xu: f64,
    yu: f64,
    xd: f64,
    yd: f64,
    e0: f64,
    wepl: f64,
    xaxis: f64,
    zaxis: f64,
    sinth: f64,
    costh: f64,
) -> EntryExit {
    let z_ux = g.z_ux();
    let z_uy = g.z_uy();
    let mut tan_x = xu / (g.source_distance_x_cm + z_ux);
    let mut tan_y = yu / (g.source_distance_y_cm + z_uy);

    let Some(h) = hull else {
        if wepl < 0.1 {
            return straight_through(g, xu, yu, xd, yd, zaxis);
        }
        let dz = wepl / (1.0 + tan_x * tan_x + tan_y * tan_y).sqrt();
        let z0 = zaxis - 0.5 * dz;
        let z2 = z0 + dz;
        let x0 = xu + tan_x * (z0 - z_ux);
        let y0 = yu + tan_y * (z0 - z_uy);
        let (x2, y2) = mli(g, rt, x0, y0, z0, z2, xd, yd, e0, 1.0);
        return EntryExit::Path {
            x0,
            y0,
            z0,
            x2,
            y2,
            z2,
        };
    };

    let ps = h.pixel_size;
    let radius = (-h.xlow()).max(-h.zlow()) + 0.5 * ps;

    // step along the incoming straight line through the hull volume
    let mut z1 = -radius;
    let mut x1 = xu + tan_x * (z1 - z_ux);
    let mut y1 = yu + tan_y * (z1 - z_uy);
    tan_x *= ps;
    tan_y *= ps;

    let mut layer: i32 = -1;
    let mut candidates: Vec<(f64, f64, f64, i32)> = Vec::new();
    while z1 < radius {
        x1 += tan_x;
        y1 += tan_y;
        z1 += ps;
        let (x, z) = to_object_frame(x1, z1, xaxis, zaxis, sinth, costh);
        let Some((ix, iy, iz)) = h.voxel_of(x, y1, z) else {
            continue;
        };
        let l = h.get(ix, iy, iz) as i32;
        if layer == -1 || l < layer {
            layer = l;
            candidates.push((x1, y1, z1, layer));
        }
        if layer == 0 {
            break;
        }
    }
    if layer == -1 {
        return straight_through(g, xu, yu, xd, yd, zaxis);
    }
    layer += 1;
    let Some(&(x0, y0, z0, _)) = candidates.iter().find(|c| c.3 <= layer) else {
        return straight_through(g, xu, yu, xd, yd, zaxis);
    };

    // search the exit from the far side inwards
    tan_x /= ps;
    tan_y /= ps;
    let slant = (1.0 + tan_x * tan_x + tan_y * tan_y).sqrt();
    let mut z2 = radius;
    let (mut x2, mut y2);
    loop {
        let density = wepl / ((z2 - z0) * slant);
        (x2, y2) = mli(g, rt, x0, y0, z0, z2, xd, yd, e0, density);
        let (x, z) = to_object_frame(x2, z2, xaxis, zaxis, sinth, costh);
        match h.voxel_of(x, y2, z) {
            Some((ix, iy, iz)) => {
                if h.get(ix, iy, iz) as i32 <= layer || z2 - z0 < 0.6 {
                    break;
                }
            }
            None => {
                if z2 - z0 < 0.6 {
                    break;
                }
            }
        }
        z2 -= 0.5;
    }
    EntryExit::Path {
        x0,
        y0,
        z0,
        x2,
        y2,
        z2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hull::make_hull;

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
    fn without_a_hull_the_slab_is_centred_on_the_axis_plane() {
        let g = geometry();
        let rt = RangeTable::water();
        let r = entry_exit(
            &g, &rt, None, 0.0, 0.0, 0.0, 0.0, 200.0, 10.0, 0.0, 0.0, 0.0, 1.0,
        );
        match r {
            EntryExit::Path {
                x0,
                y0,
                z0,
                x2,
                y2,
                z2,
            } => {
                assert!((z0 + 5.0).abs() < 1e-12 && (z2 - 5.0).abs() < 1e-12);
                assert!(
                    x0.abs() < 1e-12 && y0.abs() < 1e-12 && x2.abs() < 1e-12 && y2.abs() < 1e-12
                );
            }
            _ => panic!("expected a path"),
        }
        // a shifted axis plane shifts the slab
        match entry_exit(
            &g, &rt, None, 0.0, 0.0, 0.0, 0.0, 200.0, 10.0, 0.0, 2.0, 0.0, 1.0,
        ) {
            EntryExit::Path { z0, z2, .. } => {
                assert!((z0 + 3.0).abs() < 1e-12 && (z2 - 7.0).abs() < 1e-12);
            }
            _ => panic!(),
        }
        // (almost) no WEPL: the straight line through the trackers
        let xu = 1.0;
        let xd = 2.0;
        match entry_exit(
            &g, &rt, None, xu, 0.0, xd, 0.0, 200.0, 0.05, 0.0, 0.0, 0.0, 1.0,
        ) {
            EntryExit::NoEntry { x, y } => {
                let want = xu + (xd - xu) / (g.z_dx() - g.z_ux()) * (0.0 - g.z_ux());
                assert!((x - want).abs() < 1e-12 && y.abs() < 1e-12);
            }
            _ => panic!("expected no entry"),
        }
    }

    #[test]
    fn with_a_hull_the_entry_is_at_the_object_surface() {
        let g = geometry();
        let rt = RangeTable::water();
        // a ball of radius 3 cm in a 10 cm cube of 2 mm voxels
        let n = 50;
        let c = (n as f64 - 1.0) / 2.0;
        let mut rsp = vec![0.0f32; n * n * n];
        for x in 0..n {
            for y in 0..n {
                for z in 0..n {
                    let d =
                        ((x as f64 - c).powi(2) + (y as f64 - c).powi(2) + (z as f64 - c).powi(2))
                            .sqrt();
                    if d <= 15.0 {
                        rsp[(x * n + y) * n + z] = 1.0;
                    }
                }
            }
        }
        let h = make_hull([n, n, n], 0.2, -5.0, &rsp, 0.5);
        // a central track with WEPL 6 cm (the ball's diameter)
        let r = entry_exit(
            &g,
            &rt,
            Some(&h),
            0.0,
            0.0,
            0.0,
            0.0,
            200.0,
            6.0,
            0.0,
            0.0,
            0.0,
            1.0,
        );
        match r {
            EntryExit::Path { z0, z2, x0, y0, .. } => {
                assert!(z0 > -3.6 && z0 < -2.6, "z0 = {z0}");
                assert!(z2 > 2.4 && z2 < 3.6, "z2 = {z2}");
                assert!(x0.abs() < 1e-9 && y0.abs() < 1e-9);
            }
            _ => panic!("expected a path"),
        }
        // a track far outside the volume misses everything
        match entry_exit(
            &g,
            &rt,
            Some(&h),
            20.0,
            0.0,
            20.0,
            0.0,
            200.0,
            6.0,
            0.0,
            0.0,
            0.0,
            1.0,
        ) {
            EntryExit::NoEntry { .. } => {}
            _ => panic!("expected no entry"),
        }
    }
}
