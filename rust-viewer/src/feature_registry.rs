//! Compile-time policy shared by the browser adapters and native tests.
//! No knowledge of DOM, Worker packets, or render effects.

#[derive(Clone, Copy)]
#[repr(u8)]
pub(crate) enum FeatureId {
    Bonds,
    Density,
}

#[derive(Clone, Copy)]
pub(crate) enum DocumentEvent {
    Close,
    ResetStructure,
    DensityReady,
    DensityClosed,
}

impl DocumentEvent {
    const fn releases(self) -> bool {
        matches!(
            self,
            Self::Close | Self::ResetStructure | Self::DensityClosed
        )
    }
}

pub(crate) struct Feature<B, L, P> {
    pub(crate) id: FeatureId,
    pub(crate) bind: B,
    pub(crate) lifecycle: L,
    pub(crate) pick: Option<P>,
}

pub(crate) struct FeatureRegistry<B: 'static, L: 'static, P: 'static> {
    entries: &'static [Feature<B, L, P>],
    pick: Option<usize>,
}

impl<B, L, P> FeatureRegistry<B, L, P> {
    /// Check the inventory even for a non-browser build. One exclusive
    /// feature tool is supported; adding another requires a mode arbiter.
    pub(crate) const fn new(entries: &'static [Feature<B, L, P>]) -> Self {
        let mut pick = None;
        let mut i = 0;
        while i < entries.len() {
            let mut j = 0;
            while j < i {
                assert!(
                    entries[i].id as u8 != entries[j].id as u8,
                    "duplicate feature"
                );
                j += 1;
            }
            if entries[i].pick.is_some() {
                assert!(pick.is_none(), "multiple exclusive feature pick tools");
                pick = Some(i);
            }
            i += 1;
        }
        Self { entries, pick }
    }

    pub(crate) fn bind<E>(&self, mut call: impl FnMut(&B) -> Result<(), E>) -> Result<(), E> {
        for entry in self.entries {
            call(&entry.bind)?;
        }
        Ok(())
    }

    pub(crate) fn lifecycle(&self, event: DocumentEvent, mut call: impl FnMut(&L, DocumentEvent)) {
        if event.releases() {
            for entry in self.entries.iter().rev() {
                call(&entry.lifecycle, event);
            }
        } else {
            for entry in self.entries {
                call(&entry.lifecycle, event);
            }
        }
    }

    pub(crate) fn pick(&self) -> Option<&P> {
        self.entries.get(self.pick?)?.pick.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BONDS: Feature<u8, u8, u8> = Feature {
        id: FeatureId::Bonds,
        bind: 1,
        lifecycle: 1,
        pick: None,
    };
    const DENSITY: Feature<u8, u8, u8> = Feature {
        id: FeatureId::Density,
        bind: 2,
        lifecycle: 2,
        pick: Some(9),
    };

    #[test]
    fn deterministic_bind_and_reverse_release() {
        const REGISTRY: FeatureRegistry<u8, u8, u8> = FeatureRegistry::new(&[BONDS, DENSITY]);
        let mut ids = vec![];
        REGISTRY
            .bind(|id| {
                ids.push(*id);
                Ok::<_, ()>(())
            })
            .unwrap();
        assert_eq!(ids, [1, 2]);
        for (event, order) in [
            (DocumentEvent::DensityReady, [1, 2]),
            (DocumentEvent::Close, [2, 1]),
            (DocumentEvent::ResetStructure, [2, 1]),
            (DocumentEvent::DensityClosed, [2, 1]),
        ] {
            ids.clear();
            REGISTRY.lifecycle(event, |id, _| ids.push(*id));
            assert_eq!(ids, order);
        }
        assert_eq!(REGISTRY.pick(), Some(&9));
    }

    #[test]
    fn empty_registry_leaves_picking_to_builtin_path() {
        const REGISTRY: FeatureRegistry<(), (), ()> = FeatureRegistry::new(&[]);
        assert!(REGISTRY.pick().is_none());
        REGISTRY.lifecycle(DocumentEvent::Close, |_, _| panic!("empty registry"));
    }

    #[test]
    #[should_panic(expected = "duplicate feature")]
    fn duplicate_features_are_rejected() {
        FeatureRegistry::new(&[BONDS, BONDS]);
    }

    #[test]
    #[should_panic(expected = "multiple exclusive feature pick tools")]
    fn unsupported_multiple_pickers_are_rejected() {
        const OTHER: Feature<u8, u8, u8> = Feature {
            pick: Some(1),
            ..BONDS
        };
        FeatureRegistry::new(&[OTHER, DENSITY]);
    }
}
