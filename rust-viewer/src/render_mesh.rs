//! Renderer-facing mesh contract. Geometry lives in the viewer's local frame,
//! independent of the scientific source data or the feature that produced it.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct MeshHandle(u64);

pub(crate) struct MeshGeometry<'a> {
    pub positions: &'a [[f32; 3]],
    pub normals: &'a [[f32; 3]],
    pub indices: &'a [u32],
}

impl MeshGeometry<'_> {
    pub(crate) fn fits(&self, max_buffer_bytes: u64) -> bool {
        self.indices.is_empty()
            || (!self.positions.is_empty()
                && self.positions.len() == self.normals.len()
                && self.indices.len() % 3 == 0
                && self.positions.len() as u64 <= max_buffer_bytes / 24
                && self.indices.len() as u64 <= max_buffer_bytes / 4
                && self
                    .indices
                    .iter()
                    .all(|&i| (i as usize) < self.positions.len())
                && self
                    .positions
                    .iter()
                    .chain(self.normals)
                    .flatten()
                    .all(|x| x.is_finite()))
    }
}

// Deliberately one slot: the current pipeline composites one nearest shaded
// shell. Additional slots need a joint prepass and a separate material binding.
pub(crate) struct MeshSlot<T> {
    generation: u64,
    active: Option<T>,
}

impl<T> Default for MeshSlot<T> {
    fn default() -> Self {
        Self {
            generation: 0,
            active: None,
        }
    }
}

impl<T> MeshSlot<T> {
    pub(crate) fn insert(&mut self, value: T) -> Option<MeshHandle> {
        if self.active.is_some() {
            return None;
        }
        self.generation = self.generation.checked_add(1)?;
        self.active = Some(value);
        Some(MeshHandle(self.generation))
    }

    pub(crate) fn active(&self) -> Option<&T> {
        self.active.as_ref()
    }

    pub(crate) fn get_mut(&mut self, handle: MeshHandle) -> Option<&mut T> {
        (handle.0 == self.generation).then_some(())?;
        self.active.as_mut()
    }

    pub(crate) fn remove(&mut self, handle: MeshHandle) -> bool {
        handle.0 == self.generation && self.active.take().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mesh_slot_rejects_overbooking_and_stale_handles() {
        let mut slot = MeshSlot::default();
        let first = slot.insert(42).unwrap();
        assert!(slot.insert(77).is_none());
        *slot.get_mut(first).unwrap() = 43;
        assert_eq!(slot.active(), Some(&43));
        assert!(slot.remove(first));
        assert!(!slot.remove(first));
        let second = slot.insert(77).unwrap();
        assert_ne!(first, second);
        assert!(slot.get_mut(first).is_none());
        assert!(!slot.remove(first));
        assert_eq!(slot.active(), Some(&77));
    }

    #[test]
    fn triangle_input_keeps_validation_and_per_buffer_limit() {
        let positions = [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]];
        let normals = [[0., 0., 1.]; 3];
        let mut mesh = MeshGeometry {
            positions: &positions,
            normals: &normals,
            indices: &[0, 1, 2],
        };
        assert!(mesh.fits(72));
        assert!(!mesh.fits(71));
        mesh.indices = &[0, 1, 3];
        assert!(!mesh.fits(72));
        mesh.indices = &[0, 1];
        assert!(!mesh.fits(72));
        mesh.indices = &[0, 1, 2];
        mesh.normals = &[[f32::NAN; 3]; 3];
        assert!(!mesh.fits(72));
        mesh.normals = &normals[1..];
        assert!(!mesh.fits(72));
        mesh.indices = &[];
        assert!(mesh.fits(0)); // A valid empty result never allocates GPU buffers.
    }
}
