//! Bounded BVH for a single submitted triangle mesh. Geometry and ray share
//! the renderer's local Cartesian frame. No DOM, GPU or density dependencies.
use glam::{DVec3, Vec3};
use std::mem::size_of;

pub const MAX_SURFACE_PICK_VERTICES: usize = 500_000;
pub const MAX_SURFACE_PICK_TRIANGLES: usize = 500_000;

pub fn surface_pick_fits(vertices: usize, triangles: usize) -> bool {
    vertices <= MAX_SURFACE_PICK_VERTICES && triangles <= MAX_SURFACE_PICK_TRIANGLES
}

const LEAF_SIZE: usize = 8;
const LEAF_FLAG: u32 = 1 << 31;
const STACK_SIZE: usize = 32; // A median split with the cap above needs fewer than 18 levels.

#[derive(Clone, Copy)]
struct Bounds {
    low: Vec3,
    high: Vec3,
}

impl Bounds {
    const EMPTY: Self = Self {
        low: Vec3::INFINITY,
        high: Vec3::NEG_INFINITY,
    };

    fn merge(self, other: Self) -> Self {
        Self {
            low: self.low.min(other.low),
            high: self.high.max(other.high),
        }
    }

    fn entry(self, ray: &Ray, max: f64) -> Option<f64> {
        let mut lo = ray.near;
        let mut hi = max;
        for axis in 0..3 {
            let low = f64::from(self.low[axis]);
            let high = f64::from(self.high[axis]);
            let o = ray.origin[axis];
            if ray.direction[axis] == 0. {
                if o < low || o > high {
                    return None;
                }
            } else {
                let a = (low - o) / ray.direction[axis];
                let b = (high - o) / ray.direction[axis];
                lo = lo.max(a.min(b));
                hi = hi.min(a.max(b));
                if lo > hi {
                    return None;
                }
            }
        }
        Some(lo)
    }
}

#[derive(Clone, Copy)]
struct Node {
    bounds: Bounds,
    first: u32,
    second: u32,
}

struct BuildTriangle {
    bounds: Bounds,
    center: Vec3,
    ordinal: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct Ray {
    origin: DVec3,
    direction: DVec3,
    near: f64,
    far: f64,
    axes: [usize; 3],
    shear: [f64; 2],
}

impl Ray {
    /// Normalize direction so near/far and returned distance are in model units.
    pub fn new(origin: DVec3, direction: DVec3, near: f64, far: f64) -> Option<Self> {
        if !origin.is_finite()
            || !direction.is_finite()
            || !near.is_finite()
            || !far.is_finite()
            || near < 0.
            || far < near
        {
            return None;
        }
        let major = direction.abs().max_element();
        if major == 0. {
            return None;
        }
        let d = direction / major;
        let direction = d / d.length();
        let absolute = direction.abs();
        let z = if absolute.x >= absolute.y && absolute.x >= absolute.z {
            0
        } else if absolute.y >= absolute.z {
            1
        } else {
            2
        };
        let (mut x, mut y) = ((z + 1) % 3, (z + 2) % 3);
        if direction[z] < 0. {
            std::mem::swap(&mut x, &mut y);
        }
        Some(Self {
            origin,
            direction,
            near,
            far,
            axes: [x, y, z],
            shear: [direction[x] / direction[z], direction[y] / direction[z]],
        })
    }

    fn triangle(self, corners: [DVec3; 3], max: f64) -> Option<f64> {
        let [x, y, z] = self.axes;
        let [sx, sy] = self.shear;
        let [a, b, c] = corners.map(|p| p - self.origin);
        // Shear into 2D. An edge shared by adjacent triangles uses the same
        // inputs in opposite order, including when the ray is on the edge.
        let [a2, b2, c2] = [a, b, c].map(|p| [p[x] - sx * p[z], p[y] - sy * p[z]]);
        let u = c2[0] * b2[1] - c2[1] * b2[0];
        let v = a2[0] * c2[1] - a2[1] * c2[0];
        let w = b2[0] * a2[1] - b2[1] * a2[0];
        if (u < 0. || v < 0. || w < 0.) && (u > 0. || v > 0. || w > 0.) {
            return None;
        }
        let det = u + v + w;
        if det == 0. || !det.is_finite() {
            return None; // coplanar, zero-area, or numerically invalid
        }
        let t = ((u / det) * a[z] + (v / det) * b[z] + (w / det) * c[z]) / self.direction[z];
        (t >= self.near && t <= max).then_some(t)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SurfaceHit {
    pub distance: f64,
    pub point: DVec3,
    /// Local triangle ordinal for tests/tie-breaking, not a persistent identity.
    pub triangle: u32,
}

pub struct SurfaceBvh {
    positions: Box<[f32]>,
    indices: Box<[u32]>,
    nodes: Vec<Node>,
    order: Vec<u32>,
}

impl SurfaceBvh {
    pub fn build(positions: Vec<f32>, indices: Vec<u32>) -> Result<Self, &'static str> {
        if positions.len() % 3 != 0
            || indices.len() % 3 != 0
            || !surface_pick_fits(positions.len() / 3, indices.len() / 3)
            || positions.iter().any(|v| !v.is_finite())
            || indices.iter().any(|&i| i as usize >= positions.len() / 3)
        {
            return Err("等值面拾取网格无效或超出索引预算。");
        }
        let pos = |i: u32| Vec3::from_slice(&positions[i as usize * 3..][..3]);
        let count = indices.len() / 3;
        // Round up only to a full balanced-tree slot count, not N-sized
        // maximum allocations. No per-triangle heap objects.
        let reserve = count.div_ceil(LEAF_SIZE).max(1).next_power_of_two() * 2 - 1;
        let mut nodes = Vec::with_capacity(reserve);
        let mut order = Vec::with_capacity(count);
        if count > 0 {
            let mut entries = Vec::with_capacity(count);
            for (ordinal, p) in indices.chunks_exact(3).enumerate() {
                let [a, b, c] = [pos(p[0]), pos(p[1]), pos(p[2])];
                let low = a.min(b).min(c);
                let high = a.max(b).max(c);
                entries.push(BuildTriangle {
                    bounds: Bounds { low, high },
                    center: low * 0.5 + high * 0.5,
                    ordinal: ordinal as u32,
                });
            }
            build_tree(&mut entries, &mut nodes, &mut order);
        }
        Ok(Self {
            positions: positions.into_boxed_slice(),
            indices: indices.into_boxed_slice(),
            nodes,
            order,
        })
    }

    /// Resident buffer storage only; excludes transient mesh construction, the
    /// existing charge grid and allocator overhead.
    pub fn resident_bytes(&self) -> usize {
        self.positions.len() * size_of::<f32>()
            + self.indices.len() * size_of::<u32>()
            + self.nodes.capacity() * size_of::<Node>()
            + self.order.capacity() * size_of::<u32>()
    }

    fn triangle(&self, ordinal: u32) -> [DVec3; 3] {
        let start = ordinal as usize * 3;
        std::array::from_fn(|k| {
            let offset = self.indices[start + k] as usize * 3;
            Vec3::from_slice(&self.positions[offset..][..3]).as_dvec3()
        })
    }

    pub fn nearest(&self, ray: Ray) -> Option<SurfaceHit> {
        let root = self.nodes.first()?.bounds.entry(&ray, ray.far)?;
        let mut stack = [(0u32, 0f64); STACK_SIZE];
        stack[0] = (0, root);
        let mut used = 1;
        let mut best: Option<SurfaceHit> = None;
        while used > 0 {
            used -= 1;
            let (slot, entry) = stack[used];
            let max = best.map_or(ray.far, |b| b.distance);
            if entry > max {
                continue;
            }
            let n = self.nodes[slot as usize];
            if n.first & LEAF_FLAG != 0 {
                let first = (n.first & !LEAF_FLAG) as usize;
                for &ordinal in &self.order[first..first + n.second as usize] {
                    let max = best.map_or(ray.far, |b| b.distance);
                    if let Some(t) = ray.triangle(self.triangle(ordinal), max) {
                        if best.is_none_or(|hit| {
                            t < hit.distance || (t == hit.distance && ordinal < hit.triangle)
                        }) {
                            best = Some(SurfaceHit {
                                distance: t,
                                point: ray.origin + ray.direction * t,
                                triangle: ordinal,
                            });
                        }
                    }
                }
                continue;
            }
            let left = self.nodes[n.first as usize].bounds.entry(&ray, max);
            let right = self.nodes[n.second as usize].bounds.entry(&ray, max);
            // Push far first (LIFO). A balanced depth bound guarantees space.
            let mut pair = [(n.first, left), (n.second, right)];
            if let (Some(l), Some(r)) = (left, right) {
                if l < r {
                    pair.swap(0, 1);
                }
            }
            for (slot, entry) in pair {
                if let Some(t) = entry {
                    stack[used] = (slot, t);
                    used += 1;
                }
            }
        }
        best
    }
}

fn build_tree(entries: &mut [BuildTriangle], nodes: &mut Vec<Node>, order: &mut Vec<u32>) -> u32 {
    let slot = nodes.len();
    let bounds = entries.iter().fold(Bounds::EMPTY, |b, e| b.merge(e.bounds));
    nodes.push(Node {
        bounds,
        first: 0,
        second: 0,
    });
    let (first, second) = if entries.len() <= LEAF_SIZE {
        let first = (order.len() as u32) | LEAF_FLAG;
        order.extend(entries.iter().map(|e| e.ordinal));
        (first, entries.len() as u32)
    } else {
        let mut centers = Bounds::EMPTY;
        for e in entries.iter() {
            centers = centers.merge(Bounds {
                low: e.center,
                high: e.center,
            });
        }
        let span = centers.high - centers.low;
        let axis = if span.x >= span.y && span.x >= span.z {
            0
        } else if span.y >= span.z {
            1
        } else {
            2
        };
        let mid = entries.len() / 2;
        entries.select_nth_unstable_by(mid, |a, b| {
            a.center[axis]
                .total_cmp(&b.center[axis])
                .then(a.ordinal.cmp(&b.ordinal))
        });
        let (left, right) = entries.split_at_mut(mid);
        (
            build_tree(left, nodes, order),
            build_tree(right, nodes, order),
        )
    };
    nodes[slot].first = first;
    nodes[slot].second = second;
    slot as u32
}
