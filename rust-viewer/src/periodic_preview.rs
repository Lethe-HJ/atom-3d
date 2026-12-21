//! Bounded preview sampling of a virtual supercell. No expanded atom array.
use crate::{
    periodic::{PeriodicAtom, PeriodicCell, PeriodicView, ReplicaId},
    stream_scene::{LodRequest, MAX_LOD_ATOMS},
};
use glam::DVec3;

const MIN_DEPTH: f64 = -6.0;
const MAX_DEPTH: f64 = 3.99;

pub fn full_bounds(model: &PeriodicView<'_>) -> Option<[f64; 6]> {
    let points = model.source().positions();
    let first = *points.first()?;
    let (mut lo, mut hi) = points
        .iter()
        .fold((first, first), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
    let [a, b, c] = model.cell().basis();
    for (v, n) in [a, b, c].into_iter().zip(model.grid().repeats()) {
        let translation = v * f64::from(n - 1);
        lo += translation.min(DVec3::ZERO);
        hi += translation.max(DVec3::ZERO);
    }
    Some([lo.x, lo.y, lo.z, hi.x, hi.y, hi.z])
}

pub fn samples(model: &PeriodicView<'_>, request: &LodRequest) -> Vec<PeriodicAtom> {
    let cell = model.cell();
    let mut source_lo = DVec3::splat(f64::INFINITY);
    let mut source_hi = DVec3::splat(f64::NEG_INFINITY);
    for &p in model.source().positions() {
        let Some(f) = cell.cartesian_to_fractional(p) else {
            return Vec::new();
        };
        source_lo = source_lo.min(f);
        source_hi = source_hi.max(f);
    }
    sample_from(
        model.cell(),
        model.grid().repeats(),
        (source_lo, source_hi),
        model.source().len(),
        request,
        |id| model.atom(id),
    )
}

/// Share the bounded draw sampler without forcing an atom copy or a dense
/// scanned bounding box. CIF caches unit-cell fractional bounds per edit.
pub(crate) fn sample_from(
    cell: PeriodicCell,
    dims: [u32; 3],
    (source_lo, source_hi): (DVec3, DVec3),
    per_cell: usize,
    request: &LodRequest,
    mut atom: impl FnMut(ReplicaId) -> Option<PeriodicAtom>,
) -> Vec<PeriodicAtom> {
    let budget = request.budget.min(MAX_LOD_ATOMS);
    if budget == 0
        || !request.center.is_finite()
        || !request.scale.is_finite()
        || request.scale <= 0.0
        || !request.rotation.is_finite()
        || (request.rotation.length_squared() - 1.0).abs() > 0.01
        || !request.half_width.is_finite()
        || !request.half_height.is_finite()
        || request.half_width <= 0.0
        || request.half_height <= 0.0
    {
        return Vec::new();
    }
    let inv = request.rotation.conjugate().as_dquat();
    let half_w = f64::from(request.half_width);
    let half_h = f64::from(request.half_height);
    let mut view_lo = DVec3::splat(f64::INFINITY);
    let mut view_hi = DVec3::splat(f64::NEG_INFINITY);
    for x in [-half_w, half_w] {
        for y in [-half_h, half_h] {
            for z in [MIN_DEPTH, MAX_DEPTH] {
                let world = request.center + (inv * DVec3::new(x, y, z)) / request.scale;
                let Some(f) = cell.cartesian_to_fractional(world) else {
                    return Vec::new();
                };
                view_lo = view_lo.min(f);
                view_hi = view_hi.max(f);
            }
        }
    }
    let min = (view_lo - source_hi - DVec3::splat(1.0e-8)).ceil();
    let max = (view_hi - source_lo + DVec3::splat(1.0e-8)).floor();
    let mut starts = [0; 3];
    let mut spans = [0; 3];
    for i in 0..3 {
        let start = min[i].max(0.0);
        let end = max[i].min(f64::from(dims[i] - 1));
        if end < start {
            return Vec::new();
        }
        starts[i] = start as u32;
        spans[i] = end as u32 - starts[i] + 1;
    }
    let per_cell = per_cell as u64;
    let width = u64::from(spans[0]);
    let plane = width * u64::from(spans[1]);
    let total = plane * u64::from(spans[2]) * per_cell;
    let budget = budget as u64;
    let slots = total.min(budget);
    let mut out = Vec::with_capacity(slots as usize);
    for slot in 0..slots {
        // One result per disjoint stratum keeps the sample spread across the
        // entire virtual range even when early cells are all visible.
        let start = (u128::from(slot) * u128::from(total) / u128::from(slots)) as u64;
        let end = (u128::from(slot + 1) * u128::from(total) / u128::from(slots)) as u64;
        let extent = end - start;
        let jitter = slot.wrapping_mul(0x9e3779b97f4a7c15).rotate_left(17) % extent;
        for attempt in 0..extent.min(3) {
            let offset = (u128::from(jitter)
                + u128::from(attempt) * u128::from((extent / 3).max(1)))
                % u128::from(extent);
            let index = start + offset as u64;
            let cell_index = index / per_cell;
            let image = [
                starts[0] + (cell_index % width) as u32,
                starts[1] + (cell_index % plane / width) as u32,
                starts[2] + (cell_index / plane) as u32,
            ];
            let id = ReplicaId {
                source_index: (index % per_cell) as usize,
                image,
            };
            let Some(atom) = atom(id) else {
                continue;
            };
            let view =
                request.rotation.as_dquat() * ((atom.point - request.center) * request.scale);
            if view.x.abs() <= half_w
                && view.y.abs() <= half_h
                && (MIN_DEPTH..=MAX_DEPTH).contains(&view.z)
            {
                out.push(atom);
                break;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::structure::parse_crystal_json;
    use glam::Quat;

    #[test]
    fn skewed_supercell_uses_bounded_visible_virtual_addresses() {
        let s = parse_crystal_json(
            r#"{"lattice":{"matrix":[[2,0,0],[1,3,0],[-1,1,4]]},
          "sites":[{"xyz":[0.4,0.2,0.1],"species":[{"element":"Fe","occu":1.0}]}]}"#,
        )
        .unwrap();
        let model = PeriodicView::new(&s, [220, 220, 220], 20_000_000).unwrap();
        assert_eq!(model.atom_count(), 10_648_000);
        let bounds = full_bounds(&model).unwrap();
        assert!(bounds[0] < 0.0 && bounds[5] > 800.0);

        let target = model
            .atom(ReplicaId {
                source_index: 0,
                image: [50, 51, 52],
            })
            .unwrap();
        let query = LodRequest {
            center: target.point,
            scale: 1.0,
            rotation: Quat::IDENTITY,
            half_width: 0.1,
            half_height: 0.1,
            budget: 32,
        };
        let subset = samples(&model, &query);
        assert!(subset
            .iter()
            .any(|x| x.id == target.id && x.point == target.point));
        assert!(!subset.is_empty() && subset.len() <= 32);
    }
}
