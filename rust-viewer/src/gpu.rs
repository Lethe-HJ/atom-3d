use bytemuck::{Pod, Zeroable};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use web_sys::HtmlCanvasElement;

use crate::{
    render_mesh::{MeshGeometry, MeshHandle, MeshSlot},
    structure::Structure,
    view::{DisplayModel, View},
};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Camera {
    view: [[f32; 4]; 4],
    projection: [[f32; 4]; 4],
    view_projection: [[f32; 4]; 4],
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
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth24Plus;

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
    cell_count: u32,
    camera: wgpu::Buffer,
    bindings: wgpu::BindGroup,
    lost: Arc<AtomicBool>,
    atom_variant: AtomVariant,
    #[cfg(feature = "bench-full-draw")]
    full_raster: Option<crate::full_raster::Raster>,
    #[cfg(feature = "bench-full-draw")]
    full_atom_chunks: Vec<(wgpu::Buffer, u32)>,
    #[cfg(feature = "bench-full-draw")]
    grid_fixture: Option<(f32, bool)>,
    #[cfg(feature = "bench-full-draw")]
    indexed_grid: Option<([u32; 2], u8)>,
    #[cfg(feature = "bench-full-draw")]
    js_xyz_expected: u32,
    #[cfg(feature = "bench-full-draw")]
    js_xyz_packed: bool,
    #[cfg(feature = "bench-full-draw")]
    js_xyz_staging: Vec<i16>,
}

#[derive(Clone, Copy)]
enum AtomVariant {
    Original,
    Strip,
    Points,
    Raster,
    RasterDirect,
    RasterPoints,
}
impl AtomVariant {
    fn from_page() -> Self {
        #[cfg(feature = "bench-full-draw")]
        if let Some(search) = web_sys::window().and_then(|w| w.location().search().ok()) {
            for param in search.trim_start_matches('?').split('&') {
                match param {
                    "fullDrawVariant=strip" => return Self::Strip,
                    "fullDrawVariant=points" => return Self::Points,
                    "fullDrawVariant=raster" => return Self::Raster,
                    "fullDrawVariant=raster-direct" => return Self::RasterDirect,
                    "fullDrawVariant=raster-points" => return Self::RasterPoints,
                    _ => {}
                }
            }
        }
        Self::Original
    }

    const fn vertices(self) -> u32 {
        match self {
            Self::Original | Self::Raster | Self::RasterDirect | Self::RasterPoints => 6,
            Self::Strip => 4,
            Self::Points => 1,
        }
    }
    const fn pipeline(self) -> (&'static str, &'static str, wgpu::PrimitiveTopology) {
        match self {
            Self::Original | Self::Raster | Self::RasterDirect | Self::RasterPoints => (
                "atoms_vs",
                "atoms_fs",
                wgpu::PrimitiveTopology::TriangleList,
            ),
            Self::Strip => (
                "strip_vs",
                "strip_fs",
                wgpu::PrimitiveTopology::TriangleStrip,
            ),
            Self::Points => ("points_vs", "points_fs", wgpu::PrimitiveTopology::PointList),
        }
    }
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
        surface.configure(&device, &config);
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
        let atom_variant = AtomVariant::from_page();
        let mut pipelines = PipelineSet {
            atom_variant,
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
            cell_count: 0,
            camera,
            bindings,
            lost,
            atom_variant,
            #[cfg(feature = "bench-full-draw")]
            full_raster: None,
            #[cfg(feature = "bench-full-draw")]
            full_atom_chunks: Vec::new(),
            #[cfg(feature = "bench-full-draw")]
            grid_fixture: None,
            #[cfg(feature = "bench-full-draw")]
            indexed_grid: None,
            #[cfg(feature = "bench-full-draw")]
            js_xyz_expected: 0,
            #[cfg(feature = "bench-full-draw")]
            js_xyz_packed: false,
            #[cfg(feature = "bench-full-draw")]
            js_xyz_staging: Vec::new(),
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
        self.surface.configure(&self.device, &self.config);
        self.depth = depth_target(&self.device, width, height, 1);
        self.shell_msaa = None;
    }

    pub fn is_lost(&self) -> bool {
        self.lost.load(Ordering::Relaxed)
    }

    pub(crate) fn model_revision(&self) -> u64 {
        self.model_revision
    }

    #[cfg(feature = "bench-full-draw")]
    pub(crate) fn set_grid_fixture(&mut self, count: u32, variant: &str) -> Result<(), String> {
        use crate::{full_raster::GRID_CHUNK, grid_bench::*};
        self.js_xyz_packed = variant == "raster-js-xyz-packed";
        let js_xyz = variant == "raster-js-xyz" || self.js_xyz_packed;
        let index = match variant {
            "raster-index" => 1,
            "raster-index-early" => 2,
            "raster-index-tiled" => 3,
            _ => 0,
        };
        if count > 100_000_000 && index == 0 && !js_xyz {
            return Err(
                "The explicit upload benchmark is capped at 100M; use an indexed grid variant."
                    .into(),
            );
        }
        let (packed, early, reverse) = match variant {
            "raster-direct" => (false, false, false),
            "raster" => (false, false, false),
            "raster-grid" => (true, false, false),
            "raster-grid-early" => (true, true, false),
            "raster-grid-reverse" => (true, true, true),
            _ if index != 0 || js_xyz => (true, false, false),
            _ => return Err(format!("unknown grid raster variant: {variant}")),
        };
        let columns = if count == 1_000_000_000 {
            32_000
        } else {
            columns(count)
        };
        let rows = grid_rows(count, columns);
        let scale = grid_scale(columns, rows);
        self.atom_variant = if variant == "raster" {
            AtomVariant::Raster
        } else {
            AtomVariant::RasterDirect
        };
        self.model_revision = self.model_revision.wrapping_add(1);
        self.full_atom_chunks.clear();
        self.grid_fixture = packed.then_some((scale as f32, early));
        self.full_raster = None;
        self.atom_vertices = None;
        self.cell_count = 0;
        self.bond_count = 0;
        self.atom_count = if js_xyz { 0 } else { count };
        self.js_xyz_expected = if js_xyz { count } else { 0 };
        self.indexed_grid = (index != 0).then_some(([columns, rows], index));
        if index != 0 || js_xyz {
            return Ok(());
        }
        let mut staging =
            Vec::<u32>::with_capacity(GRID_CHUNK as usize * if packed { 1 } else { 4 });
        for base in (0..count).step_by(GRID_CHUNK as usize) {
            let len = (count - base).min(GRID_CHUNK);
            staging.clear();
            for idx in base..base + len {
                let ordered = if reverse { count - 1 - idx } else { idx };
                if packed {
                    staging.push(packed_coordinates(ordered, count, columns, rows));
                } else {
                    let [x, y] = grid_point(ordered, count, columns, rows);
                    staging.extend_from_slice(
                        &[
                            (f64::from(x) * scale) as f32,
                            (f64::from(y) * scale) as f32,
                            0.0,
                        ]
                        .map(f32::to_bits),
                    );
                    staging.push(u32::from_le_bytes([133, 157, 177, 2]));
                }
            }
            let bytes: &[u8] = bytemuck::cast_slice(&staging);
            let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("explicit grid atoms"),
                size: bytes.len() as u64,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.queue.write_buffer(&buffer, 0, bytes);
            // Submit each upload immediately so one frame doesn't retain a
            // single monolithic set of unsubmitted staging writes.
            self.queue.submit([]);
            self.full_atom_chunks.push((buffer, len));
        }
        Ok(())
    }

    #[cfg(feature = "bench-full-draw")]
    pub(crate) fn upload_js_xyz(&mut self, source: &js_sys::Int16Array) -> Result<u32, String> {
        let words = source.length();
        let count = words / 3;
        let expect = self
            .js_xyz_expected
            .saturating_sub(self.atom_count)
            .min(crate::full_raster::GRID_CHUNK);
        if self.js_xyz_expected == 0 || words % 3 != 0 || count == 0 || count != expect {
            return Err("Unexpected size/order for JavaScript XYZ chunk".into());
        }
        // Only this bounded copy crosses into WASM; the source arrays remain
        // owned by JS. Optional final u16 pad makes the WebGPU write 4-aligned.
        self.js_xyz_staging.resize((words + words % 2) as usize, 0);
        source.copy_to(&mut self.js_xyz_staging[..words as usize]);
        let encoded;
        let bytes: &[u8] = if self.js_xyz_packed {
            encoded = crate::xyz_pack::pack(&self.js_xyz_staging[..words as usize]);
            bytemuck::cast_slice(&encoded)
        } else {
            bytemuck::cast_slice(&self.js_xyz_staging)
        };
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("JS-owned XYZ upload"),
            size: bytes.len() as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.queue.write_buffer(&buffer, 0, bytes);
        self.queue.submit([]);
        self.full_atom_chunks.push((buffer, count));
        self.atom_count += count;
        if self.atom_count == self.js_xyz_expected {
            self.js_xyz_staging = Vec::new();
        }
        Ok(self.atom_count)
    }

    pub fn set_model(&mut self, s: &Structure, display: &DisplayModel) {
        self.model_revision = self.model_revision.wrapping_add(1);
        // Snapshot-local bond slots must be revalidated before drawing a new model.
        self.bond_count = 0;
        if self.is_lost() {
            return;
        }
        let instance = |(point, element): (&glam::Vec3, &crate::structure::Element)| {
            let [r, g, b] = element.rgb();
            #[cfg(feature = "bench-full-draw")]
            let alpha = if matches!(
                self.atom_variant,
                AtomVariant::Raster | AtomVariant::RasterDirect | AtomVariant::RasterPoints
            ) {
                crate::full_raster::pigment([r, g, b])
            } else {
                255
            };
            #[cfg(not(feature = "bench-full-draw"))]
            let alpha = 255;
            Instance {
                point: point.to_array(),
                color: [r, g, b, alpha],
            }
        };
        #[cfg(feature = "bench-full-draw")]
        {
            self.full_atom_chunks.clear();
            let count = display.points.len().min(s.elements().len());
            if count as u64 * ATOM_STRIDE > self.device.limits().max_buffer_size {
                // Each chunk is both a bounded staging allocation and one full
                // compute binding. Never request a monolithic buffer > device max.
                self.atom_vertices = None;
                self.atom_capacity = 0;
                self.atom_storage = None;
                self.atom_storage_slots = 0;
                self.cell_vertices = None;
                self.cell_count = 0;
                let mut staging = Vec::with_capacity(crate::full_raster::CHUNK as usize);
                for (points, elements) in display.points[..count]
                    .chunks(crate::full_raster::CHUNK as usize)
                    .zip(s.elements()[..count].chunks(crate::full_raster::CHUNK as usize))
                {
                    staging.clear();
                    staging.extend(points.iter().zip(elements).map(instance));
                    let bytes: &[u8] = bytemuck::cast_slice(&staging);
                    let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("immutable full draw atom chunk"),
                        size: bytes.len() as u64,
                        usage: wgpu::BufferUsages::VERTEX
                            | wgpu::BufferUsages::STORAGE
                            | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    });
                    self.queue.write_buffer(&buffer, 0, bytes);
                    self.full_atom_chunks.push((buffer, points.len() as u32));
                }
                self.atom_count = count as u32;
                return;
            }
        }
        let instances: Vec<_> = display
            .points
            .iter()
            .zip(s.elements())
            .map(instance)
            .collect();
        let coords: Vec<_> = display.cell_lines.iter().map(|p| p.to_array()).collect();
        self.atom_count = instances.len() as u32;
        self.cell_count = coords.len() as u32;
        let upload = |label, data: &[u8]| {
            (!data.is_empty()).then(|| {
                let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(label),
                    size: data.len() as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                self.queue.write_buffer(&buffer, 0, data);
                buffer
            })
        };
        let atom_bytes: &[u8] = bytemuck::cast_slice(&instances);
        if !atom_bytes.is_empty() {
            let size = atom_bytes.len() as u64;
            if size > self.atom_capacity {
                self.atom_capacity = size
                    .next_power_of_two()
                    .min(self.device.limits().max_buffer_size);
                self.atom_vertices = Some(self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("shared atom vertex and bond position buffer"),
                    size: self.atom_capacity,
                    usage: wgpu::BufferUsages::VERTEX
                        | wgpu::BufferUsages::STORAGE
                        | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
                let vertices = self.atom_vertices.as_ref().unwrap();
                let storage_bytes = self.atom_capacity.min(u64::from(
                    self.device.limits().max_storage_buffer_binding_size,
                ));
                let storage_bytes = storage_bytes / ATOM_STRIDE * ATOM_STRIDE;
                self.atom_storage_slots = (storage_bytes / ATOM_STRIDE) as u32;
                self.atom_storage = std::num::NonZeroU64::new(storage_bytes).map(|size| {
                    self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("shared atom positions"),
                        layout: &self.atom_storage_layout,
                        entries: &[wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                buffer: vertices,
                                offset: 0,
                                size: Some(size),
                            }),
                        }],
                    })
                });
            }
            if let Some(vertices) = &self.atom_vertices {
                self.queue.write_buffer(vertices, 0, atom_bytes);
            }
        }
        self.cell_vertices = upload("cell lines", bytemuck::cast_slice(&coords));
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

    pub fn draw(
        &mut self,
        view: &View,
        selected: Option<usize>,
        radius: f32,
        show_cell: bool,
    ) -> Result<bool, String> {
        if self.is_lost() {
            return Err("WebGPU 设备已断开，请重新加载页面。".into());
        }
        let frame = match self.surface.get_current_texture() {
            Ok(frame) => frame,
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                self.surface.configure(&self.device, &self.config);
                self.surface
                    .get_current_texture()
                    .map_err(|e| format!("恢复画布失败：{e}"))?
            }
            Err(wgpu::SurfaceError::Timeout) => return Ok(false),
            Err(e) => return Err(format!("WebGPU 绘制失败：{e}")),
        };
        let (view, projection) =
            view.matrices(self.config.width as f32 / self.config.height as f32);
        let shell = self.shell.active();
        let opacity = shell.map_or(0., |mesh| mesh.opacity);
        #[cfg(feature = "bench-full-draw")]
        let grid_scale = self.grid_fixture.map_or(0.0, |(scale, _)| scale);
        #[cfg(not(feature = "bench-full-draw"))]
        let grid_scale = 0.0;
        #[cfg(feature = "bench-full-draw")]
        let indexed_atoms = if self.indexed_grid.is_some() {
            self.atom_count
        } else {
            0
        };
        #[cfg(not(feature = "bench-full-draw"))]
        let indexed_atoms = 0;
        self.queue.write_buffer(
            &self.camera,
            0,
            bytemuck::bytes_of(&Camera {
                view: view.to_cols_array_2d(),
                projection: projection.to_cols_array_2d(),
                view_projection: (projection * view).to_cols_array_2d(),
                params: [radius, opacity, grid_scale, 0.0],
                selection: [
                    selected.map(|i| i as u32).unwrap_or(u32::MAX),
                    indexed_atoms,
                    0,
                    0,
                ],
            }),
        );
        let color = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mesh_visible = shell.is_some_and(|mesh| mesh.opacity > 0.0 && mesh.count > 0);
        #[cfg(feature = "bench-full-draw")]
        if matches!(
            self.atom_variant,
            AtomVariant::Raster | AtomVariant::RasterDirect | AtomVariant::RasterPoints
        ) && !mesh_visible
            && self.cell_count == 0
            && self.bond_count == 0
            && self.atom_count > 0
        {
            if self.atom_vertices.is_some()
                || !self.full_atom_chunks.is_empty()
                || self.indexed_grid.is_some()
            {
                let raster = self.full_raster.get_or_insert_with(|| {
                    crate::full_raster::Raster::new(
                        &self.device,
                        self.config.format,
                        self.grid_fixture.is_some(),
                        self.indexed_grid.map_or(0, |(_, mode)| mode),
                        self.js_xyz_expected != 0,
                        self.js_xyz_packed,
                    )
                });
                let mut encoder = self.device.create_command_encoder(&Default::default());
                raster.encode(
                    &self.device,
                    &self.queue,
                    &mut encoder,
                    &color,
                    &self.camera,
                    self.atom_vertices.as_ref(),
                    &self.full_atom_chunks,
                    self.indexed_grid.map(|(dimensions, _)| dimensions),
                    self.atom_count,
                    [self.config.width, self.config.height],
                    self.model_revision,
                    matches!(self.atom_variant, AtomVariant::RasterPoints)
                        || self.grid_fixture.is_some_and(|(_, early)| early),
                    matches!(self.atom_variant, AtomVariant::Raster),
                );
                self.queue.submit([encoder.finish()]);
                frame.present();
                return Ok(true);
            }
        }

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
            self.atom_count > 0,
            cell_vertices.is_some(),
            self.bond_count > 0
                && self.indexed_bond_vertices.is_some()
                && self.atom_storage.is_some(),
            mesh_visible,
        );
        let (pass_color, pass_depth, resolve) = match &self.shell_msaa {
            Some((c, d)) => (c, d, Some(&color)),
            None => (&color, &self.depth, None),
        };
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("view commands"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("structure frame"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: pass_color,
                    resolve_target: resolve,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.035,
                            g: 0.055,
                            b: 0.08,
                            a: 1.0,
                        }),
                        store: if aa {
                            wgpu::StoreOp::Discard
                        } else {
                            wgpu::StoreOp::Store
                        },
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: pass_depth,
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
            if self.bond_count != 0 {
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
                pass.draw(0..self.atom_variant.vertices(), 0..self.atom_count);
            }
            #[cfg(feature = "bench-full-draw")]
            if !self.full_atom_chunks.is_empty() {
                pass.set_pipeline(
                    self.pipelines.atoms[mode]
                        .as_ref()
                        .expect("active pipeline"),
                );
                for (buffer, count) in &self.full_atom_chunks {
                    pass.set_vertex_buffer(0, buffer.slice(..));
                    pass.draw(0..self.atom_variant.vertices(), 0..*count);
                }
            }
            if let Some(mesh) = shell.filter(|_| mesh_visible) {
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
        self.queue.submit([encoder.finish()]);
        frame.present();
        Ok(true)
    }
}

struct PipelineSet {
    atom_variant: AtomVariant,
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
            let (vertex, fragment, topology) = self.atom_variant.pipeline();
            self.atoms[mode] = Some(create_pipeline(
                "atoms",
                vertex,
                fragment,
                &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Instance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &ATOM_LAYOUT,
                }],
                topology,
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
