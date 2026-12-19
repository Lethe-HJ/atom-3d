//! Standalone benchmark raster backend. No production rendering/selection change.
use std::num::NonZeroU64;
use wgpu as w;

pub(crate) const CHUNK: u32 = 2_097_152;
pub(crate) const GRID_CHUNK: u32 = 4_194_304;
pub(crate) const WG: u32 = 128;

pub(crate) fn pigment(rgb: [u8; 3]) -> u8 {
    match rgb {
        [220, 230, 240] => 1,
        [133, 157, 177] => 2,
        [89, 149, 254] => 3,
        [245, 91, 97] => 4,
        [245, 170, 72] => 5,
        [184, 133, 253] => 6,
        [232, 128, 74] => 7,
        [99, 217, 146] => 8,
        [234, 213, 95] => 9,
        _ => 0,
    }
}

pub(crate) struct Raster {
    compute: w::ComputePipeline,
    stride: u64,
    js_xyz_packed: bool,
    present: w::RenderPipeline,
    settings: w::Buffer,
    pixels: Option<w::Buffer>,
    color: Option<w::BindGroup>,
    atom_groups: Vec<(w::BindGroup, u32)>,
    index_group: Option<w::BindGroup>,
    key: ([u32; 2], u64),
}

impl Raster {
    pub fn new(
        device: &w::Device,
        format: w::TextureFormat,
        packed: bool,
        indexed: u8,
        js_xyz: bool,
        js_xyz_packed: bool,
    ) -> Self {
        let shader = |source: &'static str| {
            device.create_shader_module(w::ShaderModuleDescriptor {
                label: None,
                source: w::ShaderSource::Wgsl(source.into()),
            })
        };
        let cs = shader(if indexed != 0 {
            include_str!("full_index_raster.wgsl")
        } else if packed {
            include_str!("full_grid_raster.wgsl")
        } else {
            include_str!("full_raster.wgsl")
        });
        let color = shader(include_str!("full_raster_color.wgsl"));
        let compute = device.create_compute_pipeline(&w::ComputePipelineDescriptor {
            label: Some("full atoms raster"),
            layout: None,
            module: &cs,
            entry_point: Some(match indexed {
                1 => "index_direct",
                2 => "index_early",
                3 => "index_tiled",
                _ if js_xyz_packed => "grid_xyz_packed_splat",
                _ if js_xyz => "grid_xyz_splat",
                _ if packed => "grid_splat",
                _ => "splat",
            }),
            compilation_options: Default::default(),
            cache: None,
        });
        let present = device.create_render_pipeline(&w::RenderPipelineDescriptor {
            label: Some("resolve atom pixels"),
            layout: None,
            vertex: w::VertexState {
                module: &color,
                entry_point: Some("vertex"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(w::FragmentState {
                module: &color,
                entry_point: Some("fragment"),
                targets: &[Some(format.into())],
                compilation_options: Default::default(),
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });
        let settings = device.create_buffer(&w::BufferDescriptor {
            label: Some("full raster settings"),
            size: 16,
            usage: w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            compute,
            js_xyz_packed,
            stride: if js_xyz {
                6
            } else if packed {
                4
            } else {
                16
            },
            present,
            settings,
            pixels: None,
            color: None,
            atom_groups: Vec::new(),
            index_group: None,
            key: ([0; 2], 0),
        }
    }

    pub fn encode(
        &mut self,
        device: &w::Device,
        queue: &w::Queue,
        encoder: &mut w::CommandEncoder,
        target: &w::TextureView,
        camera: &w::Buffer,
        atoms: Option<&w::Buffer>,
        chunks: &[(w::Buffer, u32)],
        grid: Option<[u32; 2]>,
        n: u32,
        size: [u32; 2],
        revision: u64,
        dots: bool,
        tiled: bool,
    ) {
        let [width, height] = size;
        if size != self.key.0 {
            let pixels = device.create_buffer(&w::BufferDescriptor {
                label: Some("full raster pixels"),
                size: u64::from(width) * u64::from(height) * 4,
                usage: w::BufferUsages::STORAGE | w::BufferUsages::COPY_DST | w::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            });
            self.color = Some(device.create_bind_group(&w::BindGroupDescriptor {
                label: None,
                layout: &self.present.get_bind_group_layout(0),
                entries: &[
                    w::BindGroupEntry {
                        binding: 0,
                        resource: self.settings.as_entire_binding(),
                    },
                    w::BindGroupEntry {
                        binding: 1,
                        resource: pixels.as_entire_binding(),
                    },
                ],
            }));
            self.pixels = Some(pixels);
            let [third, fourth] = grid.unwrap_or([u32::from(dots), u32::from(tiled)]);
            queue.write_buffer(
                &self.settings,
                0,
                bytemuck::cast_slice(&[width, height, third, fourth]),
            );
        }
        let pixels = self.pixels.as_ref().expect("pixel storage");
        if (size, revision) != self.key {
            self.atom_groups.clear();
            let layout = self.compute.get_bind_group_layout(0);
            if grid.is_some() {
                self.index_group = Some(device.create_bind_group(&w::BindGroupDescriptor {
                    label: Some("complete indexed grid"),
                    layout: &layout,
                    entries: &[
                        w::BindGroupEntry {
                            binding: 0,
                            resource: camera.as_entire_binding(),
                        },
                        w::BindGroupEntry {
                            binding: 1,
                            resource: self.settings.as_entire_binding(),
                        },
                        w::BindGroupEntry {
                            binding: 3,
                            resource: pixels.as_entire_binding(),
                        },
                    ],
                }));
            } else {
                let mut bind_range = |buffer: &w::Buffer, count: u32, from: u32, separate: bool| {
                    let label = separate.then(|| format!("complete atom range@{from}@{count}"));
                    let bind = device.create_bind_group(&w::BindGroupDescriptor {
                        label: Some(label.as_deref().unwrap_or("complete atom range")),
                        layout: &layout,
                        entries: &[
                            w::BindGroupEntry {
                                binding: 0,
                                resource: camera.as_entire_binding(),
                            },
                            w::BindGroupEntry {
                                binding: 1,
                                resource: self.settings.as_entire_binding(),
                            },
                            w::BindGroupEntry {
                                binding: 2,
                                resource: w::BindingResource::Buffer(w::BufferBinding {
                                    buffer,
                                    offset: if separate {
                                        0
                                    } else {
                                        u64::from(from) * self.stride
                                    },
                                    size: NonZeroU64::new(
                                        if self.js_xyz_packed { buffer.size() } else { (u64::from(count) * self.stride).next_multiple_of(4) },
                                    ),
                                }),
                            },
                            w::BindGroupEntry {
                                binding: 3,
                                resource: pixels.as_entire_binding(),
                            },
                        ],
                    });
                    self.atom_groups.push((bind, count.div_ceil(WG)));
                };
                if let Some(buffer) = atoms {
                    for from in (0..n).step_by(CHUNK as usize) {
                        bind_range(buffer, (n - from).min(CHUNK), from, false);
                    }
                } else {
                    let mut from = 0;
                    for (buffer, count) in chunks {
                        bind_range(buffer, *count, from, true);
                        from += count;
                    }
                    assert_eq!(from, n);
                }
            }
            self.key = (size, revision);
        }
        encoder.clear_buffer(pixels, 0, None);
        {
            let mut pass = encoder.begin_compute_pass(&w::ComputePassDescriptor {
                label: Some("all atoms, no culling"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.compute);
            if let (Some([cols, rows]), Some(bind)) = (grid, &self.index_group) {
                pass.set_bind_group(0, bind, &[]);
                pass.dispatch_workgroups(cols.div_ceil(WG), rows, 1);
            }
            for (bind, groups) in &self.atom_groups {
                pass.set_bind_group(0, bind, &[]);
                pass.dispatch_workgroups(*groups, 1, 1);
            }
        }
        let mut pass = encoder.begin_render_pass(&w::RenderPassDescriptor {
            label: Some("resolve full atom colors"),
            color_attachments: &[Some(w::RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                ops: w::Operations {
                    load: w::LoadOp::Clear(w::Color::BLACK),
                    store: w::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.present);
        pass.set_bind_group(0, self.color.as_ref().expect("resolve binding"), &[]);
        pass.draw(0..3, 0..1);
    }
}
