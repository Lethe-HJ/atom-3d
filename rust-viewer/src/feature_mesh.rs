//! A narrow, compile-time feature/scene boundary. Published revisions refer to
//! one owner inside one document, never to a reusable GPU buffer or draw slot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct MeshOwner {
    pub document: u32,
    pub instance: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct MeshRevision {
    pub owner: MeshOwner,
    pub revision: u32,
}

#[derive(Default)]
pub(crate) struct MeshVersions {
    serial: u32,
    owner: Option<MeshOwner>,
    latest: u32,
}

impl MeshVersions {
    pub(crate) fn open(&mut self, document: u32) -> Option<MeshOwner> {
        if self.owner.is_some() {
            return None;
        }
        self.serial = self.serial.checked_add(1)?;
        let owner = MeshOwner {
            document,
            instance: self.serial,
        };
        self.owner = Some(owner);
        self.latest = 0;
        Some(owner)
    }

    pub(crate) fn owns(&self, owner: MeshOwner) -> bool {
        self.owner == Some(owner)
    }

    pub(crate) fn close(&mut self, owner: MeshOwner) -> bool {
        if !self.owns(owner) {
            return false;
        }
        self.owner = None;
        self.latest = 0;
        true
    }

    // Successful geometry and intentional removal after a failed current
    // result both consume a revision. No older packet can restore that mesh.
    pub(crate) fn advance(&mut self, stamp: MeshRevision) -> bool {
        if !self.owns(stamp.owner) || stamp.revision <= self.latest {
            return false;
        }
        self.latest = stamp.revision;
        true
    }
}

#[cfg(target_arch = "wasm32")]
mod browser {
    use super::*;
    use crate::{
        gpu::Gpu,
        render_mesh::{MeshGeometry, MeshHandle},
    };

    #[derive(Default)]
    pub(crate) struct FeatureMeshHost {
        versions: MeshVersions,
        handle: Option<MeshHandle>,
        drawable: Option<MeshRevision>,
        alpha: f32,
    }

    #[derive(Debug, Eq, PartialEq)]
    pub(crate) enum MeshCommit {
        Stale,
        Applied,
        Rejected,
    }

    impl FeatureMeshHost {
        pub(crate) fn open(&mut self, document: u32) -> Option<MeshOwner> {
            self.versions.open(document)
        }

        pub(crate) fn visible_revision(&self) -> Option<MeshRevision> {
            self.drawable.filter(|_| self.alpha > 0.)
        }

        fn release(&mut self, gpu: &mut Gpu) {
            self.drawable = None;
            if let Some(handle) = self.handle.take() {
                gpu.remove_mesh(handle);
            }
        }

        pub(crate) fn close(&mut self, gpu: &mut Gpu, owner: MeshOwner) {
            if self.versions.close(owner) {
                self.release(gpu);
            }
        }

        pub(crate) fn remove(&mut self, gpu: &mut Gpu, revision: MeshRevision) {
            if self.versions.advance(revision) {
                self.release(gpu);
            }
        }

        pub(crate) fn apply(
            &mut self,
            gpu: &mut Gpu,
            revision: MeshRevision,
            geometry: MeshGeometry<'_>,
            opacity: f32,
        ) -> MeshCommit {
            if !self.versions.advance(revision) {
                return MeshCommit::Stale;
            }
            let drawable = !geometry.indices.is_empty();
            if self.handle.is_none() {
                self.handle = gpu.create_nearest_shell();
            }
            if self
                .handle
                .is_some_and(|handle| gpu.update_mesh(handle, geometry, opacity))
            {
                self.drawable = drawable.then_some(revision);
                self.alpha = opacity;
                MeshCommit::Applied
            } else {
                self.release(gpu);
                MeshCommit::Rejected
            }
        }

        pub(crate) fn opacity(&mut self, gpu: &mut Gpu, owner: MeshOwner, alpha: f32) {
            if self.versions.owns(owner) {
                if let Some(handle) = self.handle {
                    gpu.set_mesh_opacity(handle, alpha);
                    self.alpha = alpha;
                }
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) use browser::{FeatureMeshHost, MeshCommit};

#[cfg(test)]
mod tests {
    use super::*;
    fn rev(owner: MeshOwner, revision: u32) -> MeshRevision {
        MeshRevision { owner, revision }
    }

    #[test]
    fn revisions_are_monotonic_and_owned_by_one_feature_instance() {
        let mut versions = MeshVersions::default();
        let old = versions.open(12).unwrap();
        assert!(versions.open(13).is_none());
        assert!(!versions.advance(rev(old, 0)));
        assert!(versions.advance(rev(old, 3)));
        assert!(!versions.advance(rev(old, 3)));
        assert!(!versions.advance(rev(old, 1)));
        assert!(!versions.advance(rev(
            MeshOwner {
                document: 13,
                ..old
            },
            8
        )));
        assert!(versions.close(old));
        let new = versions.open(12).unwrap();
        assert_ne!(old, new);
        assert!(!versions.close(old));
        assert!(!versions.advance(rev(old, 99)));
        assert!(versions.advance(rev(new, 1)));
    }
}
