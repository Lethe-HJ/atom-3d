#[cfg(any(all(target_arch = "wasm32", feature = "wasm-ui"), test))]
mod atom_upload;
pub mod bond_order;
#[cfg(any(all(target_arch = "wasm32", feature = "wasm-ui"), test))]
mod bond_policy;
pub mod bonds;
pub mod chgcar;
pub mod cif;
pub mod cif_lexer;
pub mod density_mesh;
#[cfg(all(
    target_arch = "wasm32",
    feature = "wasm-density",
    feature = "charge-density"
))]
mod density_wire;
#[cfg(any(all(target_arch = "wasm32", feature = "wasm-ui"), test))]
mod display_style;
#[cfg(any(all(target_arch = "wasm32", feature = "wasm-structure"), test))]
mod editor;
pub mod extxyz;
#[cfg(any(test, all(target_arch = "wasm32", feature = "wasm-image")))]
mod image_export;
#[cfg(any(
    test,
    all(
        target_arch = "wasm32",
        any(
            feature = "wasm-image",
            feature = "png-capture-probe",
            feature = "png-ui"
        )
    )
))]
mod image_layout;
pub mod molfile;
pub mod periodic;
pub mod periodic_index;
pub mod periodic_neighbors;
pub mod periodic_preview;
pub mod periodic_projection;
pub mod stream_scene;
pub mod structure;
pub mod surface_bvh;
pub mod trajectory;
pub mod view;
pub mod xyz_stream;

#[cfg(all(
    target_arch = "wasm32",
    any(
        feature = "wasm-ui",
        feature = "wasm-structure",
        feature = "wasm-trajectory"
    )
))]
mod snapshot_wire;
#[cfg(all(
    target_arch = "wasm32",
    any(feature = "wasm-structure", feature = "wasm-trajectory")
))]
mod stream_wire;

#[cfg(all(
    target_arch = "wasm32",
    any(feature = "wasm-ui", feature = "wasm-structure")
))]
pub(crate) const FIXTURE: &str = include_str!("../../public/structures/LiFePO4.json");

#[cfg(all(target_arch = "wasm32", feature = "wasm-ui"))]
mod browser;
#[cfg(all(target_arch = "wasm32", feature = "wasm-ui"))]
mod gpu;

#[cfg(all(target_arch = "wasm32", feature = "wasm-ui"))]
mod fps_browser;
#[cfg(any(all(target_arch = "wasm32", feature = "wasm-ui"), test))]
mod frame_rate;

#[cfg(any(all(target_arch = "wasm32", feature = "wasm-ui"), test))]
mod runtime;

#[cfg(any(all(target_arch = "wasm32", feature = "wasm-ui"), test))]
mod render_mesh;

#[cfg(any(all(target_arch = "wasm32", feature = "wasm-ui"), test))]
mod picking;

#[cfg(any(
    all(
        target_arch = "wasm32",
        feature = "wasm-ui",
        feature = "charge-density"
    ),
    test
))]
mod density_request;
#[cfg(any(
    all(
        target_arch = "wasm32",
        feature = "wasm-ui",
        feature = "charge-density"
    ),
    test
))]
mod feature_mesh;

#[cfg(any(all(target_arch = "wasm32", feature = "wasm-ui"), test))]
mod gesture;

#[cfg(any(all(target_arch = "wasm32", feature = "wasm-ui"), test))]
mod feature_registry;

#[cfg(any(
    all(
        target_arch = "wasm32",
        any(feature = "wasm-ui", feature = "wasm-structure")
    ),
    test
))]
pub(crate) const EDIT_LIMIT: u32 = 100_000;

#[cfg(any(test, all(target_arch = "wasm32", feature = "wasm-structure")))]
mod slab_basis;

#[cfg(any(test, all(target_arch = "wasm32", feature = "wasm-interface")))]
mod interface_match;
#[cfg(any(test, all(target_arch = "wasm32", feature = "wasm-interface")))]
mod interface_copy;
#[cfg(all(target_arch = "wasm32", feature = "wasm-interface"))]
mod interface_wire;

#[cfg(all(target_arch = "wasm32", feature = "wasm-interface-ui"))]
mod interface_ui;
