pub mod bond_order;
#[cfg(any(target_arch = "wasm32", test))]
mod bond_policy;
pub mod bonds;
pub mod chgcar;
pub mod density_mesh;
#[cfg(all(target_arch = "wasm32", feature = "charge-density"))]
mod density_wire;
#[cfg(any(target_arch = "wasm32", test))]
mod editor;
pub mod extxyz;
pub mod molfile;
pub mod periodic;
pub mod periodic_preview;
pub mod stream_scene;
pub mod structure;
pub mod surface_bvh;
pub mod trajectory;
pub mod view;
pub mod xyz_stream;

#[cfg(target_arch = "wasm32")]
mod stream_wire;

#[cfg(target_arch = "wasm32")]
pub(crate) const FIXTURE: &str = include_str!("../../public/structures/LiFePO4.json");

#[cfg(target_arch = "wasm32")]
mod browser;
#[cfg(target_arch = "wasm32")]
mod gpu;

#[cfg(target_arch = "wasm32")]
mod fps_browser;
#[cfg(any(target_arch = "wasm32", test))]
mod frame_rate;

#[cfg(any(target_arch = "wasm32", test))]
mod runtime;

#[cfg(any(target_arch = "wasm32", test))]
mod render_mesh;

#[cfg(any(target_arch = "wasm32", test))]
mod picking;

#[cfg(any(all(target_arch = "wasm32", feature = "charge-density"), test))]
mod density_request;
#[cfg(any(all(target_arch = "wasm32", feature = "charge-density"), test))]
mod feature_mesh;

#[cfg(any(target_arch = "wasm32", test))]
mod gesture;

#[cfg(any(target_arch = "wasm32", test))]
mod feature_registry;
