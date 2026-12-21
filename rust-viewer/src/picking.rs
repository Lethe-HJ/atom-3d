//! Picking uses the last successfully submitted camera and the same immutable
//! slot mapping that produced that frame. Slots are not scientific identities.
use crate::{
    display_style::SphereRadii,
    periodic::{ReplicaGrid, ReplicaId},
    structure::Element,
    view::View,
};
#[cfg(any(target_arch = "wasm32", test))]
use crate::{
    gesture::MovePlane,
    view::{FAR, NEAR},
};
#[cfg(any(target_arch = "wasm32", test))]
use glam::{DVec2, DVec3};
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

#[derive(Clone)]
pub(crate) struct SubmittedPickFrame {
    stamp: SceneStamp,
    view: View,
    size: [u32; 2],
    radius: SphereRadii,
}

impl SubmittedPickFrame {
    pub(crate) fn new(
        stamp: SceneStamp,
        view: &View,
        size: [u32; 2],
        radius: impl Into<SphereRadii>,
    ) -> Self {
        Self {
            stamp,
            view: view.clone(),
            size,
            radius: radius.into(),
        }
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn matches(
        &self,
        stamp: SceneStamp,
        view: &View,
        size: [u32; 2],
        radius: impl Into<SphereRadii>,
    ) -> bool {
        self.stamp == stamp
            && &self.view == view
            && self.size == size
            && !size.contains(&0)
            && self.radius == radius.into()
    }

    /// Invert the actual submitted orthographic scale and view rotation.
    /// Pan cancels for a displacement; physical size and CSS size serve
    /// different roles when DPR is fractional or the canvas is capped.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn move_plane(&self, css: DVec2, scale: f64) -> Option<MovePlane> {
        if !css.is_finite()
            || css.min_element() <= 0.
            || !scale.is_finite()
            || scale <= 0.
            || self.size.contains(&0)
        {
            return None;
        }
        let (view, proj) = self
            .view
            .matrices(self.size[0] as f32 / self.size[1] as f32);
        let row = |i| {
            DVec3::new(
                f64::from(view.x_axis[i]),
                f64::from(view.y_axis[i]),
                f64::from(view.z_axis[i]),
            )
        };
        MovePlane::new(
            row(0) * (2. / css.x / f64::from(proj.x_axis.x) / scale),
            row(1) * (-2. / css.y / f64::from(proj.y_axis.y) / scale),
        )
    }

    /// Return the ray segment up to, but not beyond, the nearest opaque sphere.
    /// The shader rasterizes the billboard at its center Z, then writes the
    /// front sphere depth. Guides are not scientific pick targets.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn surface_ray(
        &self,
        ndc: Vec2,
        points: &[Vec3],
        elements: &[Element],
    ) -> Option<[f64; 8]> {
        if !ndc.is_finite() || ndc.abs().max_element() > 1. || self.size.contains(&0) {
            return None;
        }
        let (view, proj) = self
            .view
            .matrices(self.size[0] as f32 / self.size[1] as f32);
        let target = Vec2::new(ndc.x / proj.x_axis.x, ndc.y / proj.y_axis.y);
        let mut front = -FAR;
        for (i, &point) in points.iter().enumerate() {
            let r = self.radius.get(elements.get(i).copied());
            let r2 = r * r;
            let mid = view.transform_point3(point);
            let d2 = (target - mid.truncate()).length_squared();
            if (-FAR..=-NEAR).contains(&mid.z) && d2 <= r2 {
                front = front.max(mid.z + (r2 - d2).sqrt());
            }
        }
        let far = f64::from(-NEAR - front);
        if far <= 0. {
            return None;
        }
        let inv = view.inverse();
        let o = inv.transform_point3(target.extend(-NEAR)).as_dvec3();
        let d = inv.transform_vector3(Vec3::NEG_Z).as_dvec3().normalize();
        Some([o.x, o.y, o.z, d.x, d.y, d.z, 0., far])
    }

    pub(crate) fn atom_at(
        &self,
        current: SceneStamp,
        size: [u32; 2],
        ndc: Vec2,
        drawn_points: &[Vec3],
        elements: &[Element],
        identities: AtomIdentities<'_>,
    ) -> PickOutcome {
        if current != self.stamp || size != self.size || size.contains(&0) || !ndc.is_finite() {
            return PickOutcome::Stale;
        }
        let aspect = size[0] as f32 / size[1] as f32;
        let Some(slot) = self.view.pick_with_radii(drawn_points, aspect, ndc, |i| {
            self.radius.get(elements.get(i).copied())
        }) else {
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
        let PickOutcome::Atom(hit) =
            frame.atom_at(before, size, Vec2::ZERO, &points, &[], identities)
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
        let PickOutcome::Atom(next) = frame.atom_at(
            updated,
            size,
            Vec2::ZERO,
            &[Vec3::ZERO, Vec3::X],
            &[],
            new_ids,
        ) else {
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
                frame.atom_at(invalid, size, Vec2::ZERO, &[], &[], ids(None)),
                PickOutcome::Stale
            );
        }
        assert_eq!(
            frame.atom_at(current, [80, 100], Vec2::ZERO, &[], &[], ids(None)),
            PickOutcome::Stale
        );
        assert_eq!(
            frame.atom_at(current, size, Vec2::ZERO, &[], &[], ids(None)),
            PickOutcome::Miss
        );
        assert_eq!(
            frame.atom_at(
                current,
                size,
                Vec2::ZERO,
                &[Vec3::ZERO],
                &[],
                ids(Some(&[]))
            ),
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
            submitted.atom_at(current, size, Vec2::ZERO, &[Vec3::ZERO], &[], ids(None)),
            PickOutcome::Atom(_)
        ));
        assert_eq!(
            pending.atom_at(current, size, Vec2::ZERO, &[Vec3::ZERO], &[], ids(None)),
            PickOutcome::Miss
        );
    }

    #[test]
    fn space_fill_distinguishes_bondi_carbon_and_oxygen_for_both_pick_paths() {
        let current = stamp(4, 2);
        let mut view = View::default();
        view.yaw = 0.;
        view.pitch = 0.;
        let size = [800, 800];
        let radii = SphereRadii {
            ball: 0.04,
            per_angstrom: 0.25,
        };
        let frame = SubmittedPickFrame::new(current, &view, size, radii);
        let points = [Vec3::X * -0.60, Vec3::X * 0.60];
        let elements = [Element::parse("C").unwrap(), Element::parse("O").unwrap()];
        let (_, proj) = view.matrices(1.);
        let ray_for = |i: usize| Vec2::new(points[i].x * proj.x_axis.x, 0.4 * proj.y_axis.y);
        assert!(matches!(
            frame.atom_at(current, size, ray_for(0), &points, &elements, ids(None)),
            PickOutcome::Atom(AtomHit { slot: 0, .. })
        ));
        assert_eq!(
            frame.atom_at(current, size, ray_for(1), &points, &elements, ids(None)),
            PickOutcome::Miss
        );
        let carbon_stop = frame.surface_ray(ray_for(0), &points, &elements).unwrap()[7];
        let oxygen_stop = frame.surface_ray(ray_for(1), &points, &elements).unwrap()[7];
        assert!((carbon_stop - (3.99 - 0.5744562647 * 0.25)).abs() < 1e-6);
        assert!((oxygen_stop - 9.99).abs() < 1e-6);
        assert!(!frame.matches(current, &view, size, radii.ball));
    }

    #[test]
    fn surface_ray_matches_submitted_projection_and_opaque_sphere_depth() {
        let current = stamp(1, 9);
        let size = [1920, 1080];
        let mut view = View::default();
        view.yaw = 0.;
        view.pitch = 0.;
        view.pan_pixels(120., -44., 1920., 1080.);
        let f = SubmittedPickFrame::new(current, &view, size, 0.1);
        let (v, p) = view.matrices(1920. / 1080.);
        let ndc = (p * v).project_point3(Vec3::ZERO).truncate();
        let [x, y, z, dx, dy, dz, _, far] = f
            .surface_ray(
                ndc,
                &[Vec3::new(0., 0., -0.5), Vec3::new(0., 0., 0.25)],
                &[],
            )
            .unwrap();
        assert!(x.abs() < 1e-6 && y.abs() < 1e-6);
        assert_eq!([dx, dy, dz], [0., 0., -1.]);
        assert!((z - far - 0.35).abs() < 1e-6);
        assert!((f.surface_ray(ndc, &[], &[]).unwrap()[7] - 9.99).abs() < 1e-6);
        assert!(f
            .surface_ray(ndc, &[Vec3::new(0., 0., 3.95)], &[])
            .is_none());
        assert!(f.matches(current, &view, size, 0.1));
        view.rotate(4., 0.);
        assert!(!f.matches(current, &view, size, 0.1));
    }

    #[test]
    fn move_plane_reprojects_css_delta_at_the_frozen_depth() {
        let mut view = View::default();
        view.pan_pixels(54., -42., 801., 600.);
        let size = [1200, 899];
        let css = DVec2::new(801., 600.);
        let f = SubmittedPickFrame::new(stamp(1, 4), &view, size, 0.04);
        let scale = 0.0012;
        let plane = f.move_plane(css, scale).unwrap();
        let css_delta = DVec2::new(42.5, -11.5);
        let displacement = plane.position(DVec3::ZERO, css_delta).unwrap();
        let (v, p) = view.matrices(size[0] as f32 / size[1] as f32);
        let rendered = v.transform_vector3((displacement * scale).as_vec3());
        assert!(rendered.z.abs() < 1e-7);
        let ndc = p.transform_vector3(rendered);
        assert!((f64::from(ndc.x) * css.x / 2. - css_delta.x).abs() < 1e-5);
        assert!((-f64::from(ndc.y) * css.y / 2. - css_delta.y).abs() < 1e-5);
        assert!(f.move_plane(css, 0.).is_none());
        assert!(f.move_plane(DVec2::ZERO, scale).is_none());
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
