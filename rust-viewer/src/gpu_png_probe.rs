//! Development-only wiring for an actual detached capture from one draw.
//! The normal build does not compile the bridge or poll for requests.
use super::{
    depth_target, texture_target, Gpu, SceneLayers, SceneTargets, SAMPLE_COUNTS, VIEW_CLEAR,
};
use crate::image_layout::Layout;
use js_sys::{Object, Reflect, Uint8Array};
use wasm_bindgen::JsValue;

const REQUEST: &str = "__atom3dPngProbeRequest";
const RESULT: &str = "__atom3dPngProbeResult";
const BUSY: &str = "__atom3dPngProbeBusy";

pub(super) struct Capture {
    window: web_sys::Window,
    id: f64,
    shades: (bool, bool),
    samples: u32,
    layout: Layout,
    buffer: wgpu::Buffer,
}

fn set(target: &JsValue, key: &str, value: JsValue) {
    let _ = Reflect::set(target, &key.into(), &value);
}
fn read(target: &JsValue, key: &str) -> JsValue {
    Reflect::get(target, &key.into()).unwrap_or(JsValue::UNDEFINED)
}
fn publish(window: &web_sys::Window, result: Object) {
    set(window.as_ref(), RESULT, result.into());
    set(window.as_ref(), BUSY, false.into());
}
fn fail(window: &web_sys::Window, id: f64, error: &str) {
    let result = Object::new();
    set(&result, "id", id.into());
    set(&result, "error", error.into());
    publish(window, result);
}

/// Bypass an unavailable headless compositor in the development probe only.
pub(super) fn detached() -> bool {
    web_sys::window().is_some_and(|window| {
        read(window.as_ref(), "__atom3dCaptureDetached").as_bool() == Some(true)
    })
}

pub(super) fn encode(
    gpu: &Gpu,
    commands: &mut wgpu::CommandEncoder,
    layers: &SceneLayers<'_>,
) -> Option<Capture> {
    let window = web_sys::window()?;
    let request = read(window.as_ref(), REQUEST);
    if request.is_undefined()
        || request.is_null()
        || read(window.as_ref(), BUSY).as_bool() == Some(true)
    {
        return None;
    }
    set(window.as_ref(), REQUEST, JsValue::UNDEFINED);
    let id = read(&request, "id").as_f64()?;
    let scale = match read(&request, "scale").as_f64() {
        Some(1.) => 1,
        Some(2.) => 2,
        _ => {
            fail(&window, id, "Choose 1× or 2× capture.");
            return None;
        }
    };
    let transparent = read(&request, "transparent").as_bool() == Some(true);
    let (bgra, srgb) = match gpu.config.format {
        wgpu::TextureFormat::Bgra8Unorm => (true, false),
        wgpu::TextureFormat::Bgra8UnormSrgb => (true, true),
        wgpu::TextureFormat::Rgba8Unorm => (false, false),
        wgpu::TextureFormat::Rgba8UnormSrgb => (false, true),
        _ => {
            fail(&window, id, "Unsupported capture color format.");
            return None;
        }
    };
    let limits = gpu.device.limits();
    let samples = SAMPLE_COUNTS[layers.mode];
    let layout = Layout::new(
        gpu.config.width.saturating_mul(scale),
        gpu.config.height.saturating_mul(scale),
        samples,
        limits.max_texture_dimension_2d,
        limits.max_buffer_size,
    )
    .map_err(|error| fail(&window, id, error))
    .ok()?;
    let extent = wgpu::Extent3d {
        width: layout.width,
        height: layout.height,
        depth_or_array_layers: 1,
    };
    let color = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("image export resolved color"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: gpu.config.format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let color_view = color.create_view(&Default::default());
    let multisample = (samples > 1).then(|| {
        texture_target(
            &gpu.device,
            layout.width,
            layout.height,
            samples,
            gpu.config.format,
            "image export MSAA",
        )
    });
    let depth = depth_target(&gpu.device, layout.width, layout.height, samples);
    gpu.encode_scene_pass(
        commands,
        SceneTargets {
            color: multisample.as_ref().unwrap_or(&color_view),
            depth: &depth,
            resolve: multisample.as_ref().map(|_| &color_view),
            clear: if transparent {
                wgpu::Color::TRANSPARENT
            } else {
                VIEW_CLEAR
            },
        },
        layers,
    );
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("image export readback"),
        size: layout.padded as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    commands.copy_texture_to_buffer(
        color.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(layout.stride),
                rows_per_image: Some(layout.height),
            },
        },
        extent,
    );
    set(window.as_ref(), BUSY, true.into());
    Some(Capture {
        window,
        id,
        shades: (bgra, srgb),
        samples,
        layout,
        buffer,
    })
}

impl Capture {
    pub(super) fn map(self) {
        let buffer = self.buffer.clone();
        self.buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |mapped| {
                if mapped.is_err() {
                    fail(&self.window, self.id, "Capture readback failed.");
                    return;
                }
                let view = buffer.slice(..).get_mapped_range();
                // Independent transferable storage; valid after GPU unmap and after
                // the current scene is edited and new frames are submitted.
                let pixels = Uint8Array::from(&view[..]);
                drop(view);
                buffer.unmap();
                let result = Object::new();
                set(&result, "id", self.id.into());
                set(&result, "width", self.layout.width.into());
                set(&result, "height", self.layout.height.into());
                set(&result, "samples", self.samples.into());
                set(&result, "bgra", self.shades.0.into());
                set(&result, "srgb", self.shades.1.into());
                set(&result, "pixels", pixels.into());
                publish(&self.window, result);
            });
    }
}
