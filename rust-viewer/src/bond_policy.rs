//! Draw policy is independent of chemistry and of the currently sampled edges.
//! In particular, an empty file projection still has authoritative topology.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Topology {
    Unknown,
    File,
    Unavailable,
    CifUnsupported,
    CifContacts,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BondRequest {
    None,
    File,
    Inferred(u8),
    CifContacts,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ReplyScope {
    pub document: u32,
    pub policy: u32,
}

impl ReplyScope {
    pub(crate) fn accepts(self, document: Option<u32>, policy: Option<u32>) -> bool {
        document == Some(self.document) && policy == Some(self.policy)
    }
}

pub(crate) struct BondPolicy {
    topology: Topology,
    pub visible: bool,
    cif_visible: bool,
    pub infer: bool,
    inference_available: bool,
    pub mode: u8,
    revision: u32,
}

impl BondPolicy {
    pub(crate) const fn new(inference_available: bool) -> Self {
        Self {
            topology: Topology::Unknown,
            visible: false,
            cif_visible: false,
            infer: inference_available,
            inference_available,
            mode: 0,
            revision: 0,
        }
    }

    pub(crate) fn scope(&self, document: u32) -> ReplyScope {
        ReplyScope {
            document,
            policy: self.revision,
        }
    }

    pub(crate) fn topology(&self) -> Topology {
        self.topology
    }

    fn changed(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    pub(crate) fn begin(&mut self) {
        self.topology = Topology::Unknown;
        if !self.inference_available {
            self.visible = false;
        }
        self.changed();
    }

    /// Explicit bonds are initially shown for a newly loaded file. Turning
    /// visibility off subsequently hides its draw slots, not its topology.
    pub(crate) fn set_file(&mut self) -> bool {
        if self.topology == Topology::File {
            return false;
        }
        self.topology = Topology::File;
        self.visible = true;
        self.changed();
        true
    }

    pub(crate) fn suspend(&mut self) {
        self.topology = Topology::Unavailable;
        self.visible = false;
        self.changed();
    }

    /// Bind the current CIF's independently validated preview capability.
    pub(crate) fn configure_cif(&mut self, available: bool) -> bool {
        let new = if available {
            Topology::CifContacts
        } else {
            Topology::CifUnsupported
        };
        if self.topology == new {
            return false;
        }
        self.topology = new;
        self.changed();
        true
    }

    pub(crate) fn shown(&self) -> bool {
        match self.topology {
            Topology::CifContacts => self.cif_visible,
            Topology::CifUnsupported | Topology::Unavailable => false,
            _ => self.visible,
        }
    }

    pub(crate) fn show(&mut self, visible: bool) -> bool {
        if !self.can_show() || self.shown() == visible {
            return false;
        }
        if self.topology == Topology::CifContacts {
            self.cif_visible = visible;
        } else {
            self.visible = visible;
        }
        self.changed();
        true
    }

    pub(crate) fn inference(&mut self, infer: bool) -> bool {
        if !self.can_configure_inference() || self.infer == infer {
            return false;
        }
        self.infer = infer;
        self.changed();
        true
    }

    pub(crate) fn mode(&mut self, mode: u8) -> bool {
        if !self.can_configure_inference() || self.mode == mode || mode > 2 {
            return false;
        }
        self.mode = mode;
        self.changed();
        true
    }

    pub(crate) fn request(&self, ready: bool, resolved: u8) -> BondRequest {
        if !ready || !self.shown() {
            return BondRequest::None;
        }
        match self.topology {
            Topology::File => BondRequest::File,
            Topology::CifContacts => BondRequest::CifContacts,
            Topology::Unknown if self.can_infer() => BondRequest::Inferred(resolved),
            _ => BondRequest::None,
        }
    }

    pub(crate) fn can_configure_inference(&self) -> bool {
        self.inference_available && self.topology == Topology::Unknown
    }

    pub(crate) fn can_show(&self) -> bool {
        matches!(self.topology, Topology::File | Topology::CifContacts)
            || self.can_configure_inference()
    }

    pub(crate) fn can_infer(&self) -> bool {
        self.can_configure_inference() && self.infer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_inference_file_topology_is_still_available() {
        let mut p = BondPolicy::new(false);
        assert!(!p.can_show());
        assert!(!p.show(true));
        assert!(!p.inference(true));
        assert!(!p.mode(2));
        assert_eq!(p.request(true, 2), BondRequest::None);
        p.set_file();
        assert!(p.can_show());
        assert_eq!(p.request(true, 2), BondRequest::File);
        assert!(p.show(false));
        assert!(p.show(true));
        assert_eq!(p.request(true, 2), BondRequest::File);
        p.begin();
        assert!(!p.can_show());
        assert_eq!(p.request(true, 2), BondRequest::None);
    }

    #[test]
    fn explicit_topology_is_authoritative_and_not_inference_policy() {
        let mut p = BondPolicy::new(true);
        assert!(p.inference(false));
        assert!(p.set_file());
        let scope = p.scope(5);
        assert_eq!(p.request(true, 2), BondRequest::File);
        assert!(!p.mode(1));
        assert!(!p.inference(true));
        assert_eq!(p.scope(5), scope);
        p.show(false);
        assert_eq!(p.request(true, 1), BondRequest::None);
        assert_eq!(p.topology(), Topology::File);
        p.show(true);
        assert_eq!(p.request(true, 1), BondRequest::File);
        p.begin();
        assert_eq!(
            p.request(true, 1),
            BondRequest::None,
            "no explicit or inferred data"
        );
        assert!(!p.infer, "user inference preference survives imports");
    }

    #[test]
    fn cif_blocks_old_scope_and_preserves_non_cif_preferences() {
        let mut p = BondPolicy::new(true);
        assert!(p.show(true));
        assert!(p.mode(2));
        let before = p.scope(7);
        assert!(p.configure_cif(false));
        assert!(!p.configure_cif(false));
        assert_ne!(p.scope(7), before);
        assert!(!p.can_show());
        assert!(!p.can_infer());
        assert!(!p.show(false));
        assert!(!p.inference(false));
        assert!(!p.mode(1));
        assert_eq!(p.request(true, 2), BondRequest::None);
        p.begin();
        assert!(p.visible);
        assert!(p.can_infer());
        assert_eq!(p.mode, 2);
        assert_eq!(p.request(true, 2), BondRequest::Inferred(2));
    }

    #[test]
    fn cif_display_does_not_modify_the_molecular_preference() {
        let mut p = BondPolicy::new(true);
        assert!(p.configure_cif(true));
        assert!(p.can_show());
        assert!(!p.can_configure_inference());
        assert!(!p.shown());
        assert!(p.show(true));
        assert_eq!(p.request(true, 2), BondRequest::CifContacts);
        p.begin();
        assert!(!p.shown());
        assert!(p.can_infer());
    }

    #[test]
    fn scopes_reject_old_document_and_each_inference_change() {
        let mut p = BondPolicy::new(true);
        p.show(true);
        assert_eq!(p.request(false, 1), BondRequest::None);
        assert_eq!(p.request(true, 1), BondRequest::Inferred(1));
        let first = p.scope(9);
        p.mode(2);
        let second = p.scope(9);
        assert!(!second.accepts(Some(9), Some(first.policy)));
        assert!(!second.accepts(Some(8), Some(second.policy)));
        assert!(second.accepts(Some(9), Some(second.policy)));
        p.inference(false);
        p.inference(true);
        p.show(false);
        p.show(true);
        assert_ne!(second, p.scope(9));
        p.suspend();
        assert!(!p.show(true));
        assert_eq!(p.request(true, 2), BondRequest::None);
    }
}
