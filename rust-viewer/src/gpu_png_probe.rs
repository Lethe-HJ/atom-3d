//! Explicit image capture from one coherent draw. GPU requests are serialized;
//! rendering and mapping do not depend on the asynchronous PNG encoder.
use super::{
    depth_target, texture_target, Gpu, SceneLayers, SceneTargets, SAMPLE_COUNTS, VIEW_CLEAR,
};
use crate::image_layout::Layout;
use js_sys::{Object, Reflect, Uint8Array};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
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
    lost: Arc<AtomicBool>,
    #[cfg(feature = "png-ui")]
    coverage: (u32, super::CaptureCoverage),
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
    #[cfg(feature = "png-ui")]
    if let Ok(event) = web_sys::Event::new("atom3d-image-result") {
        let _ = window.dispatch_event(&event);
    }
}
fn fail(window: &web_sys::Window, id: f64, error: &str) {
    let result = Object::new();
    set(&result, "id", id.into());
    set(&result, "error", error.into());
    publish(window, result);
}

/// Bypass an unavailable headless compositor in the development probe only.
#[cfg(feature = "png-capture-probe")]
pub(super) fn detached() -> bool {
    web_sys::window().is_some_and(|window| {
        read(window.as_ref(), "__atom3dCaptureDetached").as_bool() == Some(true)
    })
}

pub(super) fn submit(
    gpu: &Gpu,
    layers: &SceneLayers<'_>,
    #[cfg(feature = "png-ui")] coverage: super::CaptureCoverage,
) {
    #[cfg(feature = "png-ui")]
    if let Some(window) = web_sys::window() {
        options(gpu, layers, &window);
    }
    let _ = encode(
        gpu,
        layers,
        #[cfg(feature = "png-ui")]
        coverage,
    );
}

#[cfg(feature = "png-ui")]
fn options(gpu: &Gpu, layers: &SceneLayers<'_>, window: &web_sys::Window) {
    if read(window.as_ref(), "__atom3dPngOptionsWanted").as_bool() != Some(true) {
        return;
    }
    let [w, h] = [gpu.config.width, gpu.config.height];
    let samples = SAMPLE_COUNTS[layers.mode];
    let limits = gpu.device.limits();
    let previous = read(window.as_ref(), "__atom3dPngOptions");
    let key = |v: &JsValue, name: &str, n: f64| read(v, name).as_f64() == Some(n);
    if key(&previous, "baseWidth", w.into())
        && key(&previous, "baseHeight", h.into())
        && key(&previous, "samples", samples.into())
        && key(
            &previous,
            "maxDimension",
            limits.max_texture_dimension_2d.into(),
        )
        && key(&previous, "maxBuffer", limits.max_buffer_size as f64)
    {
        return;
    }
    let obj = Object::new();
    set(&obj, "baseWidth", w.into());
    set(&obj, "baseHeight", h.into());
    set(&obj, "samples", samples.into());
    set(&obj, "maxDimension", limits.max_texture_dimension_2d.into());
    set(&obj, "maxBuffer", (limits.max_buffer_size as f64).into());
    let fits = |w, h| {
        Layout::new(
            w,
            h,
            samples,
            limits.max_texture_dimension_2d,
            limits.max_buffer_size,
        )
        .is_ok()
    };
    set(&obj, "one", fits(w, h).into());
    set(
        &obj,
        "two",
        fits(w.saturating_mul(2), h.saturating_mul(2)).into(),
    );
    if let Some(best) = Layout::largest_exact_aspect(
        w,
        h,
        samples,
        limits.max_texture_dimension_2d,
        limits.max_buffer_size,
    ) {
        set(&obj, "bestWidth", best.width.into());
        set(&obj, "bestHeight", best.height.into());
    }
    set(window.as_ref(), "__atom3dPngOptions", obj.into());
    if let Ok(event) = web_sys::Event::new("atom3d-image-options") {
        let _ = window.dispatch_event(&event);
    }
}

fn encode(
    gpu: &Gpu,
    layers: &SceneLayers<'_>,
    #[cfg(feature = "png-ui")] coverage: super::CaptureCoverage,
) -> Option<()> {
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
    let [w, h] = [gpu.config.width, gpu.config.height];
    let valid = |key: &str, expected: f64| read(&request, key).as_f64() == Some(expected);
    let dimensions = if read(&request, "width").is_undefined() {
        // Raw-scale probes are for development instrumentation only.
        #[cfg(feature = "png-capture-probe")]
        {
            match read(&request, "scale").as_f64() {
                Some(1.) => Some((w, h)),
                Some(2.) => w.checked_mul(2).zip(h.checked_mul(2)),
                _ => None,
            }
        }
        #[cfg(not(feature = "png-capture-probe"))]
        None
    } else {
        if !valid("baseWidth", w.into())
            || !valid("baseHeight", h.into())
            || !valid("samples", samples.into())
        {
            fail(&window, id, "视图尺寸或抗锯齿已变化，请重新确认导出尺寸。");
            return None;
        }
        let dimension = |name: &str| {
            let v = read(&request, name).as_f64()?;
            (v > 0. && v <= u32::MAX as f64 && v.fract() == 0.).then_some(v as u32)
        };
        dimension("width")
            .zip(dimension("height"))
            .filter(|&(x, y)| {
                u64::from(x) * u64::from(h) == u64::from(y) * u64::from(w)
                    && u64::from(x) <= 2 * u64::from(w)
                    && u64::from(y) <= 2 * u64::from(h)
            })
    };
    let Some((width, height)) = dimensions else {
        fail(&window, id, "请选择有效的等比例导出尺寸。");
        return None;
    };
    let layout = Layout::new(
        width,
        height,
        samples,
        limits.max_texture_dimension_2d,
        limits.max_buffer_size,
    )
    .map_err(|error| fail(&window, id, error))
    .ok()?;
    gpu.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut commands = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("isolated image export"),
        });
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
        &mut commands,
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
    #[cfg(feature = "png-capture-probe")]
    let stride = if read(&request, "forceError").as_bool() == Some(true) {
        4
    } else {
        layout.stride
    };
    #[cfg(not(feature = "png-capture-probe"))]
    let stride = layout.stride;
    commands.copy_texture_to_buffer(
        color.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride),
                rows_per_image: Some(layout.height),
            },
        },
        extent,
    );
    set(window.as_ref(), BUSY, true.into());
    gpu.queue.submit([commands.finish()]);
    // Initiate both pop operations before yielding: they only cover export work.
    let validation = gpu.device.pop_error_scope();
    let allocation = gpu.device.pop_error_scope();
    let capture = Capture {
        window,
        id,
        shades: (bgra, srgb),
        samples,
        layout,
        buffer,
        lost: gpu.lost.clone(),
        #[cfg(feature = "png-ui")]
        coverage: (gpu.atom_count, coverage),
    };
    wasm_bindgen_futures::spawn_local(async move {
        let a = validation.await;
        let b = allocation.await;
        if a.is_some() || b.is_some() || capture.lost.load(Ordering::Relaxed) {
            fail(
                &capture.window,
                capture.id,
                "无法绘制导出图像。请缩小导出尺寸后重试。",
            );
        } else {
            capture.map();
        }
    });
    None
}

impl Capture {
    pub(super) fn map(self) {
        let buffer = self.buffer.clone();
        self.buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |mapped| {
                if mapped.is_err() || self.lost.load(Ordering::Relaxed) {
                    fail(&self.window, self.id, "Capture readback failed.");
                    return;
                }
                let Some(mapping) = buffer.slice(..).get_mapped_range_as_array_buffer() else {
                    buffer.destroy();
                    fail(&self.window, self.id, "Browser mapping unavailable.");
                    return;
                };
                let view = Uint8Array::new(&mapping);
                let pixels = view.slice(0, view.length());
                // wgpu 24.0.5 tracks JS map ranges but does not give the caller
                // a BufferView token to remove them. This readback is single-use.
                // Destroy, rather than unmap/reuse, it after the independent copy.
                buffer.destroy();
                if mapping.byte_length() != 0 || pixels.length() as usize != self.layout.padded {
                    fail(
                        &self.window,
                        self.id,
                        "Independent capture storage invalid.",
                    );
                    return;
                }
                let result = Object::new();
                set(&result, "id", self.id.into());
                set(&result, "width", self.layout.width.into());
                set(&result, "height", self.layout.height.into());
                set(&result, "samples", self.samples.into());
                set(&result, "bgra", self.shades.0.into());
                set(&result, "srgb", self.shades.1.into());
                #[cfg(feature = "png-ui")]
                {
                    let (drawn, coverage) = self.coverage;
                    set(&result, "drawn", drawn.into());
                    if let Some(total) = coverage.total {
                        set(&result, "total", total.into());
                    }
                    if let Some(loaded) = coverage.loaded {
                        set(&result, "loaded", loaded.into());
                    }
                    set(&result, "partial", coverage.partial.into());
                    set(&result, "virtualAtoms", coverage.virtual_atoms.into());
                }
                set(&result, "pixels", pixels.into());
                publish(&self.window, result);
            });
    }
}
