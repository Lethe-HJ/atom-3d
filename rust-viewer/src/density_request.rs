//! The Worker runs at most one extraction; the UI submits only the last
//! desired threshold after it finishes. This policy does not depend on DOM.
use crate::feature_mesh::{MeshOwner, MeshRevision};

#[derive(Clone, Copy, Debug)]
pub(crate) struct SurfaceRequest {
    pub mesh: MeshRevision,
    pub iso: f32,
}

pub(crate) enum SurfaceReply {
    Ignore,
    Superseded,
    Latest(SurfaceRequest),
}

pub(crate) struct SurfaceRequests {
    owner: MeshOwner,
    running: Option<SurfaceRequest>,
    serial: u32,
    wanted: f32,
}

impl SurfaceRequests {
    pub(crate) fn new(owner: MeshOwner) -> Self {
        Self {
            owner,
            running: None,
            serial: 0,
            wanted: 0.,
        }
    }

    pub(crate) fn owner(&self) -> MeshOwner {
        self.owner
    }

    pub(crate) fn want(&mut self, iso: f32) -> bool {
        if self.wanted.to_bits() == iso.to_bits() {
            return false;
        }
        self.wanted = iso;
        true
    }

    pub(crate) fn start(&mut self, send: impl FnOnce(SurfaceRequest) -> bool) -> bool {
        if self.running.is_some() {
            return true;
        }
        let Some(revision) = self.serial.checked_add(1) else {
            return false;
        };
        let request = SurfaceRequest {
            mesh: MeshRevision {
                owner: self.owner,
                revision,
            },
            iso: self.wanted,
        };
        if !send(request) {
            return false;
        }
        self.serial = revision;
        self.running = Some(request);
        true
    }

    pub(crate) fn finish(&mut self, mesh: MeshRevision, iso: f64) -> SurfaceReply {
        let Some(running) = self.running else {
            return SurfaceReply::Ignore;
        };
        if running.mesh != mesh || f64::from(running.iso).to_bits() != iso.to_bits() {
            return SurfaceReply::Ignore;
        }
        self.running = None;
        if running.iso.to_bits() == self.wanted.to_bits() {
            SurfaceReply::Latest(running)
        } else {
            SurfaceReply::Superseded
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalesces_thresholds_and_rejects_wrong_instance_sequence_and_threshold() {
        let owner = MeshOwner {
            document: 9,
            instance: 2,
        };
        let mut requests = SurfaceRequests::new(owner);
        assert_eq!(requests.owner(), owner);
        assert!(requests.want(0.2));
        assert!(!requests.start(|_| false));
        let mut running = None;
        assert!(requests.start(|r| {
            running = Some(r);
            true
        }));
        let r = running.unwrap();
        assert_eq!(r.mesh.revision, 1);
        assert!(requests.want(0.3));
        assert!(requests.want(0.4));
        assert!(requests.start(|_| panic!("already running")));
        assert!(matches!(
            requests.finish(
                MeshRevision {
                    revision: 2,
                    ..r.mesh
                },
                f64::from(r.iso)
            ),
            SurfaceReply::Ignore
        ));
        assert!(matches!(
            requests.finish(
                MeshRevision {
                    owner: MeshOwner {
                        instance: 1,
                        ..owner
                    },
                    ..r.mesh
                },
                f64::from(r.iso)
            ),
            SurfaceReply::Ignore
        ));
        assert!(matches!(requests.finish(r.mesh, 0.9), SurfaceReply::Ignore));
        assert!(matches!(
            requests.finish(r.mesh, f64::from(r.iso)),
            SurfaceReply::Superseded
        ));
        assert!(requests.start(|r| {
            running = Some(r);
            true
        }));
        let latest = running.unwrap();
        assert_eq!(latest.mesh.revision, 2);
        assert_eq!(latest.iso, 0.4);
        assert!(matches!(
            requests.finish(r.mesh, f64::from(r.iso)),
            SurfaceReply::Ignore
        ));
        assert!(
            matches!(requests.finish(latest.mesh, f64::from(latest.iso)), SurfaceReply::Latest(r) if r.mesh == latest.mesh && r.iso == latest.iso)
        );
        assert!(matches!(
            requests.finish(latest.mesh, f64::from(latest.iso)),
            SurfaceReply::Ignore
        ));
    }
}
