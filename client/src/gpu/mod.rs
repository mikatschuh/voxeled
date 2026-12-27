use std::{collections::HashMap, path::Path, time::Instant};

use glam::Vec3;
use texture::Texture;
use winit::{dpi::PhysicalSize, event_loop::EventLoopWindowTarget};

use crate::{
    config::Config,
    gpu::{
        gpu_allocator::GPUSlotAllocator,
        profiling::PerformanceStats,
        projection::{Projection, View},
    },
};

// pub mod exotic_cameras;
#[allow(dead_code)]
mod gpu_allocator;
mod profiling;
pub mod projection;
mod shader;
mod sprite;
pub use sprite::PlayerSprite;
mod texture;
pub mod texture_set;

pub use shader::ShaderReloadError;
pub(crate) use shader::ShaderSettings;

pub enum Frame<'a> {
    Loading,
    World(voxine::frustum::Frustum, &'a [PlayerSprite]),
}

/// Provides access to the GPU for a specific window.
pub struct Gpu<'a> {
    // bind groups:
    sprite_bind_group: wgpu::BindGroup,
    sprite_instances: wgpu::Buffer,
    sprite_pipeline: wgpu::RenderPipeline,
    diffuse_bind_group: wgpu::BindGroup,
    camera_bind_group: wgpu::BindGroup,

    // rendering stuff:
    #[cfg(target_os = "macos")]
    next_output: Option<Result<wgpu::SurfaceTexture, wgpu::SurfaceError>>,
    surface: wgpu::Surface<'a>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    pub config: wgpu::SurfaceConfiguration,

    depth_texture: Texture,
    depth_texture_bind_group: wgpu::BindGroup,
    depth_texture_bind_group_layout: wgpu::BindGroupLayout,

    render_target_texture: Texture,
    render_target_bind_group: wgpu::BindGroup,
    render_target_bind_group_layout: wgpu::BindGroupLayout,

    render_pipeline_layout: wgpu::PipelineLayout,
    post_processing_pipeline_layout: wgpu::PipelineLayout,
    render_pipeline: wgpu::RenderPipeline,
    loading_pipeline: wgpu::RenderPipeline,
    post_processing_pipeline: wgpu::RenderPipeline,

    // camera
    proj: Projection,
    camera_buffer: wgpu::Buffer,

    // Asset things:
    vertices_per_face: u32,

    vram_cache: gpu_allocator::GPUSlotAllocator,
    mesh_map: HashMap<voxine::ChunkID, ([u64; 6], u64, gpu_allocator::SlotID)>,
    frustum_allocs: voxine::frustum::FrustumAllocations,
    perf_stats: Option<PerformanceStats>,
    trace: bool,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Zeroable, bytemuck::Pod)]
struct CameraUniform {
    view_proj: [[f32; 4]; 4],
    near_plane: f32,
    padding: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Zeroable, bytemuck::Pod)]
struct ChunkPushConstant {
    coord: [u32; 4],
    orientation: u32,
}

impl<'a> Gpu<'a> {
    /// Creates a drawer for the current window.
    pub async fn connect_to(window: &'a winit::window::Window, config: &Config) -> Gpu<'a> {
        let PhysicalSize { width, height } = window.inner_size();

        // The instance is a handle to our GPU
        // Backends::all => Vulkan + Metal + DX12 + Browser WebGPU
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            #[cfg(not(target_arch = "wasm32"))]
            backends: wgpu::Backends::PRIMARY,
            #[cfg(target_arch = "wasm32")]
            backends: wgpu::Backends::GL,
            ..Default::default()
        });

        let surface = instance.create_surface(window).unwrap();
        let required_features = wgpu::Features::PUSH_CONSTANTS;

        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
            })
            .await
            .unwrap();

        let device_descriptor = wgpu::DeviceDescriptor {
            required_features,
            required_limits: wgpu::Limits {
                max_push_constant_size: 20, // chunk metadata = 4 * u32
                ..Default::default()
            },
            ..Default::default()
        };

        let future = adapter.request_device(&device_descriptor);
        let surface_caps = surface.get_capabilities(&adapter);
        // Shader code in this tutorial assumes an sRGB surface texture. Using a different
        // one will result in all the colors coming out darker. If you want to support non
        // sRGB surfaces, you'll need to account for that when drawing to the frame.
        let size = window.inner_size();

        let surface_config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: surface_caps
                .formats
                .iter()
                .find(|f| f.is_srgb())
                .copied()
                .unwrap_or(surface_caps.formats[0]),
            width: size.width,
            height: size.height,
            present_mode: config.vsync.into(),
            // An opaque CAMetalLayer lets macOS use direct-to-display in fullscreen.
            alpha_mode: if surface_caps
                .alpha_modes
                .contains(&wgpu::CompositeAlphaMode::Opaque)
            {
                wgpu::CompositeAlphaMode::Opaque
            } else {
                surface_caps.alpha_modes[0]
            },
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        let (device, queue) = future.await.unwrap();
        if surface_config.width > 0 && surface_config.height > 0 {
            surface.configure(&device, &surface_config);
        }

        let texture_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            multisampled: false,
                            view_dimension: wgpu::TextureViewDimension::D2Array,
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        // This should match the filterable field of the
                        // corresponding Texture entry above.
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
                label: Some("texture_bind_group_layout"),
            });

        let camera_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Camera Buffer"),
            size: std::mem::size_of::<CameraUniform>() as u64,
            mapped_at_creation: false,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let camera_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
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
                label: Some("Camera Bind Group Layout"),
            });
        let render_target_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Texture Bind Group Layout"),
                entries: &[
                    // Binding 0: 2D texture
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT, // Available in the fragment shader
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2, // 2D texture
                            multisampled: false,
                        },
                        count: None,
                    },
                    // Binding 1: Sampler
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), // Standard sampler
                        count: None,
                    },
                ],
            });
        let depth_texture_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Depth Bind Group Layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Depth,
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });
        let depth_texture = Texture::create_depth_texture(&device, &surface_config);
        let depth_texture_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Depth Bind Group"),
            layout: &depth_texture_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&depth_texture.view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&depth_texture.sampler),
                },
            ],
        });
        let render_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Render Pipeline Layout"),
                bind_group_layouts: &[&texture_bind_group_layout, &camera_bind_group_layout],
                push_constant_ranges: &[wgpu::PushConstantRange {
                    stages: wgpu::ShaderStages::VERTEX,
                    range: 0..20,
                }],
            });
        let post_processing_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Pipeline Layout"),
                bind_group_layouts: &[
                    &render_target_bind_group_layout,
                    &depth_texture_bind_group_layout,
                    &camera_bind_group_layout,
                ],
                push_constant_ranges: &[],
            });
        let (render_pipeline, sprite_pipeline, loading_pipeline, post_processing_pipeline) =
            Self::load_pipelines(
                &device,
                &render_pipeline_layout,
                &post_processing_pipeline_layout,
                surface_config.format,
                ShaderSettings::from(config),
            )
            .await
            .expect("load startup shaders");

        let render_target = Texture::create_rendering_target(&device, &surface_config);

        let texture_group = |texture: Texture| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                layout: &texture_bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&texture.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&texture.sampler),
                    },
                ],
                label: Some("scene texture"),
            })
        };

        Self {
            proj: Projection::new(width, height, config.fov, config.near_plane),

            mesh_map: HashMap::with_capacity(10_000),
            vram_cache: GPUSlotAllocator::new(32 * 32 * 4, 100_000),
            frustum_allocs: voxine::frustum::FrustumAllocations::default(10_000),

            sprite_pipeline,
            sprite_instances: sprite::Instance::buffer(&device, 1),
            sprite_bind_group: texture_group(Texture::from_images(
                &device,
                &queue,
                &[image::load_from_memory(include_bytes!("player-sprite.png"))
                    .expect("decode player sprite")],
                Some("Player sprite"),
            )),
            diffuse_bind_group: texture_group(Texture::from_images(
                &device,
                &queue,
                &[
                    image::load_from_memory(texture_set::Texture::CrackedStone.bytes()).unwrap(),
                    image::load_from_memory(texture_set::Texture::Stone.bytes()).unwrap(),
                    image::load_from_memory(texture_set::Texture::Dirt0.bytes()).unwrap(),
                    image::load_from_memory(texture_set::Texture::Dirt1.bytes()).unwrap(),
                    image::load_from_memory(texture_set::Texture::Debug.bytes()).unwrap(),
                ],
                Some("Stone Texture"),
            )),
            camera_bind_group: device.create_bind_group(&wgpu::BindGroupDescriptor {
                layout: &camera_bind_group_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: camera_buffer.as_entire_binding(),
                }],
                label: Some("camera_bind_group"),
            }),
            render_target_bind_group: device.create_bind_group(&wgpu::BindGroupDescriptor {
                layout: &render_target_bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&render_target.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&render_target.sampler),
                    },
                ],
                label: Some("render target bind group"),
            }),
            render_target_texture: render_target,
            #[cfg(target_os = "macos")]
            next_output: None,
            surface,
            queue,
            depth_texture,
            depth_texture_bind_group,
            render_pipeline_layout,
            post_processing_pipeline_layout,
            render_pipeline,
            loading_pipeline,
            post_processing_pipeline,
            depth_texture_bind_group_layout,
            render_target_bind_group_layout,
            device,
            config: surface_config,
            camera_buffer,
            vertices_per_face: 4,
            perf_stats: None,
            trace: std::env::var_os("VOX_TIMING").is_some(),
        }
    }
    /// Reloads the WGSL files and replaces all pipelines on success.
    pub(crate) async fn reload_shader(
        &mut self,
        settings: ShaderSettings,
    ) -> Result<(), ShaderReloadError> {
        (
            self.render_pipeline,
            self.sprite_pipeline,
            self.loading_pipeline,
            self.post_processing_pipeline,
        ) = Self::load_pipelines(
            &self.device,
            &self.render_pipeline_layout,
            &self.post_processing_pipeline_layout,
            self.config.format,
            settings,
        )
        .await?;
        Ok(())
    }

    async fn load_pipelines(
        device: &wgpu::Device,
        render_pipeline_layout: &wgpu::PipelineLayout,
        post_processing_pipeline_layout: &wgpu::PipelineLayout,
        format: wgpu::TextureFormat,
        settings: ShaderSettings,
    ) -> Result<
        (
            wgpu::RenderPipeline,
            wgpu::RenderPipeline,
            wgpu::RenderPipeline,
            wgpu::RenderPipeline,
        ),
        ShaderReloadError,
    > {
        let source = shader::make_shader(Path::new("./shader"), settings)?;

        device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        device.push_error_scope(wgpu::ErrorFilter::Internal);
        device.push_error_scope(wgpu::ErrorFilter::Validation);

        let module = device.create_shader_module(source);
        let pipelines = Self::create_pipelines(
            device,
            &module,
            render_pipeline_layout,
            post_processing_pipeline_layout,
            format,
        );

        let validation = device.pop_error_scope();
        let internal = device.pop_error_scope();
        let out_of_memory = device.pop_error_scope();
        let (validation, internal, out_of_memory) =
            (validation.await, internal.await, out_of_memory.await);
        match validation.or(internal).or(out_of_memory) {
            Some(error) => Err(ShaderReloadError::Gpu(error)),
            None => Ok(pipelines),
        }
    }

    fn create_pipelines(
        device: &wgpu::Device,
        shader: &wgpu::ShaderModule,
        render_pipeline_layout: &wgpu::PipelineLayout,
        post_processing_pipeline_layout: &wgpu::PipelineLayout,
        format: wgpu::TextureFormat,
    ) -> (
        wgpu::RenderPipeline,
        wgpu::RenderPipeline,
        wgpu::RenderPipeline,
        wgpu::RenderPipeline,
    ) {
        let scene_pipeline = |label, vs, fs, buffer| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(render_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: shader,
                    entry_point: Some(vs),
                    buffers: &[buffer],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: shader,
                    entry_point: Some(fs),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState {
                            color: wgpu::BlendComponent {
                                src_factor: wgpu::BlendFactor::SrcAlpha,
                                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                                operation: wgpu::BlendOperation::Add,
                            },
                            alpha: wgpu::BlendComponent {
                                src_factor: wgpu::BlendFactor::One,
                                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                                operation: wgpu::BlendOperation::Add,
                            },
                        }),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleStrip,
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Cw,
                    cull_mode: None, // Some(wgpu::Face::Back), // DEBUG: Culling disabled entirely
                    // Setting this to anything other than Fill requires Features::NON_FILL_POLYGON_MODE
                    polygon_mode: wgpu::PolygonMode::Fill,
                    // Requires Features::DEPTH_CLIP_CONTROL
                    unclipped_depth: false,
                    // Requires Features::CONSERVATIVE_RASTERIZATION
                    conservative: false,
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: texture::Texture::DEPTH_FORMAT,
                    depth_write_enabled: true, // Important for transparency
                    depth_compare: wgpu::CompareFunction::Greater,
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: 1,
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                multiview: None,
                cache: None,
            })
        };
        let fullscreen_pipeline = |label, layout, fragment| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: shader,
                    entry_point: Some("full_screen_quat"),
                    buffers: &[], // The generated full-screen quad needs no vertex data
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: shader,
                    entry_point: Some(fragment),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::REPLACE), // Overwrite existing values
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList, // Draw the quad as two triangles
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: Some(wgpu::Face::Back),
                    polygon_mode: wgpu::PolygonMode::Fill,
                    unclipped_depth: false,
                    conservative: false,
                },
                depth_stencil: None, // Image processing requires no depth testing
                multisample: wgpu::MultisampleState {
                    count: 1,
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                multiview: None,
                cache: None,
            })
        };
        (
            scene_pipeline(
                "Render Pipeline",
                "vs_main",
                "fs_main",
                voxine::Instance::desc(),
            ),
            scene_pipeline(
                "Player sprite",
                "sprite_vs",
                "sprite_fs",
                sprite::Instance::layout(),
            ),
            fullscreen_pipeline("Loading screen", render_pipeline_layout, "loading_screen"),
            fullscreen_pipeline(
                "Post Processing Pipeline",
                post_processing_pipeline_layout,
                "post_processing",
            ),
        )
    }

    pub fn focal_pixels(&self) -> f32 {
        self.config.height as f32 * 0.5 / (self.proj.fov * 0.5).tan()
    }

    pub fn aspect_ratio(&self) -> f32 {
        self.proj.aspect
    }

    /// Resizes the window.
    pub fn resize(&mut self, new_size: winit::dpi::PhysicalSize<u32>) {
        if new_size.width > 0 && new_size.height > 0 {
            let PhysicalSize { width, height } = new_size;

            self.config.width = width;
            self.config.height = height;

            self.proj.resize(width, height);

            self.depth_texture = texture::Texture::create_depth_texture(&self.device, &self.config);
            self.depth_texture_bind_group =
                self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Depth Bind Group"),
                    layout: &self.depth_texture_bind_group_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(&self.depth_texture.view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&self.depth_texture.sampler),
                        },
                    ],
                });
            self.render_target_texture =
                texture::Texture::create_rendering_target(&self.device, &self.config);
            self.render_target_bind_group =
                self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    layout: &self.render_target_bind_group_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(
                                &self.render_target_texture.view,
                            ),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(
                                &self.render_target_texture.sampler,
                            ),
                        },
                    ],
                    label: Some("render target bind group"),
                });
            self.reconfigure();
        }
    }

    pub fn set_present_mode(&mut self, mode: wgpu::PresentMode) {
        if self.config.present_mode != mode {
            self.config.present_mode = mode;
            if self.config.width > 0 && self.config.height > 0 {
                self.reconfigure();
            }
        }
    }

    pub fn reconfigure(&mut self) {
        // wgpu requires all textures from the previous configuration to be released.
        #[cfg(target_os = "macos")]
        drop(self.next_output.take());
        self.surface.configure(&self.device, &self.config);
    }

    pub fn update_view(&mut self, view: View) {
        let camera = CameraUniform {
            view_proj: self.proj.calc_matrix(view),
            near_plane: self.proj.znear,
            padding: [0.0; 3],
        };
        self.queue
            .write_buffer(&self.camera_buffer, 0, bytemuck::bytes_of(&camera));
    }

    pub fn set_print_perf(&mut self, enabled: bool) {
        if enabled != self.perf_stats.is_some() {
            self.perf_stats = enabled.then(PerformanceStats::new);
        }
    }

    pub fn update_mesh(
        &mut self,
        mesh_recv: &mut voxine::MpscReceiver<(voxine::ChunkID, voxine::MeshUpload)>,
        allowed_time: f64,
    ) {
        let now = Instant::now();
        while let Ok((chunk_id, mesh)) = mesh_recv.pop() {
            let mesh_len = mesh.len();
            if let Some((offsets, slot_size, slot_id)) = self.mesh_map.get_mut(&chunk_id) {
                let updated_slot =
                    self.vram_cache
                        .write_slot(&self.device, &self.queue, *slot_id, mesh.view());
                *slot_id = updated_slot;
                *slot_size = mesh_len;
                *offsets = mesh.offsets
            } else {
                let allocated_slot = self
                    .vram_cache
                    .allocate_slot(&self.device, (mesh_len as usize) << 2);
                let updated_slot = self.vram_cache.write_slot(
                    &self.device,
                    &self.queue,
                    allocated_slot,
                    mesh.view(),
                );

                self.mesh_map
                    .insert(chunk_id, (mesh.offsets, mesh_len, updated_slot));
            }
            if let Some(stats) = &mut self.perf_stats {
                stats.mesh_updates += 1;
            }
            if now.elapsed().as_secs_f64() >= allowed_time {
                return;
            }
        }
    }

    /// Draws a new frame.
    /// # Errors
    ///
    pub fn draw(&mut self, frame: Frame<'_>, control_flow: &EventLoopWindowTarget<()>) {
        match self.try_draw(frame) {
            Ok(()) => {
                // Metal can block on the next drawable. Wait before returning to
                // winit so it can dispatch pending input before the next redraw.
                #[cfg(target_os = "macos")]
                if self.config.present_mode == wgpu::PresentMode::AutoVsync {
                    let start = self.trace.then(Instant::now);
                    self.next_output = Some(self.surface.get_current_texture());
                    if let Some(start) = start {
                        println!("prefetch {}", start.elapsed().as_secs_f64() * 1000.);
                    }
                }
            }
            // Reconfigure the surface if it's lost or outdated
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => self.reconfigure(),
            // The system is out of memory, we should probably quit
            Err(wgpu::SurfaceError::OutOfMemory) => {
                log::error!("OutOfMemory");
                control_flow.exit();
            }

            // This happens when the a frame takes too long to present
            Err(wgpu::SurfaceError::Timeout) => {
                log::warn!("Surface timeout")
            }
            Err(wgpu::SurfaceError::Other) => log::warn!("generic error while drawing"),
        }
    }

    fn try_draw(&mut self, frame: Frame<'_>) -> Result<(), wgpu::SurfaceError> {
        let draw_start = self.perf_stats.as_ref().map(|_| Instant::now());
        let trace = self.trace;
        let stamp = || trace.then(Instant::now);
        let start = stamp();
        #[cfg(target_os = "macos")]
        let output = self
            .next_output
            .take()
            .unwrap_or_else(|| self.surface.get_current_texture())?;
        #[cfg(not(target_os = "macos"))]
        let output = self.surface.get_current_texture()?;
        let acquired = stamp();
        let output_view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Render Encoder"),
            });

        let loading = matches!(frame, Frame::Loading);
        if let Frame::World(frustum, sprites) = frame {
            self.draw_world(&mut encoder, frustum, sprites, draw_start);
        }

        // Draw the loading tiles or post-process the world directly onto the surface.
        {
            let mut screen_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Render Pass - Screen"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &output_view, // Render to the screen
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.0,
                            g: 0.0,
                            b: 0.0,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None, // No depth buffer needed
                occlusion_query_set: None,
                timestamp_writes: None,
            });

            if loading {
                screen_pass.set_pipeline(&self.loading_pipeline);
                screen_pass.set_bind_group(0, &self.diffuse_bind_group, &[]);
                screen_pass.set_bind_group(1, &self.camera_bind_group, &[]);
            } else {
                screen_pass.set_pipeline(&self.post_processing_pipeline);
                screen_pass.set_bind_group(0, &self.render_target_bind_group, &[]); // Use the scene as the input texture
                screen_pass.set_bind_group(1, &self.depth_texture_bind_group, &[]);
                screen_pass.set_bind_group(2, &self.camera_bind_group, &[]);
            }
            screen_pass.draw(0..6, 0..1); // Full-screen quad with six vertices
        }

        // Submit commands to the GPU
        let buffer = encoder.finish();
        let ready = stamp();
        self.queue.submit(std::iter::once(buffer));
        let submitted = stamp();
        output.present(); // Present the frame on screen
        if let (Some(a), Some(b), Some(c), Some(d)) = (start, acquired, ready, submitted) {
            let ms = |t: std::time::Duration| t.as_secs_f64() * 1000.;
            println!(
                "gpu {:?} {} {} {} {}",
                self.config.present_mode,
                ms(b - a),
                ms(c - b),
                ms(d - c),
                ms(d.elapsed())
            );
        }
        if let (Some(stats), Some(start)) = (&mut self.perf_stats, draw_start) {
            stats.frames += 1;
            stats.total_draw_time.add(start.elapsed());
            stats.maybe_report();
        }

        Ok(())
    }

    fn draw_world(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        frustum: voxine::frustum::Frustum,
        sprites: &[PlayerSprite],
        draw_start: Option<Instant>,
    ) {
        // First render pass: Draw the scene to the render target
        let main_pass_start = draw_start.map(|_| Instant::now());
        let mut visible_chunks = 0_u64;
        let mut visible_faces = 0_u64;
        {
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Render Pass - Main Scene"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.render_target_texture.view, // Render to a texture
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.0,
                            g: 0.0,
                            b: 0.0,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_texture.view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                occlusion_query_set: None,
                timestamp_writes: None,
            });
            render_pass.set_pipeline(&self.render_pipeline);

            render_pass.set_bind_group(0, &self.diffuse_bind_group, &[]);
            render_pass.set_bind_group(1, &self.camera_bind_group, &[]);

            let cam_pos = frustum.cam_pos;
            let chunks = frustum.flood_fill(&mut self.frustum_allocs, &self.mesh_map);

            for chunk in chunks {
                let Some((offsets, size, slot_id)) = self.mesh_map.get(chunk).cloned() else {
                    continue;
                };
                if size == 0 {
                    continue;
                }
                for_every_axis(
                    cam_pos,
                    chunk.total_pos().as_vec3(),
                    (1 << chunk.lod) as f32,
                    |axis| {
                        let current_offset = offsets[axis];
                        let next_offset = offsets.get(axis + 1).cloned().unwrap_or(size);
                        if current_offset == next_offset {
                            return; // size is zero
                        }

                        let chunk_bytes = ChunkPushConstant {
                            coord: chunk.bytes(),
                            orientation: axis as u32,
                        }; // push constant
                        render_pass.set_push_constants(
                            wgpu::ShaderStages::VERTEX,
                            0,
                            bytemuck::cast_slice(&[chunk_bytes]),
                        );

                        let (buffer, offset) = self.vram_cache.buffer_and_offset(slot_id);
                        render_pass.set_vertex_buffer(
                            0,
                            buffer.slice(offset + current_offset..offset + next_offset),
                        );

                        let face_count = (next_offset - current_offset) >> 2;
                        render_pass.draw(0..self.vertices_per_face, 0..face_count as u32);
                        if main_pass_start.is_some() {
                            visible_chunks += 1;
                            visible_faces += face_count;
                        }
                    },
                );
            }
            if !sprites.is_empty() {
                let count = u32::try_from(sprites.len()).expect("too many sprites");
                sprite::Instance::upload(
                    &self.device,
                    &self.queue,
                    &mut self.sprite_instances,
                    sprites,
                );
                render_pass.set_pipeline(&self.sprite_pipeline);
                render_pass.set_bind_group(0, &self.sprite_bind_group, &[]);
                render_pass.set_vertex_buffer(0, self.sprite_instances.slice(..));
                render_pass.draw(0..4, 0..count); // Body
                render_pass.draw(4..8, 0..count); // Head
            }
        }
        if let (Some(stats), Some(start)) = (&mut self.perf_stats, main_pass_start) {
            stats.main_pass_time.add(start.elapsed());
            stats.visible_chunks += visible_chunks;
            stats.visible_faces += visible_faces;
        }
    }
}

fn for_every_axis(cam_pos: Vec3, chunk_pos: Vec3, chunk_size: f32, mut closure: impl FnMut(usize)) {
    if cam_pos.x <= chunk_pos.x + chunk_size {
        closure(0);
    }
    if chunk_pos.x <= cam_pos.x {
        closure(1);
    }
    if cam_pos.y <= chunk_pos.y + chunk_size {
        closure(2);
    }
    if chunk_pos.y <= cam_pos.y {
        closure(3);
    }
    if cam_pos.z <= chunk_pos.z + chunk_size {
        closure(4);
    }
    if chunk_pos.z <= cam_pos.z {
        closure(5);
    }
}
