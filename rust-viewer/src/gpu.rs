use bytemuck::{Pod, Zeroable};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use web_sys::HtmlCanvasElement;

use crate::{
    atom_upload::AtomUpload,
    display_style::{display_radius_byte, SphereRadii},
    render_mesh::{MeshGeometry, MeshHandle, MeshSlot},
    structure::Structure,
    view::{DisplayModel, View},
};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Camera {
    view: [[f32; 4]; 4],
    projection: [[f32; 4]; 4],
    params: [f32; 4],
    selection: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Instance {
    point: [f32; 3],
    color: [u8; 4],
}

const ATOM_LAYOUT: [wgpu::VertexAttribute; 2] =
    wgpu::vertex_attr_array![0 => Float32x3, 1 => Unorm8x4];
const CELL_LAYOUT: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![0 => Float32x3];
// Two 32-bit slots per edge. B uses its high three bits for the order;
// even the maximum WebGPU storage binding cannot contain 2^29 atom records.
const INDEXED_BOND_LAYOUT: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![0 => Uint32x2];
const BOND_INDEX_MASK: u32 = (1 << 29) - 1;
const MAX_DRAW_INDEXED_BONDS: usize = 262_144;
const ATOM_STRIDE: u64 = std::mem::size_of::<Instance>() as u64;
const _: () = assert!(std::mem::size_of::<Instance>() == crate::atom_upload::RECORD_BYTES);
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth24Plus;

#[cfg(any(feature = "png-capture-probe", feature = "png-ui"))]
#[path = "gpu_png_probe.rs"]
mod png_probe;

#[cfg(feature = "png-ui")]
#[derive(Clone, Copy)]
pub(crate) struct CaptureCoverage {
    pub total: Option<u32>,
    pub loaded: Option<u32>,
    pub partial: bool,
    pub virtual_atoms: bool,
}

const VIEW_CLEAR: wgpu::Color = wgpu::Color {
    r: 0.035,
    g: 0.055,
    b: 0.08,
    a: 1.0,
};
const SAMPLE_COUNTS: [u32; 2] = [1, 4];
// Bound the temporary MSAA color/depth allocation to roughly 256 MiB at 4K.
const MAX_SHELL_MSAA_PIXELS: u64 = 8_388_608;

const MESH_LAYOUT: [wgpu::VertexAttribute; 2] =
    wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3];

#[derive(Default)]
struct GpuMesh {
    vertices: Option<wgpu::Buffer>,
    indices: Option<wgpu::Buffer>,
    count: u32,
    staging: Vec<[[f32; 3]; 2]>,
    opacity: f32,
}

impl GpuMesh {
    fn set_opacity(&mut self, opacity: f32) {
        self.opacity = if opacity.is_finite() {
            opacity.clamp(0.0, 1.0)
        } else {
            0.0
        };
    }
}

pub struct Gpu {
    #[cfg(feature = "png-capture-probe")]
    probe_detached: bool,
    pipelines: PipelineSet,
    shell_msaa: Option<(wgpu::TextureView, wgpu::TextureView)>,
    shell: MeshSlot<GpuMesh>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    depth: wgpu::TextureView,
    atom_storage_layout: wgpu::BindGroupLayout,
    atom_storage: Option<wgpu::BindGroup>,
    atom_storage_slots: u32,
    atom_vertices: Option<wgpu::Buffer>,
    cell_vertices: Option<wgpu::Buffer>,
    indexed_bond_vertices: Option<wgpu::Buffer>,
    indexed_bond_capacity: u64,
    indexed_bond_uploaded: Vec<[u32; 2]>,
    indexed_bond_staging: Vec<[u32; 2]>,
    bond_count: u32,
    bond_lane_count: u32,
    atom_count: u32,
    model_revision: u64,
    atom_capacity: u64,
    atom_staging: Vec<Instance>,
    cell_count: u32,
    camera: wgpu::Buffer,
    bindings: wgpu::BindGroup,
    lost: Arc<AtomicBool>,
}

impl Gpu {
    pub async fn new(canvas: HtmlCanvasElement) -> Result<Self, String> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::BROWSER_WEBGPU,
            ..Default::default()
        });
        let surface = instance
            .create_surface(wgpu::SurfaceTarget::Canvas(canvas))
            .map_err(|e| format!("无法建立 WebGPU 画布：{e}"))?;
        let adapter = instance.request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(&surface), ..Default::default()
        }).await.ok_or("没有可用的 WebGPU 设备。请用最新版 Chrome 在 HTTPS 或 localhost 打开，并检查图形加速。")?;
        let (device, queue) = adapter
            .request_device(
                &wgpu::DeviceDescriptor {
                    label: Some("atom-3d"),
                    required_features: wgpu::Features::empty(),
                    required_limits: wgpu::Limits::default(),
                    memory_hints: wgpu::MemoryHints::default(),
                },
                None,
            )
            .await
            .map_err(|e| format!("无法初始化 WebGPU 设备：{e}"))?;
        let lost = Arc::new(AtomicBool::new(false));
        let signal = lost.clone();
        // In wgpu 24 the browser device-lost callback is dropped before its JS promise resolves.
        // Report uncaptured GPU failures instead of registering this upstream callback.
        device.on_uncaptured_error(Box::new(move |error: wgpu::Error| {
            let message = error.to_string();
            if message.to_lowercase().contains("lost") {
                signal.store(true, Ordering::Relaxed);
            }
            if let Some(status) = web_sys::window()
                .and_then(|w| w.document())
                .and_then(|d| d.get_element_by_id("status"))
            {
                status.set_text_content(Some(&format!("WebGPU 错误：{message}")));
            }
            web_sys::console::error_1(&message.into());
        }));
        let config = surface
            .get_default_config(&adapter, 1, 1)
            .ok_or("WebGPU 设备不支持此画布。")?;
        #[cfg(feature = "png-capture-probe")]
        let probe_detached = png_probe::detached();
        #[cfg(not(feature = "png-capture-probe"))]
        let probe_detached = false;
        if !probe_detached {
            surface.configure(&device, &config);
        }
        let depth = depth_target(&device, 1, 1, 1);
        let camera = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("camera"),
            size: std::mem::size_of::<Camera>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let binding_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("camera layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("camera binding"),
            layout: &binding_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: camera.as_entire_binding(),
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("scene layout"),
            bind_group_layouts: &[&binding_layout],
            push_constant_ranges: &[],
        });
        let atom_storage_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("shared atom positions layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: std::num::NonZeroU64::new(ATOM_STRIDE),
                    },
                    count: None,
                }],
            });
        let indexed_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("indexed bond layout"),
            bind_group_layouts: &[&binding_layout, &atom_storage_layout],
            push_constant_ranges: &[],
        });
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("atoms, bonds and crystal cell"),
            source: wgpu::ShaderSource::Wgsl(include_str!("scene.wgsl").into()),
        });
        let mut pipelines = PipelineSet {
            shader,
            layout,
            indexed_layout,
            shell_shader: None,
            atoms: [None, None],
            cell: [None, None],
            indexed_bonds: [None, None],
            shell_depth: [None, None],
            shell_color: [None, None],
        };
        // The built-in scene only uses 1× atoms and cell lines. Everything
        // else first compiles when an actual draw requires it.
        pipelines.ensure(&device, config.format, 0, true, true, false, false);
        if let Some(error) = device.pop_error_scope().await {
            return Err(format!("WebGPU 渲染管线初始化失败：{error}"));
        }
        Ok(Self {
            #[cfg(feature = "png-capture-probe")]
            probe_detached,
            pipelines,
            shell_msaa: None,
            shell: MeshSlot::default(),
            surface,
            device,
            queue,
            config,
            depth,
            atom_storage_layout,
            atom_storage: None,
            atom_storage_slots: 0,
            atom_vertices: None,
            cell_vertices: None,
            indexed_bond_vertices: None,
            indexed_bond_capacity: 0,
            indexed_bond_uploaded: Vec::new(),
            indexed_bond_staging: Vec::new(),
            bond_count: 0,
            bond_lane_count: 1,
            atom_count: 0,
            model_revision: 0,
            atom_capacity: 0,
            atom_staging: Vec::new(),
            cell_count: 0,
            camera,
            bindings,
            lost,
        })
    }

    pub fn max_side(&self) -> u32 {
        self.device.limits().max_texture_dimension_2d
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if self.is_lost() {
            return;
        }
        if width == self.config.width && height == self.config.height {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        if !self.is_probe_detached() {
            self.surface.configure(&self.device, &self.config);
        }
        self.depth = depth_target(&self.device, width, height, 1);
        self.shell_msaa = None;
    }

    pub fn is_lost(&self) -> bool {
        self.lost.load(Ordering::Relaxed)
    }

    pub(crate) fn model_revision(&self) -> u64 {
        self.model_revision
    }

    pub fn set_model(&mut self, s: &Structure, display: &DisplayModel) -> Result<(), String> {
        if self.is_lost() {
            return Err("WebGPU 设备已断开，请重新加载页面。".into());
        }
        let count = display.points.len();
        if count != s.elements().len() {
            return Err("原子坐标与元素数量不一致。".into());
        }
        let limits = self.device.limits();
        let limit = limits
            .max_buffer_size
            .min(u64::from(limits.max_storage_buffer_binding_size));
        let plan = AtomUpload::plan(count, self.atom_capacity, limit)
            .ok_or("当前原子预览超出普通渲染缓冲预算。")?;

        // One arena preserves global instance slots, and the same read-only
        // storage binding still covers both endpoints of every visible bond.
        if plan.capacity > self.atom_capacity {
            let vertices = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("shared atom vertex and bond position buffer"),
                size: plan.capacity,
                usage: wgpu::BufferUsages::VERTEX
                    | wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let storage = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("shared atom positions"),
                layout: &self.atom_storage_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: vertices.as_entire_binding(),
                }],
            });
            self.atom_capacity = plan.capacity;
            self.atom_storage_slots = (plan.capacity / ATOM_STRIDE) as u32;
            self.atom_vertices = Some(vertices);
            self.atom_storage = Some(storage);
        }
        if let Some(vertices) = &self.atom_vertices {
            for slots in plan.blocks() {
                self.atom_staging.clear();
                self.atom_staging.extend(
                    display.points[slots.clone()]
                        .iter()
                        .zip(&s.elements()[slots.clone()])
                        .map(|(point, element)| {
                            let [r, g, b] = element.rgb();
                            Instance {
                                point: point.to_array(),
                                color: [r, g, b, display_radius_byte(*element)],
                            }
                        }),
                );
                self.queue.write_buffer(
                    vertices,
                    slots.start as u64 * ATOM_STRIDE,
                    bytemuck::cast_slice(&self.atom_staging),
                );
            }
        }

        let coords: Vec<_> = display.cell_lines.iter().map(|p| p.to_array()).collect();
        self.cell_vertices = (!coords.is_empty()).then(|| {
            let data: &[u8] = bytemuck::cast_slice(&coords);
            let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("cell lines"),
                size: data.len() as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.queue.write_buffer(&buffer, 0, data);
            buffer
        });
        self.atom_count = count as u32;
        self.cell_count = coords.len() as u32;
        self.model_revision = self.model_revision.wrapping_add(1);
        // Snapshot-local bond slots must be revalidated before drawing new atoms.
        self.bond_count = 0;
        Ok(())
    }
    /// Preview changes only the position words of one existing draw slot.
    /// The original snapshot and revision remain authoritative.
    pub(crate) fn write_atom_preview(
        &self,
        revision: u64,
        slot: usize,
        position: glam::Vec3,
    ) -> bool {
        if revision != self.model_revision
            || slot >= self.atom_count as usize
            || !position.is_finite()
            || self.is_lost()
        {
            return false;
        }
        let Some(vertices) = &self.atom_vertices else {
            return false;
        };
        self.queue.write_buffer(
            vertices,
            slot as u64 * ATOM_STRIDE,
            bytemuck::bytes_of(&position.to_array()),
        );
        true
    }

    /// Endpoints are zero-based slots in the latest `set_model` snapshot.
    /// Uploads only packed edges, reusing the atom position buffer in the shader.
    pub fn set_indexed_bonds(&mut self, edges: &[([u32; 2], u8)]) {
        self.bond_count = 0;
        self.bond_lane_count = 1;
        if self.is_lost() || self.atom_storage.is_none() || edges.is_empty() {
            return;
        }
        let slots = self
            .atom_count
            .min(self.atom_storage_slots)
            .min(BOND_INDEX_MASK + 1);
        self.indexed_bond_staging.clear();
        for &([first, second], order) in edges.iter().take(MAX_DRAW_INDEXED_BONDS) {
            if first >= slots || second >= slots || first == second || !(1..=4).contains(&order) {
                continue;
            }
            self.bond_lane_count =
                self.bond_lane_count
                    .max(if order == 4 { 2 } else { u32::from(order) });
            self.indexed_bond_staging
                .push([first, second | (u32::from(order) << 29)]);
        }
        self.bond_count = self.indexed_bond_staging.len() as u32;
        if self.bond_count == 0 || self.indexed_bond_staging == self.indexed_bond_uploaded {
            return;
        }
        let bytes: &[u8] = bytemuck::cast_slice(&self.indexed_bond_staging);
        let size = bytes.len() as u64;
        if size > self.indexed_bond_capacity {
            self.indexed_bond_capacity = size.next_power_of_two();
            self.indexed_bond_vertices = Some(self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("compact indexed bond edges"),
                size: self.indexed_bond_capacity,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        if let Some(vertices) = &self.indexed_bond_vertices {
            self.queue.write_buffer(vertices, 0, bytes);
            std::mem::swap(
                &mut self.indexed_bond_uploaded,
                &mut self.indexed_bond_staging,
            );
        }
    }

    pub(crate) fn create_nearest_shell(&mut self) -> Option<MeshHandle> {
        self.shell.insert(GpuMesh::default())
    }

    pub(crate) fn remove_mesh(&mut self, handle: MeshHandle) {
        self.shell.remove(handle);
    }

    pub(crate) fn set_mesh_opacity(&mut self, handle: MeshHandle, opacity: f32) {
        if let Some(mesh) = self.shell.get_mut(handle) {
            mesh.set_opacity(opacity);
        }
    }

    /// Update a registered shell, reusing staging and GPU allocations.
    pub(crate) fn update_mesh(
        &mut self,
        handle: MeshHandle,
        geometry: MeshGeometry<'_>,
        opacity: f32,
    ) -> bool {
        let lost = self.is_lost();
        let Some(mesh) = self.shell.get_mut(handle) else {
            return false;
        };
        mesh.count = 0;
        mesh.set_opacity(opacity);
        let MeshGeometry {
            positions,
            normals,
            indices,
        } = geometry;
        if indices.is_empty() {
            return true;
        }
        let cap = self.device.limits().max_buffer_size.min(128 * 1024 * 1024);
        if lost || !geometry.fits(cap) {
            return false;
        }
        mesh.staging.clear();
        mesh.staging.extend(
            positions
                .iter()
                .copied()
                .zip(normals.iter().copied())
                .map(|(point, normal)| [point, normal]),
        );
        let upload = |buffer: &mut Option<wgpu::Buffer>, label, role, bytes: &[u8]| {
            let needed = bytes.len() as u64;
            if buffer.as_ref().map_or(true, |b| b.size() < needed) {
                *buffer = Some(self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(label),
                    size: needed.next_power_of_two().min(cap),
                    usage: role | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
            }
            self.queue
                .write_buffer(buffer.as_ref().expect("mesh buffer"), 0, bytes);
        };
        upload(
            &mut mesh.vertices,
            "mesh vertices",
            wgpu::BufferUsages::VERTEX,
            bytemuck::cast_slice(&mesh.staging),
        );
        upload(
            &mut mesh.indices,
            "mesh indices",
            wgpu::BufferUsages::INDEX,
            bytemuck::cast_slice(indices),
        );
        mesh.count = indices.len() as u32;
        true
    }

    fn is_probe_detached(&self) -> bool {
        #[cfg(feature = "png-capture-probe")]
        {
            self.probe_detached
        }
        #[cfg(not(feature = "png-capture-probe"))]
        {
            false
        }
    }

    pub fn draw(
        &mut self,
        view: &View,
        selected: Option<usize>,
        radii: SphereRadii,
        bond_radius: f32,
        monochrome: bool,
        show_bonds: bool,
        show_cell: bool,
        #[cfg(feature = "png-ui")] coverage: CaptureCoverage,
    ) -> Result<bool, String> {
        if self.is_lost() {
            return Err("WebGPU 设备已断开，请重新加载页面。".into());
        }
        let frame = if self.is_probe_detached() {
            None
        } else {
            Some(match self.surface.get_current_texture() {
                Ok(frame) => frame,
                Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                    self.surface.configure(&self.device, &self.config);
                    self.surface
                        .get_current_texture()
                        .map_err(|e| format!("恢复画布失败：{e}"))?
                }
                Err(wgpu::SurfaceError::Timeout) => return Ok(false),
                Err(e) => return Err(format!("WebGPU 绘制失败：{e}")),
            })
        };
        let (view, projection) =
            view.matrices(self.config.width as f32 / self.config.height as f32);
        let shell = self.shell.active();
        let opacity = shell.map_or(0., |mesh| mesh.opacity);
        self.queue.write_buffer(
            &self.camera,
            0,
            bytemuck::bytes_of(&Camera {
                view: view.to_cols_array_2d(),
                projection: projection.to_cols_array_2d(),
                params: [radii.ball, opacity, bond_radius, radii.per_angstrom],
                selection: [
                    selected.map(|i| i as u32).unwrap_or(u32::MAX),
                    u32::from(monochrome),
                    0,
                    0,
                ],
            }),
        );
        let mesh_visible = shell.is_some_and(|mesh| mesh.opacity > 0.0 && mesh.count > 0);
        let [w, h] = [self.config.width, self.config.height];
        let aa = mesh_visible && u64::from(w) * u64::from(h) <= MAX_SHELL_MSAA_PIXELS;
        if aa {
            self.shell_msaa.get_or_insert_with(|| {
                (
                    texture_target(
                        &self.device,
                        w,
                        h,
                        SAMPLE_COUNTS[1],
                        self.config.format,
                        "shell MSAA color",
                    ),
                    depth_target(&self.device, w, h, SAMPLE_COUNTS[1]),
                )
            });
        } else {
            self.shell_msaa = None;
        }
        let mode = usize::from(aa);
        let cell_vertices = self.cell_vertices.as_ref().filter(|_| show_cell);
        self.pipelines.ensure(
            &self.device,
            self.config.format,
            mode,
            self.atom_count > 0 && self.atom_vertices.is_some(),
            cell_vertices.is_some(),
            show_bonds
                && self.bond_count > 0
                && self.indexed_bond_vertices.is_some()
                && self.atom_storage.is_some(),
            mesh_visible,
        );
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("view commands"),
            });
        let layers = SceneLayers {
            mode,
            cell_vertices,
            show_bonds,
            mesh: shell.filter(|_| mesh_visible),
        };
        if let Some(frame) = &frame {
            let color = frame
                .texture
                .create_view(&wgpu::TextureViewDescriptor::default());
            let (pass_color, pass_depth, resolve) = match &self.shell_msaa {
                Some((c, d)) => (c, d, Some(&color)),
                None => (&color, &self.depth, None),
            };
            self.encode_scene_pass(
                &mut encoder,
                SceneTargets {
                    color: pass_color,
                    depth: pass_depth,
                    resolve,
                    clear: VIEW_CLEAR,
                },
                &layers,
            );
        }
        self.queue.submit([encoder.finish()]);
        if let Some(frame) = frame {
            frame.present();
        }
        // Optional capture uses the same uploaded geometry and camera, but
        // independent validation and submission, before any later frame writes.
        #[cfg(any(feature = "png-capture-probe", feature = "png-ui"))]
        png_probe::submit(
            self,
            &layers,
            #[cfg(feature = "png-ui")]
            coverage,
        );
        Ok(true)
    }

    fn encode_scene_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        targets: SceneTargets<'_>,
        layers: &SceneLayers<'_>,
    ) {
        let SceneTargets {
            color,
            depth,
            resolve,
            clear,
        } = targets;
        let SceneLayers {
            mode,
            cell_vertices,
            show_bonds,
            mesh,
        } = *layers;
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("structure frame"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: color,
                    resolve_target: resolve,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear),
                        store: if resolve.is_some() {
                            wgpu::StoreOp::Discard
                        } else {
                            wgpu::StoreOp::Store
                        },
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_bind_group(0, &self.bindings, &[]);
            if let Some(lines) = cell_vertices {
                pass.set_pipeline(self.pipelines.cell[mode].as_ref().expect("active pipeline"));
                pass.set_vertex_buffer(0, lines.slice(..));
                pass.draw(0..self.cell_count, 0..1);
            }
            if show_bonds && self.bond_count != 0 {
                if let (Some(edges), Some(positions)) =
                    (&self.indexed_bond_vertices, &self.atom_storage)
                {
                    pass.set_pipeline(
                        self.pipelines.indexed_bonds[mode]
                            .as_ref()
                            .expect("active pipeline"),
                    );
                    pass.set_bind_group(1, positions, &[]);
                    pass.set_vertex_buffer(0, edges.slice(..));
                    pass.draw(0..6 * self.bond_lane_count, 0..self.bond_count);
                }
            }
            if let Some(atoms) = self.atom_vertices.as_ref().filter(|_| self.atom_count != 0) {
                pass.set_pipeline(
                    self.pipelines.atoms[mode]
                        .as_ref()
                        .expect("active pipeline"),
                );
                pass.set_vertex_buffer(0, atoms.slice(..));
                pass.draw(0..6, 0..self.atom_count);
            }
            if let Some(mesh) = mesh {
                if let (Some(vertices), Some(indices)) = (&mesh.vertices, &mesh.indices) {
                    pass.set_vertex_buffer(0, vertices.slice(..));
                    pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
                    // Blend only the nearest visible shell against the atom scene.
                    // Without this, transparent back-facing triangles accumulate in
                    // mesh order and show through at grazing angles.
                    for pipeline in [
                        &self.pipelines.shell_depth[mode],
                        &self.pipelines.shell_color[mode],
                    ] {
                        pass.set_pipeline(pipeline.as_ref().expect("active shell pipeline"));
                        pass.draw_indexed(0..mesh.count, 0, 0..1);
                    }
                }
            }
        }
    }
}

struct SceneTargets<'a> {
    color: &'a wgpu::TextureView,
    depth: &'a wgpu::TextureView,
    resolve: Option<&'a wgpu::TextureView>,
    clear: wgpu::Color,
}

struct SceneLayers<'a> {
    mode: usize,
    cell_vertices: Option<&'a wgpu::Buffer>,
    show_bonds: bool,
    mesh: Option<&'a GpuMesh>,
}

struct PipelineSet {
    shader: wgpu::ShaderModule,
    shell_shader: Option<wgpu::ShaderModule>,
    layout: wgpu::PipelineLayout,
    indexed_layout: wgpu::PipelineLayout,
    atoms: [Option<wgpu::RenderPipeline>; 2],
    cell: [Option<wgpu::RenderPipeline>; 2],
    indexed_bonds: [Option<wgpu::RenderPipeline>; 2],
    shell_depth: [Option<wgpu::RenderPipeline>; 2],
    shell_color: [Option<wgpu::RenderPipeline>; 2],
}

impl PipelineSet {
    fn ensure(
        &mut self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        mode: usize,
        draw_atoms: bool,
        draw_cell: bool,
        draw_bonds: bool,
        draw_shell: bool,
    ) {
        let samples = SAMPLE_COUNTS[mode];
        let create_pipeline = |label,
                               vertex,
                               fragment,
                               buffers: &[wgpu::VertexBufferLayout<'_>],
                               topology,
                               active_layout: &wgpu::PipelineLayout,
                               sample_count| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(active_layout),
                vertex: wgpu::VertexState {
                    module: &self.shader,
                    entry_point: Some(vertex),
                    buffers,
                    compilation_options: Default::default(),
                },
                primitive: wgpu::PrimitiveState {
                    topology,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH,
                    depth_write_enabled: true,
                    depth_compare: wgpu::CompareFunction::LessEqual,
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: sample_count,
                    ..Default::default()
                },
                fragment: Some(wgpu::FragmentState {
                    module: &self.shader,
                    entry_point: Some(fragment),
                    compilation_options: Default::default(),
                    targets: &[Some(format.into())],
                }),
                multiview: None,
                cache: None,
            })
        };
        if draw_atoms && self.atoms[mode].is_none() {
            self.atoms[mode] = Some(create_pipeline(
                "atoms",
                "atoms_vs",
                "atoms_fs",
                &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Instance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &ATOM_LAYOUT,
                }],
                wgpu::PrimitiveTopology::TriangleList,
                &self.layout,
                samples,
            ));
        }
        if draw_cell && self.cell[mode].is_none() {
            self.cell[mode] = Some(create_pipeline(
                "cell",
                "cell_vs",
                "cell_fs",
                &[wgpu::VertexBufferLayout {
                    array_stride: 12,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &CELL_LAYOUT,
                }],
                wgpu::PrimitiveTopology::LineList,
                &self.layout,
                samples,
            ));
        }
        if draw_bonds && self.indexed_bonds[mode].is_none() {
            self.indexed_bonds[mode] = Some(create_pipeline(
                "indexed bond impostors",
                "indexed_bonds_vs",
                "bonds_fs",
                &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<[u32; 2]>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &INDEXED_BOND_LAYOUT,
                }],
                wgpu::PrimitiveTopology::TriangleList,
                &self.indexed_layout,
                samples,
            ));
        }
        if draw_shell && self.shell_depth[mode].is_none() {
            let shell_shader = self.shell_shader.get_or_insert_with(|| {
                device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("nearest shell shader"),
                    source: wgpu::ShaderSource::Wgsl(include_str!("density.wgsl").into()),
                })
            });
            let make_shell_pipeline = |prepass, sample_count| {
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(if prepass {
                        "shell nearest depth"
                    } else {
                        "shell color"
                    }),
                    layout: Some(&self.layout),
                    vertex: wgpu::VertexState {
                        module: shell_shader,
                        entry_point: Some("density_vs"),
                        buffers: &[wgpu::VertexBufferLayout {
                            array_stride: 24,
                            step_mode: wgpu::VertexStepMode::Vertex,
                            attributes: &MESH_LAYOUT,
                        }],
                        compilation_options: Default::default(),
                    },
                    primitive: wgpu::PrimitiveState::default(),
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: DEPTH,
                        depth_write_enabled: prepass,
                        depth_compare: if prepass {
                            wgpu::CompareFunction::LessEqual
                        } else {
                            wgpu::CompareFunction::Equal
                        },
                        stencil: Default::default(),
                        bias: Default::default(),
                    }),
                    multisample: wgpu::MultisampleState {
                        count: sample_count,
                        ..Default::default()
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: shell_shader,
                        entry_point: Some(if prepass {
                            "density_depth_fs"
                        } else {
                            "density_fs"
                        }),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: format,
                            blend: (!prepass).then_some(wgpu::BlendState::ALPHA_BLENDING),
                            write_mask: if prepass {
                                wgpu::ColorWrites::empty()
                            } else {
                                wgpu::ColorWrites::ALL
                            },
                        })],
                        compilation_options: Default::default(),
                    }),
                    multiview: None,
                    cache: None,
                })
            };
            self.shell_depth[mode] = Some(make_shell_pipeline(true, samples));
            self.shell_color[mode] = Some(make_shell_pipeline(false, samples));
        }
    }
}

fn depth_target(device: &wgpu::Device, width: u32, height: u32, samples: u32) -> wgpu::TextureView {
    texture_target(device, width, height, samples, DEPTH, "frame depth")
}

fn texture_target(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    samples: u32,
    format: wgpu::TextureFormat,
    label: &str,
) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: samples,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}
