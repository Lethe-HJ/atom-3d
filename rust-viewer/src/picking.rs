//! Picking uses the last successfully submitted camera and the same immutable
//! slot mapping that produced that frame. Slots are not scientific identities.
use crate::{
    periodic::{ReplicaGrid, ReplicaId},
    view::View,
};
use glam::{Vec2, Vec3};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SceneStamp {
    pub document: u32,
    pub model: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct AtomIdentity {
    // The existing selection key: a source row/stable edit ID, or a virtual row.
    pub selection_key: u32,
    pub file_id: Option<i64>,
    pub replica: Option<ReplicaId>,
}

#[derive(Clone, Copy)]
pub(crate) struct AtomIdentities<'a> {
    pub source_ids: Option<&'a [u32]>,
    pub explicit_ids: Option<&'a [i64]>,
    pub periodic: Option<(ReplicaGrid, u32)>,
}

impl AtomIdentities<'_> {
    pub(crate) fn at(self, slot: usize) -> Option<AtomIdentity> {
        let selection_key = match self.source_ids {
            Some(ids) => *ids.get(slot)?,
            None => u32::try_from(slot).ok()?,
        };
        let file_id = match self.explicit_ids {
            Some(ids) => Some(*ids.get(slot)?),
            None => None,
        };
        let replica = match self.periodic {
            Some((grid, count)) => Some(ReplicaId {
                image: grid.image(u64::from(selection_key.checked_div(count)?))?,
                source_index: (selection_key % count) as usize,
            }),
            None => None,
        };
        Some(AtomIdentity {
            selection_key,
            file_id,
            replica,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct AtomHit {
    pub stamp: SceneStamp,
    pub slot: usize,
    pub identity: AtomIdentity,
}

impl AtomHit {
    pub(crate) fn resolve(
        self,
        current: SceneStamp,
        identities: AtomIdentities<'_>,
    ) -> Option<usize> {
        (self.stamp == current && identities.at(self.slot) == Some(self.identity))
            .then_some(self.slot)
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum PickOutcome {
    // No click should be committed (including clearing the selection).
    Stale,
    Miss,
    Atom(AtomHit),
}

pub(crate) struct SubmittedPickFrame {
    stamp: SceneStamp,
    view: View,
    size: [u32; 2],
    radius: f32,
}

impl SubmittedPickFrame {
    pub(crate) fn new(stamp: SceneStamp, view: &View, size: [u32; 2], radius: f32) -> Self {
        Self {
            stamp,
            view: view.clone(),
            size,
            radius,
        }
    }

    pub(crate) fn atom_at(
        &self,
        current: SceneStamp,
        size: [u32; 2],
        ndc: Vec2,
        drawn_points: &[Vec3],
        identities: AtomIdentities<'_>,
    ) -> PickOutcome {
        if current != self.stamp || size != self.size || size.contains(&0) || !ndc.is_finite() {
            return PickOutcome::Stale;
        }
        let aspect = size[0] as f32 / size[1] as f32;
        let Some(slot) = self
            .view
            .pick_with_radius(drawn_points, aspect, ndc, self.radius)
        else {
            return PickOutcome::Miss;
        };
        let Some(identity) = identities.at(slot) else {
            return PickOutcome::Stale;
        };
        PickOutcome::Atom(AtomHit {
            stamp: current,
            slot,
            identity,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stamp(document: u32, model: u64) -> SceneStamp {
        SceneStamp { document, model }
    }
    fn ids(source: Option<&[u32]>) -> AtomIdentities<'_> {
        AtomIdentities {
            source_ids: source,
            explicit_ids: None,
            periodic: None,
        }
    }

    #[test]
    fn samples_keep_source_identity_across_reordered_draw_slots() {
        let mut view = View::default();
        view.yaw = 0.;
        view.pitch = 0.;
        let size = [1920, 1080];
        let before = stamp(1, 2);
        let updated = stamp(1, 3);
        let frame = SubmittedPickFrame::new(before, &view, size, 0.04);
        let identities = AtomIdentities {
            explicit_ids: Some(&[i64::MIN, i64::MAX]),
            ..ids(Some(&[99, 7]))
        };
        let points = [Vec3::X, Vec3::ZERO];
        let PickOutcome::Atom(hit) = frame.atom_at(before, size, Vec2::ZERO, &points, identities)
        else {
            panic!("visible atom");
        };
        assert_eq!(hit.identity.selection_key, 7);
        assert_eq!(hit.identity.file_id, Some(i64::MAX));
        assert_eq!(hit.resolve(before, identities), Some(1));
        assert_eq!(hit.resolve(updated, identities), None);
        let new_ids = AtomIdentities {
            explicit_ids: Some(&[i64::MAX, i64::MIN]),
            ..ids(Some(&[7, 99]))
        };
        assert_eq!(hit.resolve(before, new_ids), None);
        let frame = SubmittedPickFrame::new(updated, &view, size, 0.04);
        let PickOutcome::Atom(next) =
            frame.atom_at(updated, size, Vec2::ZERO, &[Vec3::ZERO, Vec3::X], new_ids)
        else {
            panic!("same atom, new display slot");
        };
        assert_eq!(next.slot, 0);
        assert_eq!(next.identity, hit.identity);
    }

    #[test]
    fn stale_document_model_or_canvas_does_not_clear_selection() {
        let size = [100, 80];
        let current = stamp(1, 9);
        let frame = SubmittedPickFrame::new(current, &View::default(), size, 0.04);
        for invalid in [stamp(2, 9), stamp(1, 10)] {
            assert_eq!(
                frame.atom_at(invalid, size, Vec2::ZERO, &[], ids(None)),
                PickOutcome::Stale
            );
        }
        assert_eq!(
            frame.atom_at(current, [80, 100], Vec2::ZERO, &[], ids(None)),
            PickOutcome::Stale
        );
        assert_eq!(
            frame.atom_at(current, size, Vec2::ZERO, &[], ids(None)),
            PickOutcome::Miss
        );
        assert_eq!(
            frame.atom_at(current, size, Vec2::ZERO, &[Vec3::ZERO], ids(Some(&[]))),
            PickOutcome::Stale
        );
    }

    #[test]
    fn uses_submitted_camera_and_radius_not_pending_gestures() {
        let current = stamp(1, 9);
        let size = [100, 100];
        let mut view = View::default();
        let submitted = SubmittedPickFrame::new(current, &view, size, 0.04);
        view.pan_pixels(25., 0., 100., 100.);
        let pending = SubmittedPickFrame::new(current, &view, size, 0.04);
        assert!(matches!(
            submitted.atom_at(current, size, Vec2::ZERO, &[Vec3::ZERO], ids(None)),
            PickOutcome::Atom(_)
        ));
        assert_eq!(
            pending.atom_at(current, size, Vec2::ZERO, &[Vec3::ZERO], ids(None)),
            PickOutcome::Miss
        );
    }

    #[test]
    fn periodic_key_maps_to_canonical_source_and_image() {
        let grid = ReplicaGrid::new([3, 2, 4]).unwrap();
        let mapping = AtomIdentities {
            periodic: Some((grid, 28)),
            ..ids(Some(&[551]))
        };
        let hit = mapping.at(0).unwrap();
        assert_eq!(hit.selection_key, 551);
        assert_eq!(
            hit.replica,
            Some(ReplicaId {
                source_index: 19,
                image: [1, 0, 3]
            })
        );
        assert!(AtomIdentities {
            periodic: Some((grid, 0)),
            ..mapping
        }
        .at(0)
        .is_none());
        assert!(AtomIdentities {
            source_ids: Some(&[700]),
            ..mapping
        }
        .at(0)
        .is_none());
    }
}
