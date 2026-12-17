//! Composition root for extension registration.
//! The registry is not consulted during rendering or Worker snapshot handling.
use super::*;
#[cfg(any(feature = "bond-inference", feature = "charge-density"))]
use crate::feature_registry::FeatureId;
use crate::feature_registry::{DocumentEvent, Feature, FeatureRegistry};

type Bind = fn(&State, &Document) -> Result<(), JsValue>;
type Lifecycle = fn(&mut App, DocumentEvent);
type Pick = fn(&mut App, &web_sys::DomRect, Vec2) -> bool;
type BrowserFeature = Feature<Bind, Lifecycle, Pick>;

const FEATURES: &[BrowserFeature] = &[
    #[cfg(feature = "bond-inference")]
    Feature {
        id: FeatureId::Bonds,
        bind: bond_browser::bind_inference,
        // Inference has no independent document resources. The core presenter
        // resets shared draw slots, and the structure Worker owns its cache.
        lifecycle: |_, _| {},
        pick: None,
    },
    #[cfg(feature = "charge-density")]
    Feature {
        id: FeatureId::Density,
        bind: density_browser::bind,
        lifecycle: density_browser::lifecycle,
        pick: Some(DensityPanel::click),
    },
];
const REGISTRY: FeatureRegistry<Bind, Lifecycle, Pick> = FeatureRegistry::new(FEATURES);

pub(super) fn bind(state: &State, document: &Document) -> Result<(), JsValue> {
    bond_browser::bind_builtin(state)?;
    REGISTRY.bind(|bind| bind(state, document))
}

pub(super) fn document(app: &mut App, event: DocumentEvent) {
    bond_browser::lifecycle(app, event);
    REGISTRY.lifecycle(event, |lifecycle, event| lifecycle(app, event));
}

/// An explicit feature tool may consume a click even when it missed. An
/// inactive tool returns false so core atom picking handles it unchanged.
pub(super) fn click(app: &mut App, rect: &web_sys::DomRect, ndc: Vec2) -> bool {
    REGISTRY.pick().is_some_and(|pick| pick(app, rect, ndc))
}
