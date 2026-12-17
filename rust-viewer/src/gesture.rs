//! Single pointer ownership and frozen camera-plane displacement. This module
//! neither draws nor mutates structure data. The app decides whether a proposed
//! atom edit still belongs to the currently submitted model.
use glam::{DVec2, DVec3};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CameraGesture {
    Orbit,
    Pan,
}

pub(crate) enum Target<T> {
    Camera(CameraGesture),
    SelectionOnly,
    Atom(T),
}

pub(crate) enum Motion {
    Camera(CameraGesture, DVec2),
    Atom(DVec2),
}

pub(crate) enum Release<T> {
    Pick,
    Commit(T, DVec2),
    None,
}

struct Capture<T> {
    id: i32,
    document: u32,
    target: Target<T>,
    start: DVec2,
    last: DVec2,
    moved: bool,
}

pub(crate) struct Gestures<T>(Option<Capture<T>>);

impl<T> Default for Gestures<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T> Gestures<T> {
    const THRESHOLD: f64 = 4.0;

    pub(crate) fn begin(&mut self, id: i32, document: u32, at: DVec2, target: Target<T>) -> bool {
        if self.0.is_some() || !at.is_finite() {
            return false;
        }
        self.0 = Some(Capture {
            id,
            document,
            target,
            start: at,
            last: at,
            moved: false,
        });
        true
    }

    pub(crate) fn atom(&self) -> Option<&T> {
        match &self.0.as_ref()?.target {
            Target::Atom(target) => Some(target),
            _ => None,
        }
    }

    pub(crate) fn motion(&mut self, id: i32, document: u32, at: DVec2) -> Option<Motion> {
        let capture = self.0.as_mut()?;
        if capture.id != id || capture.document != document || !at.is_finite() {
            return None;
        }
        let delta = at - capture.start;
        if !capture.moved && delta.length() <= Self::THRESHOLD {
            return None;
        }
        let step = at - capture.last;
        capture.last = at;
        capture.moved = true;
        match capture.target {
            Target::Camera(camera) => Some(Motion::Camera(camera, step)),
            Target::Atom(_) => Some(Motion::Atom(delta)),
            Target::SelectionOnly => None,
        }
    }

    pub(crate) fn release(&mut self, id: i32, document: u32, at: DVec2) -> Option<Release<T>> {
        self.0.as_ref().filter(|capture| capture.id == id)?;
        let capture = self.0.take().unwrap();
        if capture.document != document || !at.is_finite() {
            return Some(Release::None);
        }
        let final_delta = at - capture.start;
        Some(match capture.target {
            Target::Atom(atom) if capture.moved && final_delta.length() > Self::THRESHOLD => {
                Release::Commit(atom, final_delta)
            }
            Target::Camera(CameraGesture::Orbit) | Target::Atom(_) | Target::SelectionOnly
                if !capture.moved =>
            {
                Release::Pick
            }
            _ => Release::None,
        })
    }

    pub(crate) fn cancel(&mut self, id: Option<i32>) -> Option<i32> {
        let capture = self.0.as_ref()?;
        if id.is_some_and(|id| id != capture.id) {
            return None;
        }
        self.0.take().map(|capture| capture.id)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct MovePlane {
    /// Scientific Cartesian units per CSS pixel along screen-right / screen-down.
    right: DVec3,
    down: DVec3,
}

impl MovePlane {
    pub(crate) fn new(right: DVec3, down: DVec3) -> Option<Self> {
        (right.is_finite()
            && down.is_finite()
            && right.length_squared() > 0.
            && down.length_squared() > 0.)
            .then_some(Self { right, down })
    }

    pub(crate) fn position(self, original: DVec3, delta: DVec2) -> Option<DVec3> {
        let moved = original + (self.right * delta.x + self.down * delta.y);
        moved.is_finite().then_some(moved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn camera_and_atom_use_different_deltas_and_single_owner() {
        let mut g = Gestures::default();
        assert!(g.begin(1, 7, DVec2::ZERO, Target::Camera(CameraGesture::Pan)));
        assert!(!g.begin(2, 7, DVec2::ZERO, Target::Atom("other")));
        assert!(g.motion(2, 7, DVec2::splat(9.)).is_none());
        assert!(g.motion(1, 7, DVec2::X * 4.).is_none());
        assert!(
            matches!(g.motion(1, 7, DVec2::X * 8.), Some(Motion::Camera(CameraGesture::Pan, d)) if d.x==8.)
        );
        assert!(
            matches!(g.motion(1, 7, DVec2::X * 9.), Some(Motion::Camera(CameraGesture::Pan, d)) if d.x==1.)
        );
        assert!(matches!(
            g.release(1, 7, DVec2::X * 9.),
            Some(Release::None)
        ));
        assert!(g.begin(4, 7, DVec2::ZERO, Target::Atom("stable")));
        assert_eq!(g.atom(), Some(&"stable"));
        assert!(matches!(g.motion(4, 7, DVec2::splat(9.)), Some(Motion::Atom(d)) if d.x==9.));
        assert!(matches!(g.motion(4, 7, DVec2::splat(11.)), Some(Motion::Atom(d)) if d.x==11.));
        assert!(
            matches!(g.release(4, 7, DVec2::splat(12.)), Some(Release::Commit("stable", d)) if d.x==12.)
        );
        assert!(g.release(4, 7, DVec2::splat(12.)).is_none());
    }

    #[test]
    fn cancellation_and_changed_document_never_commit() {
        let mut g = Gestures::default();
        assert!(g.begin(3, 7, DVec2::ZERO, Target::Atom(55)));
        assert!(g.motion(3, 7, DVec2::splat(9.)).is_some());
        assert_eq!(g.cancel(Some(4)), None);
        assert_eq!(g.cancel(Some(3)), Some(3));
        assert!(g.release(3, 7, DVec2::splat(9.)).is_none());
        g.begin(3, 7, DVec2::ZERO, Target::Atom(55));
        assert!(g.motion(3, 7, DVec2::splat(9.)).is_some());
        assert!(matches!(
            g.release(3, 8, DVec2::splat(9.)),
            Some(Release::None)
        ));
        g.begin(3, 8, DVec2::ZERO, Target::Atom(55));
        assert!(g.motion(3, 8, DVec2::splat(9.)).is_some());
        assert!(matches!(g.release(3, 8, DVec2::ZERO), Some(Release::None)));
        g.begin(3, 8, DVec2::ZERO, Target::SelectionOnly);
        assert!(matches!(g.release(3, 8, DVec2::ZERO), Some(Release::Pick)));
        g.begin(3, 8, DVec2::ZERO, Target::Camera(CameraGesture::Orbit));
        assert!(matches!(g.release(3, 8, DVec2::ZERO), Some(Release::Pick)));
    }

    #[test]
    fn moves_in_double_precision_without_quantizing_the_absolute_position() {
        let map = MovePlane::new(DVec3::new(0.001, 0., 0.001), DVec3::new(0., -0.001, 0.)).unwrap();
        let p = DVec3::new(10_000_000., 4., 1.);
        assert_eq!(
            map.position(p, DVec2::new(5., 4.)).unwrap(),
            p + DVec3::new(0.005, -0.004, 0.005)
        );
        assert!(map.position(p, DVec2::splat(f64::INFINITY)).is_none());
    }
}
