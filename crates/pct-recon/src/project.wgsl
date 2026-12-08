// Forward and back projection along the tracks of a block, on the GPU.
//
// One invocation per track. The walk through the grid is `Grid::walk` of
// grid.rs, operation for operation in single precision: both have to see
// the same voxels. A back projection adds fixed-point numbers (64-bit
// integers of a power-of-two scale, see project.rs) with two 32-bit atomic
// additions and a carry: integer sums do not depend on the order in which
// the tracks arrive.

struct Params {
    nx: i32,
    ny: i32,
    nz: i32,
    // Tracks of this chunk.
    tracks: u32,
    pixel: f32,
    xlow: f32,
    ylow: f32,
    zlow: f32,
    uni: f32,
    // Fixed-point scale of a back projection.
    scale: f32,
    // cm per unit of a stored point.
    unit: f32,
    // 1: weight along the track; 2: values of 1 (the weights).
    flags: u32,
    // Workgroups along x of the dispatch.
    groups_x: u32,
    pad0: u32,
    pad1: u32,
    pad2: u32,
};

@group(0) @binding(0) var<uniform> prm: Params;
// The points of track k are start[k] .. start[k + 1].
@group(0) @binding(1) var<storage, read> start: array<u32>;
// Three 16-bit signed numbers per point, two to a word, low half first.
@group(0) @binding(2) var<storage, read> pts: array<u32>;
// Whether the voxels of column (x, z) are solved: index x * nz + z.
@group(0) @binding(3) var<storage, read> mask: array<u32>;
@group(0) @binding(4) var<storage, read> field: array<f32>;
// Per track: the forward projection, or the values to back-project.
@group(0) @binding(5) var<storage, read_write> vals: array<f32>;
// Per track: the number of solved voxels; 0 = none, or dropped.
@group(0) @binding(6) var<storage, read_write> counts: array<u32>;
// Per voxel: low and high word of the fixed-point sum.
@group(0) @binding(7) var<storage, read_write> acc: array<atomic<u32>>;

const NUDGE_ZONE: f32 = 0.00001;
const NUDGE: f32 = 0.0001;
const FAR: f32 = 1000000.0;

const MODE_COUNT: u32 = 0u;
const MODE_FORWARD: u32 = 1u;
const MODE_BACKWARD: u32 = 2u;

fn half(h: u32) -> f32 {
    let w = pts[h >> 1u];
    let shift = (h & 1u) * 16u;
    let v = bitcast<i32>(w << (16u - shift)) >> 16u;
    return f32(v) * prm.unit;
}

struct Cell {
    p: f32,
    k: i32,
};

fn cell(p_in: f32, low: f32) -> Cell {
    var p = p_in;
    var k = i32(floor((p - low) / prm.pixel));
    let from_edge = p - (low + f32(k) * prm.pixel);
    if (from_edge > prm.pixel - NUDGE_ZONE) {
        p += NUDGE;
        k += 1;
    } else if (from_edge < NUDGE_ZONE) {
        p += NUDGE;
    }
    return Cell(p, k);
}

fn solved(x: i32, y: i32, z: i32) -> bool {
    if (x < 0 || x >= prm.nx || y < 0 || y >= prm.ny || z < 0 || z >= prm.nz) {
        return false;
    }
    return mask[u32(x * prm.nz + z)] != 0u;
}

fn to_edge(d: i32, a: f32, b: f32, k: i32, low: f32, dist: f32) -> f32 {
    if (d < 0) {
        return dist * (a - (low + prm.pixel * f32(k))) / (a - b);
    } else if (d > 0) {
        return dist * (low + prm.pixel * f32(k + 1) - a) / (b - a);
    }
    return FAR;
}

// Add the fixed-point number x (an integer value, |x| < 2^62) to voxel v.
fn add_fixed(v: u32, x_in: f32) {
    let x = round(x_in);
    var lo: u32;
    var hi: u32;
    if (abs(x) < 2147483648.0) {
        let xi = i32(x);
        lo = bitcast<u32>(xi);
        hi = select(0u, 0xffffffffu, xi < 0);
    } else {
        let h = floor(x * 2.3283064365386963e-10);
        lo = u32(x - h * 4294967296.0);
        hi = bitcast<u32>(i32(h));
    }
    if (lo == 0u && hi == 0u) {
        return;
    }
    let old = atomicAdd(&acc[2u * v], lo);
    let carry = select(0u, 1u, old + lo < old);
    let up = hi + carry;
    if (up != 0u) {
        atomicAdd(&acc[2u * v + 1u], up);
    }
}

struct Walk {
    count: u32,
    sum: f32,
    ok: bool,
};

fn visit(mode: u32, w: ptr<function, Walk>, v: i32, chord: f32, value: f32, n: u32) {
    if (mode == MODE_FORWARD) {
        (*w).sum += chord * field[u32(v)];
    } else if (mode == MODE_BACKWARD) {
        var c = prm.uni * chord * value;
        if ((prm.flags & 1u) != 0u) {
            c *= 1.0 - f32((*w).count) / f32(n);
        }
        add_fixed(u32(v), c * prm.scale);
    }
    (*w).count += 1u;
}

fn walk(t: u32, mode: u32, value: f32, n: u32) -> Walk {
    var w = Walk(0u, 0.0, true);
    let a = start[t];
    let b = start[t + 1u];
    if (b - a < 2u) {
        return w;
    }
    if (b - a == 2u) {
        var same = true;
        for (var c = 0u; c < 3u; c++) {
            if (abs(half(3u * (a + 1u) + c) - half(3u * a + c)) >= 0.000001) {
                same = false;
            }
        }
        if (same) {
            return w;
        }
    }
    let cx = cell(half(3u * a), prm.xlow);
    let cy = cell(half(3u * a + 1u), prm.ylow);
    let cz = cell(half(3u * a + 2u), prm.zlow);
    var x1 = cx.p;
    var y1 = cy.p;
    var z1 = cz.p;
    var ix = cx.k;
    var iy = cy.k;
    var iz = cz.k;
    let col = prm.ny * prm.nz;
    var inside = solved(ix, iy, iz);
    var current = ix * col + iy * prm.nz + iz;
    var chord: f32 = 0.0;

    for (var k = a + 1u; k < b; k++) {
        let qx = cell(half(3u * k), prm.xlow);
        let qy = cell(half(3u * k + 1u), prm.ylow);
        let qz = cell(half(3u * k + 2u), prm.zlow);
        let x2 = qx.p;
        let y2 = qy.p;
        let z2 = qz.p;
        var dx = qx.k - ix;
        var dy = qy.k - iy;
        var dz = qz.k - iz;
        let ex = x2 - x1;
        let ey = y2 - y1;
        let ez = z2 - z1;
        var dist = sqrt(ex * ex + ey * ey + ez * ez);

        loop {
            if (dx == 0 && dy == 0 && dz == 0) {
                break;
            }
            let tx = to_edge(dx, x1, x2, ix, prm.xlow, dist);
            let ty = to_edge(dy, y1, y2, iy, prm.ylow, dist);
            let tz = to_edge(dz, z1, z2, iz, prm.zlow, dist);
            var fac: f32;
            if (tx <= ty && tx <= tz) {
                chord += tx;
                fac = tx / dist;
                if (dx > 0) {
                    ix += 1;
                    dx -= 1;
                } else if (dx < 0) {
                    ix -= 1;
                    dx += 1;
                } else {
                    w.ok = false;
                    return w;
                }
            } else if (ty <= tx && ty <= tz) {
                chord += ty;
                fac = ty / dist;
                if (dy > 0) {
                    iy += 1;
                    dy -= 1;
                } else if (dy < 0) {
                    iy -= 1;
                    dy += 1;
                } else {
                    w.ok = false;
                    return w;
                }
            } else {
                chord += tz;
                fac = tz / dist;
                if (dz > 0) {
                    iz += 1;
                    dz -= 1;
                } else if (dz < 0) {
                    iz -= 1;
                    dz += 1;
                } else {
                    w.ok = false;
                    return w;
                }
            }
            x1 += fac * (x2 - x1);
            y1 += fac * (y2 - y1);
            z1 += fac * (z2 - z1);
            dist *= 1.0 - fac;

            if (inside) {
                visit(mode, &w, current, chord, value, n);
            }
            if (iy < 0 || iy >= prm.ny) {
                w.ok = false;
                return w;
            }
            inside = solved(ix, iy, iz);
            current = ix * col + iy * prm.nz + iz;
            chord = 0.0;
        }
        chord += dist;
        x1 = x2;
        y1 = y2;
        z1 = z2;
    }
    if (inside) {
        visit(mode, &w, current, chord, value, n);
    }
    return w;
}

fn track(gid: vec3<u32>) -> u32 {
    return gid.y * prm.groups_x * 64u + gid.x;
}

@compute @workgroup_size(64)
fn count(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = track(gid);
    if (t >= prm.tracks) {
        return;
    }
    let w = walk(t, MODE_COUNT, 0.0, 0u);
    counts[t] = select(0u, w.count, w.ok);
}

@compute @workgroup_size(64)
fn forward(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = track(gid);
    if (t >= prm.tracks) {
        return;
    }
    let n = counts[t];
    if (n == 0u) {
        vals[t] = 0.0;
        return;
    }
    let w = walk(t, MODE_FORWARD, 0.0, n);
    vals[t] = prm.uni * w.sum;
}

@compute @workgroup_size(64)
fn backward(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = track(gid);
    if (t >= prm.tracks) {
        return;
    }
    let n = counts[t];
    if (n == 0u) {
        return;
    }
    var value = 1.0;
    if ((prm.flags & 2u) == 0u) {
        value = vals[t];
    }
    _ = walk(t, MODE_BACKWARD, value, n);
}
