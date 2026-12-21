//! Sparse broadphase over one base cell, followed by exact periodic geometry.
use crate::periodic_neighbors::{GeometricNeighbor, NeighborError, NeighborGeometry};
use glam::DVec3;
use std::collections::HashMap;

const MAX_SITES: usize = 500_000;
const MAX_EDGES: usize = 500_000;
const MAX_TRIALS: u32 = 8_000_000;
const MAX_BINS: u32 = 1 << 20;

#[derive(Debug)]
pub struct CandidateGraph {
    pub edges: Vec<GeometricNeighbor>,
    pub pair_queries: u32,
    pub image_trials: u32,
    pub occupied_bins: usize,
}

/// `None` means a deliberately excluded record, not a missing row. Neither
/// exclusions nor changing the camera can renumber base-site identities.
/// Return errors without publishing any partial candidate graph.
pub fn build_candidates(
    geometry: &NeighborGeometry,
    sites: &[Option<DVec3>],
    trial_limit: u32,
    edge_limit: usize,
) -> Result<CandidateGraph, NeighborError> {
    if sites.len() > MAX_SITES {
        return Err(NeighborError::SiteBudget);
    }
    let edge_limit = edge_limit.min(MAX_EDGES);
    let trial_limit = trial_limit.min(MAX_TRIALS);
    let widths = geometry.fractional_extent();
    let pbc = geometry.periodic_axes();

    // Bin width ≥ the conservative fractional displacement bound. Include
    // extra slack for boundary rounding in fractional→bin conversion.
    // A qualifying image then lies in the same or a neighboring bin.
    let dims = widths.map(|w| {
        let padded = w + 64. * f64::EPSILON * (1. + w);
        ((1. / padded).floor() as u32).clamp(1, MAX_BINS)
    });
    let key = |p: DVec3| -> [u32; 3] {
        std::array::from_fn(|i| ((p[i] * f64::from(dims[i])) as u32).min(dims[i] - 1))
    };
    let mut bins: HashMap<[u32; 3], Vec<usize>> = HashMap::new();
    for (id, &point) in sites.iter().enumerate() {
        let Some(point) = point else { continue };
        if point.to_array().iter().any(|v| !(0.0..1.0).contains(v)) {
            return Err(NeighborError::InvalidCoordinates);
        }
        bins.entry(key(point)).or_default().push(id);
    }

    let mut result = CandidateGraph {
        edges: Vec::new(),
        pair_queries: 0,
        image_trials: 0,
        occupied_bins: bins.len(),
    };
    let mut remaining = trial_limit;
    for (a, &pa) in sites.iter().enumerate() {
        let Some(pa) = pa else { continue };
        let [ix, iy, iz] = key(pa);
        let (xs, nx) = adjacent(ix, dims[0], pbc[0]);
        let (ys, ny) = adjacent(iy, dims[1], pbc[1]);
        let (zs, nz) = adjacent(iz, dims[2], pbc[2]);
        for &x in &xs[..nx] {
            for &y in &ys[..ny] {
                for &z in &zs[..nz] {
                    let Some(bucket) = bins.get(&[x, y, z]) else {
                        continue;
                    };
                    // Each bucket contains canonical ordinals in sorted order.
                    // Process each unordered pair once, including its possible
                    // nonzero self-images. The pair oracle deduplicates reversal.
                    let first = bucket.partition_point(|&b| b < a);
                    for &b in &bucket[first..] {
                        let pb = sites[b].expect("only admitted record ordinals were indexed");
                        let found = geometry.pair([(a, pa), (b, pb)], &mut remaining)?;
                        result.pair_queries += 1;
                        if found.len() > edge_limit - result.edges.len() {
                            return Err(NeighborError::EdgeBudget);
                        }
                        result.edges.extend(found);
                    }
                }
            }
        }
    }
    result.image_trials = trial_limit - remaining;
    Ok(result)
}

fn adjacent(i: u32, n: u32, periodic: bool) -> ([u32; 3], usize) {
    let mut keys = [i; 3];
    let mut len = 1;
    for d in [-1, 1] {
        let trial = i64::from(i) + d;
        let key = if periodic {
            trial.rem_euclid(i64::from(n)) as u32
        } else if (0..i64::from(n)).contains(&trial) {
            trial as u32
        } else {
            continue;
        };
        if !keys[..len].contains(&key) {
            keys[len] = key;
            len += 1;
        }
    }
    (keys, len)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::periodic::PeriodicCell;

    fn lattice(a: f64, b: f64, c: f64, skew: f64) -> PeriodicCell {
        PeriodicCell::new([DVec3::X * a, DVec3::new(skew, b, 0.), DVec3::Z * c]).unwrap()
    }

    #[test]
    fn candidates_match_exhaustive_pairs_for_skew_holes_and_all_pbc_masks() {
        let mut sites = vec![
            Some(DVec3::ZERO),
            None,
            Some(DVec3::new(0.3, 0.35, 0.)),
            Some(DVec3::new(0.05, 0.25, 0.5)),
            Some(DVec3::new(0.95, 0.25, 0.5)),
            Some(DVec3::new(0.5, 0., 0.)),
        ];
        for n in 1..48 {
            sites.push(Some(DVec3::new(
                f64::from((n * 7) % 49) / 49.,
                f64::from((n * 13) % 53) / 53.,
                f64::from((n * 17) % 59) / 59.,
            )));
        }
        let sort = |edges: &mut Vec<GeometricNeighbor>| {
            edges.sort_by_key(|v| (v.edge.sites(), v.edge.shift()))
        };
        for cell in [
            lattice(4., 5., 10., 20.),
            lattice(4., 5., 10., -20.),
            lattice(20., 10., 10., 0.),
        ] {
            for flags in 0..8 {
                let pbc = std::array::from_fn(|i| flags & (1 << i) != 0);
                let geometry = NeighborGeometry::new(cell, pbc, 2.01).unwrap();
                let mut graph = build_candidates(&geometry, &sites, 100_000, 100_000).unwrap();
                let mut expected = Vec::new();
                let mut budget = 100_000;
                for (a, &pa) in sites.iter().enumerate() {
                    let Some(pa) = pa else { continue };
                    for (b, &pb) in sites.iter().enumerate().skip(a) {
                        let Some(pb) = pb else { continue };
                        expected.extend(geometry.pair([(a, pa), (b, pb)], &mut budget).unwrap());
                    }
                }
                sort(&mut expected);
                sort(&mut graph.edges);
                assert_eq!(graph.edges, expected);
                assert!(graph.pair_queries <= (sites.len() * (sites.len() + 1) / 2) as u32);
            }
        }
    }

    #[test]
    fn distributed_structure_avoids_quadratic_pair_work() {
        const N: u32 = 32;
        let scale = f64::from(N);
        let mut sites = Vec::new();
        for x in 0..N {
            for y in 0..N {
                for z in 0..N {
                    sites.push(Some(DVec3::new(x.into(), y.into(), z.into()) / scale));
                }
            }
        }
        let geometry = NeighborGeometry::new(
            lattice(3. * scale, 3. * scale, 3. * scale, 0.),
            [true; 3],
            2.,
        )
        .unwrap();
        let graph = build_candidates(&geometry, &sites, 500_000, 100).unwrap();
        eprintln!(
            "{} sites, {} occupied bins, {} pair queries, {} image trials",
            sites.len(),
            graph.occupied_bins,
            graph.pair_queries,
            graph.image_trials
        );
        assert_eq!(graph.occupied_bins, sites.len());
        assert!(graph.edges.is_empty());
        assert!(
            graph.pair_queries <= 14 * N.pow(3),
            "{}",
            graph.pair_queries
        );
        assert!(graph.image_trials <= 2 * graph.pair_queries);
    }

    #[test]
    fn overflow_is_an_error_instead_of_a_partial_graph() {
        let geometry = NeighborGeometry::new(lattice(20., 20., 20., 0.), [true; 3], 2.).unwrap();
        let clustered = vec![Some(DVec3::new(0.1, 0.2, 0.3)); 400];
        assert!(matches!(
            build_candidates(&geometry, &clustered, 5, 50_000),
            Err(NeighborError::ImageBudget)
        ));
        assert!(matches!(
            build_candidates(&geometry, &clustered, 200_000, 3),
            Err(NeighborError::EdgeBudget)
        ));
        assert!(matches!(
            build_candidates(&geometry, &[Some(DVec3::X)], 100, 100),
            Err(NeighborError::InvalidCoordinates)
        ));
    }
}
