//! Match invariant base-cell edges against one bounded atom snapshot.
use crate::{
    periodic::{ReplicaGrid, ReplicaId},
    periodic_neighbors::PeriodicEdge,
};
use std::collections::HashMap;

const MAX_EDGES: usize = 500_000;
const MAX_VISIBLE: usize = 24_576;
const MAX_PROBES: u32 = 1_000_000;

#[derive(Debug, PartialEq, Eq)]
pub enum ProjectionError {
    TooManyEdges,
    InvalidSnapshot,
    WorkLimit,
    OutputLimit,
}

pub struct EdgeProjection {
    outgoing: HashMap<usize, Vec<PeriodicEdge>>,
}

impl EdgeProjection {
    /// Build and reuse once per topology revision, not per camera movement.
    pub fn new(edges: impl IntoIterator<Item = PeriodicEdge>) -> Result<Self, ProjectionError> {
        let mut outgoing = HashMap::<usize, Vec<PeriodicEdge>>::new();
        for (i, e) in edges.into_iter().enumerate() {
            if i >= MAX_EDGES {
                return Err(ProjectionError::TooManyEdges);
            }
            outgoing.entry(e.sites()[0]).or_default().push(e);
        }
        for group in outgoing.values_mut() {
            group.sort_unstable_by_key(|e| (e.sites()[1], e.shift()));
            group.dedup();
        }
        Ok(Self { outgoing })
    }

    /// At most one output for each admitted pair of replica identities.
    /// Results use *snapshot-local* slots for indexed/instanced drawing;
    /// view-dependent omissions do not modify the base graph.
    pub fn project(
        &self,
        grid: ReplicaGrid,
        visible: &[ReplicaId],
        output_limit: usize,
    ) -> Result<Vec<[u32; 2]>, ProjectionError> {
        if visible.len() > MAX_VISIBLE {
            return Err(ProjectionError::InvalidSnapshot);
        }
        let mut slots = HashMap::with_capacity(visible.len());
        for (i, &id) in visible.iter().enumerate() {
            if grid.index(id.image).is_none() || slots.insert(id, i as u32).is_some() {
                return Err(ProjectionError::InvalidSnapshot);
            }
        }
        let mut probes = 0u32;
        let mut drawn = Vec::new();
        for (a, id) in visible.iter().enumerate() {
            for &edge in self.outgoing.get(&id.source_index).into_iter().flatten() {
                probes += 1;
                if probes > MAX_PROBES {
                    return Err(ProjectionError::WorkLimit);
                }
                let Some([_, target]) = edge.interior(grid, id.image) else {
                    continue;
                };
                let Some(&b) = slots.get(&target) else {
                    continue;
                };
                if drawn.len() == output_limit.min(MAX_EDGES) {
                    return Err(ProjectionError::OutputLimit);
                }
                let a = a as u32;
                drawn.push([a.min(b), a.max(b)]);
            }
        }
        Ok(drawn)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn atom(source_index: usize, x: u32) -> ReplicaId {
        ReplicaId {
            source_index,
            image: [x, 0, 0],
        }
    }

    #[test]
    fn phase_geometry_projects_only_existing_endpoints_without_renumbering() {
        let seam = PeriodicEdge::new([9, 10], [-1, 0, 0]).unwrap();
        let same_pair_different_image = PeriodicEdge::new([9, 10], [0, 0, 0]).unwrap();
        let reverse = PeriodicEdge::new([10, 9], [1, 0, 0]).unwrap();
        let projector = EdgeProjection::new([seam, reverse]).unwrap();
        let two = ReplicaGrid::new([2, 1, 1]).unwrap();
        assert!(projector
            .project(two, &[atom(9, 0), atom(10, 0)], 10)
            .unwrap()
            .is_empty());
        let view = [atom(10, 0), atom(9, 0), atom(9, 1), atom(10, 1)];
        assert_eq!(projector.project(two, &view, 10).unwrap(), [[0, 2]]);
        let reorder = [atom(10, 1), atom(9, 0), atom(9, 1), atom(10, 0)];
        assert_eq!(projector.project(two, &reorder, 10).unwrap(), [[2, 3]]);
        let three = ReplicaGrid::new([3, 1, 1]).unwrap();
        let next = [atom(9, 2), atom(9, 1), atom(10, 1), atom(10, 0)];
        assert_eq!(
            projector.project(three, &next, 10).unwrap(),
            [[0, 2], [1, 3]]
        );
        let two_edges = EdgeProjection::new([seam, same_pair_different_image]).unwrap();
        assert_eq!(
            two_edges
                .project(two, &[atom(10, 0), atom(9, 1), atom(10, 1)], 10)
                .unwrap(),
            [[0, 1], [1, 2]]
        );
        assert_eq!(
            projector.project(two, &view, 0),
            Err(ProjectionError::OutputLimit)
        );
        assert_eq!(
            projector.project(two, &[atom(9, 0); 2], 10),
            Err(ProjectionError::InvalidSnapshot)
        );
    }
}
