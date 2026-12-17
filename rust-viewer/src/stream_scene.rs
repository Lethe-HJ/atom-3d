//! Worker-owned exact atom storage and bounded, view-dependent display snapshots.
use crate::structure::Element;
use glam::{DVec3, Quat};

const LEAF_CAP: usize = 256;
const MAX_SPLIT_SCAN: usize = 4 * LEAF_CAP;
const MAX_NODES: usize = 32_768;
const MIN_HALF: f64 = 1.0e-7;
const ROW_BLOCK: usize = 32_768;
pub const MAX_LOD_ATOMS: usize = 65_536;
// View translates rotated Z by -4 and uses orthographic near=.01 and far=10.
const MIN_SCENE_Z: f64 = -6.0;
const MAX_SCENE_Z: f64 = 3.99;

#[derive(Clone, Copy, Debug)]
pub struct LodAtom {
    pub id: u32,
    pub point: DVec3,
    pub element: Element,
}

pub struct LodRequest {
    /// Display-space transform is (point - center) * scale, before rotation.
    pub center: DVec3,
    pub scale: f64,
    pub rotation: Quat,
    pub half_width: f32,
    pub half_height: f32,
    pub budget: usize,
}

/// Fixed-size blocks avoid doubling the canonical-coordinate allocation near 10M rows.
struct RowBlock {
    points: Vec<DVec3>,
    elements: Vec<Element>,
    ids: Vec<u32>,
}

impl RowBlock {
    fn new() -> Self {
        Self {
            points: Vec::with_capacity(ROW_BLOCK),
            elements: Vec::with_capacity(ROW_BLOCK),
            ids: Vec::with_capacity(ROW_BLOCK),
        }
    }
}

enum Entries {
    Leaf(Vec<u32>),
    Branch(Box<[u32; 8]>),
}

struct Node {
    min: DVec3,
    max: DVec3,
    representative: u32,
    entries: Entries,
}

impl Node {
    fn empty() -> Self {
        Self {
            min: DVec3::splat(f64::INFINITY),
            max: DVec3::splat(f64::NEG_INFINITY),
            representative: u32::MAX,
            entries: Entries::Leaf(Vec::new()),
        }
    }

    fn include(&mut self, row: u32, point: DVec3) {
        if self.representative == u32::MAX {
            self.representative = row;
        }
        self.min = self.min.min(point);
        self.max = self.max.max(point);
    }
}

/// An adaptive octree in the original scientific coordinate system. Root growth adds a
/// parent instead of moving or re-encoding existing coordinates. At the node cap, leaves
/// keep all rows, but a snapshot still examines only a bounded sample of dense leaves.
pub struct StreamScene {
    blocks: Vec<RowBlock>,
    len: u32,
    nodes: Vec<Node>,
    root: u32,
    center: DVec3,
    half: f64,
}

impl Default for StreamScene {
    fn default() -> Self {
        Self::new()
    }
}

impl StreamScene {
    pub fn new() -> Self {
        Self {
            blocks: Vec::new(),
            len: 0,
            nodes: Vec::new(),
            root: 0,
            center: DVec3::ZERO,
            half: 0.5,
        }
    }

    fn point(&self, row: u32) -> DVec3 {
        let i = row as usize;
        self.blocks[i / ROW_BLOCK].points[i % ROW_BLOCK]
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn len(&self) -> u32 {
        self.len
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn bounds(&self) -> (DVec3, DVec3) {
        let root = &self.nodes[self.root as usize];
        (root.min, root.max)
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn replace_row(&mut self, row: u32, point: DVec3, element: Element) {
        let i = row as usize;
        let block = &mut self.blocks[i / ROW_BLOCK];
        block.points[i % ROW_BLOCK] = point;
        block.elements[i % ROW_BLOCK] = element;
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn rebuild_index(&mut self) {
        // Reuse the canonical row blocks. Only recreate tree nodes/leaf IDs.
        self.nodes.clear();
        self.root = 0;
        self.center = DVec3::ZERO;
        self.half = 0.5;
        for row in 0..self.len {
            self.insert(row, self.point(row));
        }
    }

    pub(crate) fn atom(&self, row: u32) -> LodAtom {
        let i = row as usize;
        let block = &self.blocks[i / ROW_BLOCK];
        let slot = i % ROW_BLOCK;
        LodAtom {
            id: block.ids[slot],
            point: block.points[slot],
            element: block.elements[slot],
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn bond_atoms(&self) -> Vec<crate::bonds::BondAtom> {
        (0..self.len)
            .map(|i| {
                let atom = self.atom(i);
                debug_assert_eq!(atom.id, i);
                crate::bonds::BondAtom {
                    point: atom.point,
                    element: atom.element,
                }
            })
            .collect()
    }

    fn children(&mut self) -> Box<[u32; 8]> {
        let first = self.nodes.len() as u32;
        self.nodes.extend((0..8).map(|_| Node::empty()));
        Box::new(std::array::from_fn(|i| first + i as u32))
    }

    pub fn push(&mut self, id: u32, point: DVec3, element: Element) {
        // Validated by the XYZ decoder; this bound also caps root growth.
        assert!(point.is_finite() && point.abs().max_element() <= 1.0e12);
        if self.len as usize % ROW_BLOCK == 0 {
            self.blocks.push(RowBlock::new());
        }
        let rows = self.blocks.last_mut().expect("one row block");
        rows.points.push(point);
        rows.elements.push(element);
        rows.ids.push(id);
        let row = self.len;
        self.len += 1;
        self.insert(row, point);
    }

    fn insert(&mut self, row: u32, point: DVec3) {
        if row == 0 {
            self.nodes.push(Node::empty());
            // Coarse rounding gives nonzero headroom in all directions.
            self.center = point.floor() + DVec3::splat(0.5);
        }
        while (point - self.center).abs().max_element() > self.half {
            let previous = self.root;
            let direction = octant(point, self.center);
            self.center += octant_offset(direction, self.half);
            self.half *= 2.0;
            let first = self.nodes.len() as u32;
            // Reuse the previous root in its corresponding octant; do not leave
            // an orphan node. At most ~42 extra parents are possible at ±1e12 Å.
            let mut children = Box::new([previous; 8]);
            for slot in 0..8 {
                if slot != (direction ^ 7) {
                    children[slot] = self.nodes.len() as u32;
                    self.nodes.push(Node::empty());
                }
            }
            self.root = first + 7;
            let old = &self.nodes[previous as usize];
            self.nodes.push(Node {
                min: old.min,
                max: old.max,
                representative: old.representative,
                entries: Entries::Branch(children),
            });
        }

        let (mut node, mut center, mut half) = (self.root, self.center, self.half);
        loop {
            let room = self.nodes.len() + 8 <= MAX_NODES;
            let here = &mut self.nodes[node as usize];
            here.include(row, point);
            let slot = octant(point, center);
            let next = match &here.entries {
                Entries::Branch(children) => Some(children[slot]),
                Entries::Leaf(rows)
                    if room
                        && half > MIN_HALF
                        && (LEAF_CAP..MAX_SPLIT_SCAN).contains(&rows.len())
                        && here.min != here.max =>
                {
                    let children = self.children();
                    let child = children[slot];
                    let lookup = *children;
                    let Entries::Leaf(rows) = std::mem::replace(
                        &mut self.nodes[node as usize].entries,
                        Entries::Branch(children),
                    ) else {
                        unreachable!("only leaves split");
                    };
                    for old in rows {
                        let old_point = self.point(old);
                        let entry = &mut self.nodes[lookup[octant(old_point, center)] as usize];
                        entry.include(old, old_point);
                        let Entries::Leaf(ref mut leaf) = entry.entries else {
                            unreachable!("new children start as leaves");
                        };
                        leaf.push(old);
                    }
                    Some(child)
                }
                Entries::Leaf(_) => None,
            };
            if let Some(child) = next {
                half *= 0.5;
                center += octant_offset(slot, half);
                node = child;
            } else {
                let Entries::Leaf(ref mut rows) = self.nodes[node as usize].entries else {
                    unreachable!("only leaves contain rows");
                };
                rows.push(row);
                return;
            }
        }
    }

    pub fn snapshot(&self, request: &LodRequest) -> Vec<LodAtom> {
        let budget = request.budget.min(MAX_LOD_ATOMS);
        let Some(frustum) = Frustum::new(request) else {
            return Vec::new();
        };
        if self.len == 0 || budget == 0 {
            return Vec::new();
        }
        let footprint = (0.5 / (budget as f64).sqrt()).clamp(1.0 / 512.0, 1.0 / 12.0);
        let mut pending = vec![self.root];
        let mut visible = Vec::new();
        while let Some(node) = pending.pop() {
            let n = &self.nodes[node as usize];
            if n.representative == u32::MAX {
                continue;
            }
            let Some((inside, size)) = frustum.bounds(n.min, n.max) else {
                continue;
            };
            match &n.entries {
                Entries::Branch(children) if !inside || size > footprint => {
                    pending.extend(children.iter().rev());
                }
                Entries::Branch(_) => {
                    visible.push((Bucket::Representative(n.representative), true))
                }
                Entries::Leaf(rows) => visible.push((Bucket::Leaf(rows), inside)),
            }
        }

        // Keep octants spatially distributed when there are more visible cells
        // than drawing slots. Each remaining cell gets a fair share; small cells
        // surrender unused slots instead of wasting the total point budget.
        if visible.len() > budget {
            let n = visible.len();
            visible = (0..budget)
                .map(|ix| visible[spread(ix, n, budget)])
                .collect();
        }
        let mut lo = 0usize;
        let mut hi = budget + 1;
        while hi - lo > 1 {
            let mid = (lo + hi) / 2;
            let used: usize = visible
                .iter()
                .map(|(bucket, _)| bucket.len().min(mid))
                .sum();
            if used <= budget {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let used: usize = visible.iter().map(|(bucket, _)| bucket.len().min(lo)).sum();
        let mut spare = budget - used;
        // Inspect every edge row on a small scene. The fixed allowance avoids
        // holes at deep zoom without removing the cap for multi-million rows.
        let fine_edges = visible
            .iter()
            .filter(|(_, inside)| !inside)
            .map(|(bucket, _)| bucket.len())
            .sum::<usize>()
            <= 8_192;
        let mut result = Vec::with_capacity(used.min(self.len as usize));
        for (bucket, inside) in visible {
            let extra = usize::from(spare > 0 && bucket.len() > lo);
            spare -= extra;
            let quota = bucket.len().min(lo) + extra;
            match bucket {
                Bucket::Representative(row) if quota > 0 => result.push(self.atom(row)),
                Bucket::Representative(_) => {}
                Bucket::Leaf(rows) => {
                    // More candidates at viewport edges. This is bounded at
                    // 4× the output budget plus the small exact-edge allowance.
                    let probes = if inside || quota == 0 {
                        quota
                    } else if fine_edges {
                        rows.len()
                    } else {
                        (quota * 4).min(rows.len())
                    };
                    let mut accepted = 0;
                    for i in 0..probes {
                        let row = rows[spread(i, rows.len(), probes)];
                        if inside || frustum.contains(self.point(row)) {
                            result.push(self.atom(row));
                            accepted += 1;
                            if accepted == quota {
                                break;
                            }
                        }
                    }
                }
            }
        }
        result.sort_unstable_by_key(|a| a.id);
        result
    }
}

#[derive(Clone, Copy)]
enum Bucket<'a> {
    Representative(u32),
    Leaf(&'a [u32]),
}

impl Bucket<'_> {
    fn len(self) -> usize {
        match self {
            Self::Representative(_) => 1,
            Self::Leaf(rows) => rows.len(),
        }
    }
}

fn spread(i: usize, len: usize, slots: usize) -> usize {
    // 64-bit so this remains correct for >10M rows in wasm32.
    (((2 * i as u64 + 1) * len as u64) / (2 * slots as u64)) as usize
}

fn octant(point: DVec3, center: DVec3) -> usize {
    usize::from(point.x >= center.x)
        | (usize::from(point.y >= center.y) << 1)
        | (usize::from(point.z >= center.z) << 2)
}

fn octant_offset(slot: usize, half: f64) -> DVec3 {
    let dir = |bit: usize| {
        if slot & (1usize << bit) == 0 {
            -half
        } else {
            half
        }
    };
    DVec3::new(dir(0), dir(1), dir(2))
}

struct Frustum {
    center: DVec3,
    right: DVec3,
    up: DVec3,
    depth: DVec3,
    half_width: f64,
    half_height: f64,
}

impl Frustum {
    fn new(request: &LodRequest) -> Option<Self> {
        let norm = request.rotation.length_squared();
        if !request.center.is_finite()
            || !norm.is_finite()
            || norm < f32::EPSILON
            || !request.scale.is_finite()
            || request.scale <= 0.0
            || !request.half_width.is_finite()
            || request.half_width <= 0.0
            || !request.half_height.is_finite()
            || request.half_height <= 0.0
        {
            return None;
        }
        let inverse = request.rotation.normalize().conjugate();
        Some(Self {
            center: request.center,
            right: (inverse * glam::Vec3::X).as_dvec3() * request.scale,
            up: (inverse * glam::Vec3::Y).as_dvec3() * request.scale,
            depth: (inverse * glam::Vec3::Z).as_dvec3() * request.scale,
            half_width: f64::from(request.half_width),
            half_height: f64::from(request.half_height),
        })
    }

    fn contains(&self, point: DVec3) -> bool {
        let delta = point - self.center;
        delta.dot(self.right).abs() <= self.half_width
            && delta.dot(self.up).abs() <= self.half_height
            && (MIN_SCENE_Z..=MAX_SCENE_Z).contains(&delta.dot(self.depth))
    }

    fn bounds(&self, min: DVec3, max: DVec3) -> Option<(bool, f64)> {
        let center = ((min + max) * 0.5) - self.center;
        let span = (max - min) * 0.5;
        let x = center.dot(self.right).abs();
        let y = center.dot(self.up).abs();
        let z = center.dot(self.depth);
        let rx = span.dot(self.right.abs());
        let ry = span.dot(self.up.abs());
        let rz = span.dot(self.depth.abs());
        // Conservative cull at a numerically borderline edge.
        if x > self.half_width + rx + 1.0e-8
            || y > self.half_height + ry + 1.0e-8
            || z + rz < MIN_SCENE_Z - 1.0e-8
            || z - rz > MAX_SCENE_Z + 1.0e-8
        {
            return None;
        }
        Some((
            x + rx <= self.half_width
                && y + ry <= self.half_height
                && z - rz >= MIN_SCENE_Z
                && z + rz <= MAX_SCENE_Z,
            (rx / self.half_width).max(ry / self.half_height),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(budget: usize) -> LodRequest {
        LodRequest {
            center: DVec3::ZERO,
            scale: 1.0,
            rotation: Quat::IDENTITY,
            half_width: 1.0,
            half_height: 1.0,
            budget,
        }
    }

    #[test]
    fn preserves_exact_original_row_despite_root_growth_and_rotation() {
        let mut s = StreamScene::new();
        let c = Element::parse("C").unwrap();
        s.push(42, DVec3::new(0.1, 0.2, 0.3), c);
        s.push(17, DVec3::new(-1.0e12, 1.0e12, 0.0), c);
        s.push(8, DVec3::new(0.0, 2.0, 0.0), c);
        let a = s.snapshot(&req(9));
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].id, 42);
        assert_eq!(a[0].point, DVec3::new(0.1, 0.2, 0.3));
        let view = LodRequest {
            rotation: Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
            ..req(9)
        };
        assert_eq!(
            s.snapshot(&view).iter().map(|a| a.id).collect::<Vec<_>>(),
            [8, 42]
        );
    }

    #[test]
    fn excludes_atoms_beyond_near_or_far_planes() {
        let mut scene = StreamScene::new();
        let element = Element::parse("C").unwrap();
        for (id, z) in [-6.01, -6.0, 0.0, 3.99, 3.991].into_iter().enumerate() {
            scene.push(id as u32, DVec3::new(0.0, 0.0, z), element);
        }
        assert_eq!(
            scene
                .snapshot(&req(5))
                .iter()
                .map(|a| a.id)
                .collect::<Vec<_>>(),
            [1, 2, 3]
        );
    }

    #[test]
    fn viewport_culls_and_zoom_uses_budget_for_visible_rows() {
        let mut s = StreamScene::new();
        let c = Element::parse("Au").unwrap();
        for id in 0..4096u32 {
            let x = f64::from(id % 64) / 32.0 - 1.0;
            let y = f64::from(id / 64) / 32.0 - 1.0;
            s.push(id, DVec3::new(x, y, 0.0), c);
        }
        let ids = |r: &LodRequest| s.snapshot(r).iter().map(|a| a.id).collect::<Vec<_>>();
        let overview = ids(&req(64));
        assert_eq!(overview.len(), 64);
        assert_eq!(overview, ids(&req(64)));
        let detail = LodRequest {
            half_width: 0.07,
            half_height: 0.07,
            ..req(64)
        };
        let zoom = s.snapshot(&detail);
        assert_eq!(zoom.len(), 25);
        assert!(zoom
            .iter()
            .all(|a| a.point.x.abs() <= 0.07 && a.point.y.abs() <= 0.07));
        assert!(zoom.iter().filter(|a| overview.contains(&a.id)).count() < zoom.len());
    }

    #[test]
    fn dense_overflow_and_u32_arithmetic_are_bounded() {
        let mut s = StreamScene::new();
        let c = Element::parse("C").unwrap();
        for id in 0..90_000u32 {
            s.push(id, DVec3::ZERO, c);
        }
        let a = s.snapshot(&req(700));
        assert_eq!(a.len(), 700);
        assert!(a.windows(2).all(|w| w[0].id < w[1].id));
        assert!(a[699].id > 89_800 && a[0].id < 100);
        assert_eq!(spread(65_535, 20_000_000, 65_536), 19_999_847);
    }

    #[test]
    #[ignore = "allocates about 350 MB; native component stress test, not browser acceptance"]
    fn ten_million_native_spatial_rows() {
        let mut scene = StreamScene::new();
        let element = Element::parse("Au").unwrap();
        let start = std::time::Instant::now();
        // Deliberately interleave all regions rather than reading spatially sorted data.
        let coord = |i: u32, mult: u32| f64::from(i.wrapping_mul(mult) % 65_521) / 32_761.0 - 1.0;
        for id in 0..10_000_000u32 {
            scene.push(
                id,
                DVec3::new(
                    coord(id, 67_537),
                    coord(id, 10_180_499),
                    coord(id, 1_145_201_847),
                ),
                element,
            );
        }
        assert_eq!(scene.len, 10_000_000);
        assert!(scene.nodes.len() <= MAX_NODES + 8 * 43);
        let build = start.elapsed();
        let start = std::time::Instant::now();
        let sample = scene.snapshot(&req(MAX_LOD_ATOMS));
        assert_eq!(sample.len(), MAX_LOD_ATOMS);
        assert!(sample.windows(2).all(|a| a[0].id < a[1].id));
        assert!(sample.iter().all(|a| {
            a.point
                == DVec3::new(
                    coord(a.id, 67_537),
                    coord(a.id, 10_180_499),
                    coord(a.id, 1_145_201_847),
                )
        }));
        eprintln!(
            "native 10M spatial rows: build {:?}, snapshot {:?}, {} nodes",
            build,
            start.elapsed(),
            scene.nodes.len(),
        );
    }
}
