//! Bounded geometry for periodic edges. No chemistry, sampling, or atom copies.
use crate::periodic::{PeriodicCell, ReplicaGrid, ReplicaId};
use glam::DVec3;

const MAX_TRIALS_PER_PAIR: u32 = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NeighborError {
    InvalidCoordinates,
    InvalidCutoff,
    NumericalRange,
    ImageBudget,
    SiteBudget,
    EdgeBudget,
}

/// Translation-invariant, undirected identity. The shift is from the first
/// base record's image to the second's; it is never an index into a draw list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PeriodicEdge {
    sites: [usize; 2],
    shift: [i32; 3],
}

impl PeriodicEdge {
    pub fn new(mut sites: [usize; 2], mut shift: [i32; 3]) -> Option<Self> {
        if shift.contains(&i32::MIN) || (sites[0] == sites[1] && shift == [0; 3]) {
            return None;
        }
        if sites[0] > sites[1] || (sites[0] == sites[1] && shift < [0; 3]) {
            sites.swap(0, 1);
            shift = shift.map(|n| -n);
        }
        Some(Self { sites, shift })
    }

    pub fn sites(self) -> [usize; 2] {
        self.sites
    }

    pub fn shift(self) -> [i32; 3] {
        self.shift
    }

    /// Resolve one edge when both atoms lie in this finite repeated box.
    /// Never wrap at the display boundary or substitute a different image.
    /// The caller still decides whether both endpoints are in the draw list.
    pub fn interior(self, grid: ReplicaGrid, first_image: [u32; 3]) -> Option<[ReplicaId; 2]> {
        grid.index(first_image)?;
        let mut second_image = [0; 3];
        for axis in 0..3 {
            second_image[axis] =
                u32::try_from(i64::from(first_image[axis]) + i64::from(self.shift[axis])).ok()?;
        }
        grid.index(second_image)?;
        Some([
            ReplicaId {
                source_index: self.sites[0],
                image: first_image,
            },
            ReplicaId {
                source_index: self.sites[1],
                image: second_image,
            },
        ])
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeometricNeighbor {
    pub edge: PeriodicEdge,
    pub distance_angstrom: f64,
}

/// Construct once per cell and cutoff. Spatial indexing and chemistry choose
/// which base-record pairs to query; this API does not scan an atom array.
pub struct NeighborGeometry {
    cell: PeriodicCell,
    pbc: [bool; 3],
    cutoff: f64,
    widths: [f64; 3],
}

fn norm(v: DVec3) -> f64 {
    v.x.hypot(v.y).hypot(v.z)
}

impl NeighborGeometry {
    pub fn new(cell: PeriodicCell, pbc: [bool; 3], cutoff: f64) -> Result<Self, NeighborError> {
        if !cutoff.is_finite() || cutoff <= 0.0 {
            return Err(NeighborError::InvalidCutoff);
        }
        // Cauchy–Schwarz bounds each fractional component by the cutoff
        // times the length of that row of the inverse basis. Check residual
        // of the computed inverse and pad the bound for its error:
        // f = A*x + (I-A*B)*f gives ||f||∞ ≤ max(width)/(1-||I-A*B||∞).
        let mut widths = [0.; 3];
        {
            let cols = [
                cell.cartesian_to_fractional(DVec3::X),
                cell.cartesian_to_fractional(DVec3::Y),
                cell.cartesian_to_fractional(DVec3::Z),
            ];
            let [Some(x), Some(y), Some(z)] = cols else {
                return Err(NeighborError::NumericalRange);
            };
            let basis = cell.basis();
            let mut residuals = [0.; 3];
            for axis in 0..3 {
                let row = DVec3::new(x[axis], y[axis], z[axis]);
                widths[axis] = cutoff * norm(row);
                residuals[axis] = basis
                    .iter()
                    .enumerate()
                    .map(|(j, col)| {
                        let diagonal = if axis == j { 1.0 } else { 0.0 };
                        (row.dot(*col) - diagonal).abs()
                            + 16.0 * f64::EPSILON * row.abs().dot(col.abs())
                    })
                    .sum();
            }
            if !widths.iter().chain(&residuals).all(|x| x.is_finite()) {
                return Err(NeighborError::NumericalRange);
            }
            let residual = residuals.into_iter().fold(0., f64::max);
            // Reject unreliable inverse calculations rather than silently
            // omit a translation just outside the estimated integer range.
            if residual >= 0.01 {
                return Err(NeighborError::NumericalRange);
            }
            let max_width = widths.into_iter().fold(0., f64::max);
            for axis in 0..3 {
                widths[axis] += residuals[axis] * (max_width / (1.0 - residual));
            }
        }
        Ok(Self {
            cell,
            pbc,
            cutoff,
            widths,
        })
    }

    pub(crate) fn fractional_extent(&self) -> [f64; 3] {
        self.widths
    }

    pub(crate) fn periodic_axes(&self) -> [bool; 3] {
        self.pbc
    }

    /// Enumerate every image of one pair within the Cartesian cutoff.
    /// Base positions must already be normalized; wrapping them here would
    /// change which displayed replica the returned shift points to.
    /// Debit geometric trials from the caller's shared work budget before
    /// enumeration. An over-budget pair returns an error, never a prefix.
    pub fn pair(
        &self,
        mut sites: [(usize, DVec3); 2],
        remaining_trials: &mut u32,
    ) -> Result<Vec<GeometricNeighbor>, NeighborError> {
        let invalid = sites
            .iter()
            .any(|(_, p)| p.to_array().iter().any(|v| !(0.0..1.0).contains(v)))
            || (sites[0].0 == sites[1].0 && sites[0].1 != sites[1].1);
        if invalid {
            return Err(NeighborError::InvalidCoordinates);
        }
        if sites[0].0 > sites[1].0 {
            sites.swap(0, 1);
        }
        let ids = [sites[0].0, sites[1].0];
        let delta = sites[1].1 - sites[0].1;
        let mut bounds = [(0, 0); 3];
        let mut empty = false;
        for axis in 0..3 {
            if !self.pbc[axis] {
                continue;
            }
            let w = self.widths[axis];
            let d = delta[axis];
            let pad = 32.0 * f64::EPSILON * (1.0 + w + d.abs());
            let lo = (-d - w - pad).ceil();
            let hi = (-d + w + pad).floor();
            if !lo.is_finite() || !hi.is_finite() {
                return Err(NeighborError::NumericalRange);
            }
            if lo > hi {
                empty = true;
            }
            bounds[axis] = (lo as i64, hi as i64);
        }
        // Charge a unit even for an empty query, so a page of non-candidates
        // cannot bypass the caller's shared cap.
        if empty {
            *remaining_trials = remaining_trials
                .checked_sub(1)
                .ok_or(NeighborError::ImageBudget)?;
            return Ok(Vec::new());
        }
        let cap = i64::from(i32::MAX);
        if bounds.iter().any(|&(lo, hi)| lo < -cap || hi > cap) {
            return Err(NeighborError::ImageBudget);
        }
        let trials = bounds
            .iter()
            .try_fold(1u32, |n, &(lo, hi)| {
                u32::try_from(hi - lo + 1)
                    .ok()
                    .and_then(|m| n.checked_mul(m))
            })
            .filter(|&n| n <= MAX_TRIALS_PER_PAIR)
            .ok_or(NeighborError::ImageBudget)?;
        *remaining_trials = remaining_trials
            .checked_sub(trials)
            .ok_or(NeighborError::ImageBudget)?;
        let [(x0, x1), (y0, y1), (z0, z1)] = bounds;
        let mut found = Vec::new();
        for x in x0..=x1 {
            for y in y0..=y1 {
                for z in z0..=z1 {
                    let shift = [x as i32, y as i32, z as i32];
                    if ids[0] == ids[1] && shift <= [0; 3] {
                        continue;
                    }
                    let fractional = delta + DVec3::from_array(shift.map(f64::from));
                    let cartesian = self
                        .cell
                        .fractional_to_cartesian(fractional)
                        .ok_or(NeighborError::NumericalRange)?;
                    let distance_angstrom = norm(cartesian);
                    if distance_angstrom <= self.cutoff {
                        let edge = PeriodicEdge { sites: ids, shift };
                        found.push(GeometricNeighbor {
                            edge,
                            distance_angstrom,
                        });
                    }
                }
            }
        }
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn orth(a: f64, b: f64, c: f64) -> PeriodicCell {
        PeriodicCell::new([DVec3::X * a, DVec3::Y * b, DVec3::Z * c]).unwrap()
    }

    fn near(value: f64, expected: f64) {
        assert!((value - expected).abs() < 1e-12, "{value} != {expected}");
    }

    #[test]
    fn seam_uses_actual_images_and_excludes_outer_edges() {
        let cell = orth(20., 10., 10.);
        let geometry = NeighborGeometry::new(cell, [true; 3], 2.01).unwrap();
        let a = (13, DVec3::new(0.05, 0., 0.));
        let b = (27, DVec3::new(0.95, 0., 0.));
        let forward = geometry.pair([a, b], &mut 100).unwrap();
        assert_eq!(forward, geometry.pair([b, a], &mut 100).unwrap());
        assert_eq!(forward.len(), 1);
        let neighbor = forward[0];
        near(neighbor.distance_angstrom, 2.);
        assert_eq!(neighbor.edge.sites(), [13, 27]);
        assert_eq!(neighbor.edge.shift(), [-1, 0, 0]);
        assert_eq!(Some(neighbor.edge), PeriodicEdge::new([27, 13], [1, 0, 0]));
        let grid = ReplicaGrid::new([2, 1, 1]).unwrap();
        assert!(neighbor.edge.interior(grid, [0; 3]).is_none());
        let ids = neighbor.edge.interior(grid, [1, 0, 0]).unwrap();
        assert_eq!(ids[0].source_index, 13);
        assert_eq!(ids[1].source_index, 27);
        let positions = [a.1, b.1];
        let to_point = |i: usize| {
            cell.fractional_to_cartesian(positions[i]).unwrap()
                + cell.translation(ids[i].image).unwrap()
        };
        near(to_point(0).x, 21.);
        near(to_point(1).x, 19.);
        near(norm(to_point(0) - to_point(1)), 2.);
        assert!(neighbor
            .edge
            .interior(ReplicaGrid::new([1; 3]).unwrap(), [0; 3])
            .is_none());
    }

    #[test]
    fn skew_cell_requires_a_shift_outside_the_adjacent_stencil() {
        let cell = PeriodicCell::new([
            DVec3::new(4., 0., 0.),
            DVec3::new(20., 5., 0.),
            DVec3::Z * 10.,
        ])
        .unwrap();
        let geo = NeighborGeometry::new(cell, [true; 3], 2.).unwrap();
        let found = geo
            .pair(
                [(6, DVec3::ZERO), (10, DVec3::new(0.3, 0.35, 0.))],
                &mut 100,
            )
            .unwrap();
        assert_eq!(found.len(), 1);
        let n = found[0];
        assert_eq!(n.edge.shift(), [-2, 0, 0]);
        near(n.distance_angstrom, 1.7613914953808538);
        let interior = n
            .edge
            .interior(ReplicaGrid::new([3, 1, 1]).unwrap(), [2, 0, 0])
            .unwrap();
        assert_eq!(interior.map(|v| v.image), [[2, 0, 0], [0, 0, 0]]);
        assert!(n
            .edge
            .interior(ReplicaGrid::new([2, 1, 1]).unwrap(), [1, 0, 0])
            .is_none());
    }

    #[test]
    fn same_pair_can_have_multiple_edges_even_on_the_cutoff() {
        let cell = orth(4., 10., 10.);
        let p = [(1, DVec3::ZERO), (2, DVec3::X * 0.5)];
        let geo = NeighborGeometry::new(cell, [true; 3], 2.).unwrap();
        let found = geo.pair(p, &mut 100).unwrap();
        assert_eq!(
            found.iter().map(|v| v.edge.shift()).collect::<Vec<_>>(),
            [[-1, 0, 0], [0; 3]]
        );
        assert!(found.iter().all(|v| v.distance_angstrom == 2.));
        let nonperiodic = NeighborGeometry::new(cell, [false, true, true], 2.).unwrap();
        assert_eq!(nonperiodic.pair(p, &mut 100).unwrap(), [found[1]]);
        let self_geo = NeighborGeometry::new(cell, [true; 3], 4.).unwrap();
        let self_edges = self_geo.pair([p[0]; 2], &mut 100).unwrap();
        assert_eq!(self_edges.len(), 1);
        assert_eq!(self_edges[0].edge.shift(), [1, 0, 0]);
        assert_eq!(
            PeriodicEdge::new([1, 1], [-1, 0, 0]),
            Some(self_edges[0].edge)
        );
    }

    #[test]
    fn matches_direct_cartesian_oracle_over_skews_and_partial_periodicity() {
        // a and b lie in xy, |b.y| is at least 3, c is normal. For a
        // cutoff <3, a solution necessarily has |y|,|z| ≤ 1; x shifts
        // fit inside ±12 even for the largest |b.x| used here.
        for xy in [-17., -3., 0., 4., 17.] {
            let basis = [DVec3::X * 4., DVec3::new(xy, 3., 0.), DVec3::Z * 8.];
            let cell = PeriodicCell::new(basis).unwrap();
            for bits in 0..8 {
                let pbc: [bool; 3] = std::array::from_fn(|i| bits & (1 << i) != 0);
                let geometry = NeighborGeometry::new(cell, pbc, 2.95).unwrap();
                for t in [0.125, 0.333, 0.875] {
                    let a = DVec3::new(t, 0.05, 0.25);
                    let b = DVec3::new(1. - t, t, 0.125);
                    let found = geometry.pair([(1, a), (2, b)], &mut 1000).unwrap();
                    let mut expected = Vec::new();
                    for x in -12..=12 {
                        for y in -1..=1 {
                            for z in -1..=1 {
                                let n = [x, y, z];
                                if (0..3).any(|i| n[i] != 0 && !pbc[i]) {
                                    continue;
                                }
                                let d = (b - a) + DVec3::from_array(n.map(f64::from));
                                let world = DVec3::new(4. * d.x + xy * d.y, 3. * d.y, 8. * d.z);
                                if world.length_squared() <= 2.95 * 2.95 {
                                    expected.push(n);
                                }
                            }
                        }
                    }
                    assert_eq!(
                        found.iter().map(|v| v.edge.shift()).collect::<Vec<_>>(),
                        expected
                    );
                }
            }
        }
    }

    #[test]
    fn fails_without_a_partial_result_when_budget_or_input_is_invalid() {
        let cell = orth(4., 10., 10.);
        let geo = NeighborGeometry::new(cell, [true; 3], 2.).unwrap();
        let p = [(1, DVec3::ZERO), (2, DVec3::X * 0.5)];
        let mut remaining = 1;
        assert_eq!(geo.pair(p, &mut remaining), Err(NeighborError::ImageBudget));
        assert_eq!(remaining, 1);
        assert_eq!(
            geo.pair([(1, DVec3::X), p[1]], &mut 100),
            Err(NeighborError::InvalidCoordinates)
        );
        let excessive = NeighborGeometry::new(cell, [true; 3], 200.).unwrap();
        let mut large_budget = u32::MAX;
        assert_eq!(
            excessive.pair(p, &mut large_budget),
            Err(NeighborError::ImageBudget)
        );
        assert_eq!(geo.pair(p, &mut 2).unwrap().len(), 2);
        assert!(matches!(
            NeighborGeometry::new(cell, [true; 3], f64::NAN),
            Err(NeighborError::InvalidCutoff)
        ));
    }
}
