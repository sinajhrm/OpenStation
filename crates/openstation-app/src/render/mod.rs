//! The wgpu scene renderer: draws a [`station_model::scene::Station`] inside
//! egui's render pass through an `egui_wgpu` paint callback.
//!
//! Split of responsibilities:
//! - [`geometry`] (CPU, unit-tested): vertex layouts and generated lines.
//! - [`plan`] (CPU, unit-tested): what is drawn for an object of each
//!   display mode; the draw list and the passes below both follow it.
//! - [`SceneRenderer`] (GPU): pipelines and buffers; lives in egui's
//!   `CallbackResources` and is reached from the UI thread via the frame's
//!   `RenderState` (mesh uploads) and from the paint callback (drawing).
//! - [`SceneFrame`] (per frame, CPU): everything one frame draws — camera
//!   globals, per-object draw items, world-space lines — assembled from the
//!   station by [`frame::station_frame`] (the window adds its own extras),
//!   with no GPU types involved.
//! - [`offscreen`] (GPU, no window): the same renderer drawing into a
//!   texture, for a picture of the 3D view where there is no window.
//!
//! Display modes map to draws as follows: `Shaded` draws triangles;
//! `ShadedEdges` adds unique-edge lines; `Wireframe` draws only those lines;
//! `Points` draws vertices as screen-space quads; `BoundingBox` contributes
//! world-space lines to the frame's line set instead of mesh draws.
//!
//! Every line — a part's edges and the frame's colored lines — is drawn as
//! a screen-space band (two triangles per segment, instanced), as wide as
//! its pen says ([`crate::look`]), with smooth edges and an outline. The
//! colored lines are drawn twice: where nothing hides them, and with the
//! depth test reversed where a solid does, as faint as the pen says.
//! Order: opaque fills, edges, points, transparent fills, lines, hidden
//! lines — lines are not hidden by see-through parts.

pub mod frame;
pub mod geometry;
pub mod offscreen;
pub mod plan;

use eframe::egui_wgpu::{self, wgpu};
use eframe::wgpu::util::DeviceExt as _;
use geometry::LineVertex;
use station_model::mesh::Mesh;
use station_model::scene::DisplayMode;
use std::sync::Arc;

/// The depth format the application configures eframe with
/// (`NativeOptions::depth_buffer = 32`).
pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// Camera and lighting constants for one frame; must match `Globals` in
/// `scene.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Globals {
    /// World → clip, column major.
    pub view_proj: [[f32; 4]; 4],
    /// Eye position (xyz) in millimetres.
    pub eye: [f32; 4],
    /// Unit direction toward the key light (xyz).
    pub light: [f32; 4],
    /// x = point radius in pixels, y/z = viewport size in pixels,
    /// w = 1.0 when the shader must gamma-encode its output.
    pub misc: [f32; 4],
    /// The outline around lines: linear rgb, a = its strength.
    pub halo: [f32; 4],
    /// Per pen ([`crate::look::Pen`]): half width and outline width
    /// (pixels), how strong its hidden part is drawn (0–1).
    pub pens: [[f32; 4]; 16],
}

/// Per-object constants; must match `Object` in `scene.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
struct ObjectUniform {
    model: [[f32; 4]; 4],
    color: [f32; 4],
    params: [f32; 4],
    edge: [f32; 4],
}

/// How an object's edges are drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EdgeStyle {
    /// Linear color, a = strength.
    pub color: [f32; 4],
    /// Width, pixels.
    pub width: f32,
    /// An outline around them (the selection's).
    pub halo: bool,
}

/// Uniform-buffer stride per object (256 covers every adapter's
/// `min_uniform_buffer_offset_alignment`).
const OBJECT_STRIDE: u64 = 256;

/// One object to draw this frame.
#[derive(Debug, Clone, PartialEq)]
pub struct DrawItem {
    /// Index of the mesh in the station's mesh list.
    pub mesh: usize,
    /// Local → world, column major.
    pub model: [[f32; 4]; 4],
    /// Straight-alpha linear base color; `a` is the effective opacity.
    pub color: [f32; 4],
    /// The effective display mode (global override already applied).
    pub mode: DisplayMode,
    /// Distance from the eye, for back-to-front transparency sorting.
    pub depth: f64,
    /// Its edges, when they are drawn (with edges, wireframe, selected).
    pub edges: Option<EdgeStyle>,
}

impl DrawItem {
    fn is_transparent(&self) -> bool {
        plan::is_transparent(self.color[3])
    }
}

/// The meshes whose edges must be built before a frame draws: each mesh
/// an item draws with edges that the renderer holds without them, once.
/// `edges_built` answers for a mesh index: `None` when the renderer does
/// not hold the mesh, `Some(built)` when it does. The renderer asks this
/// in every frame it uploads ([`SceneRenderer`]), so a mesh's edges are
/// built the first time they are drawn and a mesh only ever shaded never
/// builds them.
#[must_use]
pub fn edges_to_build(
    items: &[DrawItem],
    edges_built: impl Fn(usize) -> Option<bool>,
) -> Vec<usize> {
    let mut build: Vec<usize> = items
        .iter()
        .filter(|item| item.edges.is_some() && edges_built(item.mesh) == Some(false))
        .map(|item| item.mesh)
        .collect();
    build.sort_unstable();
    build.dedup();
    build
}

/// Everything one frame draws. Assembled on the UI thread without touching
/// the GPU; consumed by the paint callback.
#[derive(Debug, Clone, PartialEq)]
pub struct SceneFrame {
    /// Camera and lighting constants.
    pub globals: Globals,
    /// Mesh-backed draws (already sorted: opaque first, then transparent
    /// back to front — [`SceneFrame::sort`] does this).
    pub items: Vec<DrawItem>,
    /// World-space colored lines (grid, axes, triads, bounding boxes).
    pub lines: Vec<LineVertex>,
    /// Meshes the renderer may not have yet, keyed by mesh index: shared
    /// handles to the station's own meshes, so building the frame copies
    /// no vertices.
    pub new_meshes: Vec<(usize, Arc<Mesh>)>,
    /// Drop every resident mesh first (set when a new station replaced
    /// the old one, so stale indices cannot show old geometry).
    pub reset_meshes: bool,
    /// The window's frame number this frame was built in: the renderer
    /// stamps it when it uploads a mesh ([`SceneRenderer::resident_frame`]).
    pub frame_no: u64,
}

/// What the renderer stores in [`SceneRenderer::resident_frame`] after it
/// uploaded a mesh of the frame built in window frame `frame_no`: one more,
/// so 0 stays "nothing uploaded yet".
#[must_use]
pub fn resident_stamp(frame_no: u64) -> u64 {
    frame_no.saturating_add(1)
}

impl SceneFrame {
    /// Order items for correct blending: opaque first (any order), then
    /// transparent ones far-to-near.
    pub fn sort(&mut self) {
        self.items.sort_by(|a, b| {
            a.is_transparent()
                .cmp(&b.is_transparent())
                .then(b.depth.total_cmp(&a.depth))
        });
    }
}

/// One mesh resident on the GPU.
struct MeshGpu {
    /// The station's mesh, kept to build its edges when they are first
    /// drawn.
    mesh: Arc<Mesh>,
    vertices: wgpu::Buffer,
    tri_indices: wgpu::Buffer,
    tri_count: u32,
    /// Each edge's two ends (24 bytes per edge), one instance each, and
    /// how many edges there are: built the first time a frame draws this
    /// mesh's edges (a mesh only ever shaded never holds them).
    edges: Option<(wgpu::Buffer, u32)>,
    vertex_count: u32,
}

impl MeshGpu {
    /// Its edge segments on the GPU, built now if no frame drew them yet.
    fn ensure_edges(&mut self, device: &wgpu::Device) {
        if self.edges.is_some() {
            return;
        }
        let mut segments = geometry::edge_segments(&self.mesh);
        let count = u32::try_from(segments.len()).unwrap_or(u32::MAX);
        if segments.is_empty() {
            // A buffer is never empty; none of it is drawn.
            segments.push([0.0; 6]);
        }
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("scene_mesh_edges"),
            contents: bytemuck::cast_slice(&segments),
            usage: wgpu::BufferUsages::VERTEX,
        });
        self.edges = Some((buffer, count));
    }
}

/// The renderer: pipelines plus resident resources. Stored in egui's
/// `CallbackResources` type map.
pub struct SceneRenderer {
    mesh_opaque: wgpu::RenderPipeline,
    mesh_blend: wgpu::RenderPipeline,
    edges: wgpu::RenderPipeline,
    points: wgpu::RenderPipeline,
    lines: wgpu::RenderPipeline,
    lines_hidden: wgpu::RenderPipeline,
    globals_buf: wgpu::Buffer,
    globals_bg: wgpu::BindGroup,
    object_layout: wgpu::BindGroupLayout,
    object_buf: wgpu::Buffer,
    object_bg: wgpu::BindGroup,
    object_capacity: u64,
    line_buf: wgpu::Buffer,
    line_capacity: u64,
    line_count: u32,
    meshes: Vec<Option<MeshGpu>>,
    /// `frame_no + 1` of the last frame that uploaded a mesh (0: none yet).
    resident: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

fn object_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    buffer: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("scene_object_bg"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer,
                offset: 0,
                size: wgpu::BufferSize::new(std::mem::size_of::<ObjectUniform>() as u64),
            }),
        }],
    })
}

impl SceneRenderer {
    /// Build pipelines for the given color target. The depth format is
    /// [`DEPTH_FORMAT`] (the application requests it from eframe) and the
    /// sample count must match egui's render pass.
    #[must_use]
    pub fn new(
        device: &wgpu::Device,
        target_format: wgpu::TextureFormat,
        sample_count: u32,
    ) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("scene_shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("scene.wgsl").into()),
        });

        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("scene_globals_layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(std::mem::size_of::<Globals>() as u64),
                },
                count: None,
            }],
        });
        let object_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("scene_object_layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: wgpu::BufferSize::new(
                        std::mem::size_of::<ObjectUniform>() as u64
                    ),
                },
                count: None,
            }],
        });

        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("scene_pipeline_layout"),
            bind_group_layouts: &[Some(&globals_layout), Some(&object_layout)],
            immediate_size: 0,
        });

        let globals_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("scene_globals"),
            contents: bytemuck::bytes_of(&Globals {
                view_proj: glam::Mat4::IDENTITY.to_cols_array_2d(),
                eye: [0.0; 4],
                light: [0.0, 0.0, 1.0, 0.0],
                misc: [4.0, 1.0, 1.0, 0.0],
                halo: [0.0; 4],
                pens: [[1.0, 0.0, 0.0, 0.0]; 16],
            }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let globals_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("scene_globals_bg"),
            layout: &globals_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals_buf.as_entire_binding(),
            }],
        });

        let object_capacity = 64 * OBJECT_STRIDE;
        let object_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("scene_objects"),
            size: object_capacity,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let object_bg = object_bind_group(device, &object_layout, &object_buf);

        let line_capacity = 4096 * std::mem::size_of::<LineVertex>() as u64;
        let line_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("scene_lines"),
            size: line_capacity,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let position_layout = wgpu::VertexBufferLayout {
            array_stride: 12,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x3],
        };
        let instance_layout = wgpu::VertexBufferLayout {
            array_stride: 12,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &wgpu::vertex_attr_array![0 => Float32x3],
        };
        // A line is a pair of `LineVertex`es read as one instance: a's
        // position, color and pen, then b's position (its color and pen
        // are the same).
        let line_layout = wgpu::VertexBufferLayout {
            array_stride: 2 * std::mem::size_of::<LineVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &wgpu::vertex_attr_array![
                0 => Float32x3,
                1 => Unorm8x4,
                2 => Uint32,
                3 => Float32x3,
            ],
        };
        let edge_layout = wgpu::VertexBufferLayout {
            array_stride: 24,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3],
        };

        let depth_cmp = |write: bool, bias: i32, compare: wgpu::CompareFunction| {
            Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(write),
                depth_compare: Some(compare),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState {
                    constant: bias,
                    slope_scale: 0.0,
                    clamp: 0.0,
                },
            })
        };
        let depth = |write: bool, bias: i32| {
            Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(write),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState {
                    constant: bias,
                    slope_scale: 0.0,
                    clamp: 0.0,
                },
            })
        };
        let target = |blend: Option<wgpu::BlendState>| {
            [Some(wgpu::ColorTargetState {
                format: target_format,
                blend,
                write_mask: wgpu::ColorWrites::ALL,
            })]
        };
        let multisample = wgpu::MultisampleState {
            count: sample_count.max(1),
            mask: !0,
            alpha_to_coverage_enabled: false,
        };
        let primitive = |topology| wgpu::PrimitiveState {
            topology,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            // CAD exports frequently mix windings; with derivative normals,
            // culling buys little and loses whole faces.
            cull_mode: None,
            unclipped_depth: false,
            polygon_mode: wgpu::PolygonMode::Fill,
            conservative: false,
        };
        let make = |label: &str,
                    vs: &str,
                    fs: &str,
                    buffers: &[Option<wgpu::VertexBufferLayout>],
                    topology: wgpu::PrimitiveTopology,
                    depth_stencil: Option<wgpu::DepthStencilState>,
                    targets: &[Option<wgpu::ColorTargetState>]| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(vs),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers,
                },
                primitive: primitive(topology),
                depth_stencil,
                multisample,
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fs),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets,
                }),
                multiview_mask: None,
                cache: None,
            })
        };

        let mesh_opaque = make(
            "scene_mesh_opaque",
            "vs_mesh",
            "fs_mesh",
            &[Some(position_layout.clone())],
            wgpu::PrimitiveTopology::TriangleList,
            depth(true, 0),
            &target(None),
        );
        let mesh_blend = make(
            "scene_mesh_blend",
            "vs_mesh",
            "fs_mesh",
            &[Some(position_layout)],
            wgpu::PrimitiveTopology::TriangleList,
            depth(false, 0),
            &target(Some(wgpu::BlendState::ALPHA_BLENDING)),
        );
        // Bands bias their depth in the shader (`band`), toward the viewer,
        // so edges and lines win against the faces they lie on. They blend
        // (smooth edges, outlines) and write no depth.
        let blend = Some(wgpu::BlendState::ALPHA_BLENDING);
        let edges = make(
            "scene_edges",
            "vs_edge",
            "fs_line",
            &[Some(edge_layout)],
            wgpu::PrimitiveTopology::TriangleList,
            depth(false, 0),
            &target(blend),
        );
        let points = make(
            "scene_points",
            "vs_point",
            "fs_point",
            &[Some(instance_layout)],
            wgpu::PrimitiveTopology::TriangleList,
            depth(true, -2),
            &target(None),
        );
        let lines = make(
            "scene_lines",
            "vs_line",
            "fs_line",
            &[Some(line_layout.clone())],
            wgpu::PrimitiveTopology::TriangleList,
            depth(false, 0),
            &target(blend),
        );
        let lines_hidden = make(
            "scene_lines_hidden",
            "vs_line",
            "fs_line_hidden",
            &[Some(line_layout)],
            wgpu::PrimitiveTopology::TriangleList,
            depth_cmp(false, 0, wgpu::CompareFunction::Greater),
            &target(blend),
        );

        Self {
            mesh_opaque,
            mesh_blend,
            edges,
            points,
            lines,
            lines_hidden,
            globals_buf,
            globals_bg,
            object_layout,
            object_buf,
            object_bg,
            object_capacity,
            line_buf,
            line_capacity,
            line_count: 0,
            meshes: Vec::new(),
            resident: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
        }
    }

    /// Where the renderer stamps the last frame that uploaded a mesh, as
    /// `frame_no + 1` (0 until one did). The window reads it to know when a
    /// new part is held by the GPU (the perf check's load time).
    #[must_use]
    pub fn resident_frame(&self) -> std::sync::Arc<std::sync::atomic::AtomicU64> {
        std::sync::Arc::clone(&self.resident)
    }

    /// True when mesh index `id` is resident.
    #[must_use]
    pub fn has_mesh(&self, id: usize) -> bool {
        self.meshes.get(id).is_some_and(Option::is_some)
    }

    /// Upload a mesh's vertices and triangles (idempotent per index); its
    /// edges wait until a frame draws them. True when it was uploaded now.
    pub fn upload_mesh(&mut self, device: &wgpu::Device, id: usize, mesh: &Arc<Mesh>) -> bool {
        if self.has_mesh(id) {
            return false;
        }
        if self.meshes.len() <= id {
            self.meshes.resize_with(id + 1, || None);
        }
        let positions = geometry::vertex_positions(mesh);
        let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("scene_mesh_vertices"),
            contents: bytemuck::cast_slice(&positions),
            usage: wgpu::BufferUsages::VERTEX,
        });
        // The triangles are already the index layout: no copy.
        let tri_indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("scene_mesh_tris"),
            contents: bytemuck::cast_slice::<[u32; 3], u8>(mesh.triangles()),
            usage: wgpu::BufferUsages::INDEX,
        });
        let slot = self.meshes.get_mut(id);
        if let Some(slot) = slot {
            *slot = Some(MeshGpu {
                mesh: Arc::clone(mesh),
                vertices,
                tri_indices,
                tri_count: (mesh.triangle_count() * 3) as u32,
                edges: None,
                vertex_count: positions.len() as u32,
            });
            return true;
        }
        false
    }

    fn upload_frame(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, frame: &SceneFrame) {
        if frame.reset_meshes {
            self.meshes.clear();
        }
        let mut uploaded = false;
        for (id, mesh) in &frame.new_meshes {
            uploaded |= self.upload_mesh(device, *id, mesh);
        }
        if uploaded {
            self.resident.store(
                resident_stamp(frame.frame_no),
                std::sync::atomic::Ordering::Release,
            );
        }
        // Edges of the meshes this frame draws with edges, the first time
        // they are drawn (the renderer, not the window, remembers which it
        // holds, so a dropped frame or a reset cannot lose track).
        let build = edges_to_build(&frame.items, |id| {
            self.meshes
                .get(id)
                .and_then(Option::as_ref)
                .map(|m| m.edges.is_some())
        });
        for id in build {
            if let Some(Some(mesh)) = self.meshes.get_mut(id) {
                mesh.ensure_edges(device);
            }
        }

        queue.write_buffer(&self.globals_buf, 0, bytemuck::bytes_of(&frame.globals));

        let needed = (frame.items.len() as u64).max(1) * OBJECT_STRIDE;
        if needed > self.object_capacity {
            self.object_capacity = needed.next_power_of_two();
            self.object_buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("scene_objects"),
                size: self.object_capacity,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.object_bg = object_bind_group(device, &self.object_layout, &self.object_buf);
        }
        if !frame.items.is_empty() {
            let mut staged = vec![0u8; frame.items.len() * OBJECT_STRIDE as usize];
            for (i, item) in frame.items.iter().enumerate() {
                let (edge, params) = match item.edges {
                    Some(e) => (
                        e.color,
                        [e.width * 0.5, if e.halo { 1.1 } else { 0.0 }, 0.0, 0.0],
                    ),
                    None => ([0.0; 4], [0.5, 0.0, 0.0, 0.0]),
                };
                let uniform = ObjectUniform {
                    model: item.model,
                    color: item.color,
                    params,
                    edge,
                };
                let start = i * OBJECT_STRIDE as usize;
                let bytes = bytemuck::bytes_of(&uniform);
                if let Some(dst) = staged.get_mut(start..start + bytes.len()) {
                    dst.copy_from_slice(bytes);
                }
            }
            queue.write_buffer(&self.object_buf, 0, &staged);
        }

        let line_bytes = bytemuck::cast_slice::<_, u8>(&frame.lines);
        if line_bytes.len() as u64 > self.line_capacity {
            self.line_capacity = (line_bytes.len() as u64).next_power_of_two();
            self.line_buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("scene_lines"),
                size: self.line_capacity,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        if !line_bytes.is_empty() {
            queue.write_buffer(&self.line_buf, 0, line_bytes);
        }
        self.line_count = frame.lines.len() as u32;
    }

    fn draw(&self, frame: &SceneFrame, pass: &mut wgpu::RenderPass<'static>) {
        pass.set_bind_group(0, &self.globals_bg, &[]);

        let offset_of = |i: usize| [u32::try_from(i as u64 * OBJECT_STRIDE).unwrap_or(0)];

        // 1) Opaque fills (depth-writing), their edges, mesh points.
        pass.set_pipeline(&self.mesh_opaque);
        for (i, item) in frame.items.iter().enumerate() {
            if item.is_transparent() || !plan::passes(item.mode).fill {
                continue;
            }
            let Some(mesh) = self.meshes.get(item.mesh).and_then(Option::as_ref) else {
                continue;
            };
            pass.set_bind_group(1, &self.object_bg, &offset_of(i));
            pass.set_vertex_buffer(0, mesh.vertices.slice(..));
            pass.set_index_buffer(mesh.tri_indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..mesh.tri_count, 0, 0..1);
        }

        // Edges: one band per edge, as the item's style says.
        pass.set_pipeline(&self.edges);
        for (i, item) in frame.items.iter().enumerate() {
            if item.edges.is_none() {
                continue;
            }
            let Some((segments, count)) = self
                .meshes
                .get(item.mesh)
                .and_then(Option::as_ref)
                .and_then(|m| m.edges.as_ref())
            else {
                continue;
            };
            if *count == 0 {
                continue;
            }
            pass.set_bind_group(1, &self.object_bg, &offset_of(i));
            pass.set_vertex_buffer(0, segments.slice(..));
            pass.draw(0..6, 0..*count);
        }

        pass.set_pipeline(&self.points);
        for (i, item) in frame.items.iter().enumerate() {
            if !plan::passes(item.mode).points {
                continue;
            }
            let Some(mesh) = self.meshes.get(item.mesh).and_then(Option::as_ref) else {
                continue;
            };
            pass.set_bind_group(1, &self.object_bg, &offset_of(i));
            pass.set_vertex_buffer(0, mesh.vertices.slice(..));
            pass.draw(0..6, 0..mesh.vertex_count);
        }

        // 2) Transparent fills, far to near (the frame is pre-sorted).
        pass.set_pipeline(&self.mesh_blend);
        for (i, item) in frame.items.iter().enumerate() {
            if !item.is_transparent() || !plan::passes(item.mode).fill {
                continue;
            }
            let Some(mesh) = self.meshes.get(item.mesh).and_then(Option::as_ref) else {
                continue;
            };
            pass.set_bind_group(1, &self.object_bg, &offset_of(i));
            pass.set_vertex_buffer(0, mesh.vertices.slice(..));
            pass.set_index_buffer(mesh.tri_indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..mesh.tri_count, 0, 0..1);
        }

        // 3) Lines where nothing hides them, then where solids do (as faint
        // as each pen says). One instance per line.
        let segments = self.line_count / 2;
        if segments > 0 {
            // Group 1 must stay bound for layout compatibility even though
            // vs_line ignores it.
            pass.set_bind_group(1, &self.object_bg, &offset_of(0));
            pass.set_vertex_buffer(0, self.line_buf.slice(..));
            pass.set_pipeline(&self.lines);
            pass.draw(0..6, 0..segments);
            pass.set_pipeline(&self.lines_hidden);
            pass.draw(0..6, 0..segments);
        }
    }
}

/// The per-frame paint callback handed to egui.
pub struct SceneCallback {
    /// The frame to draw.
    pub frame: SceneFrame,
}

impl egui_wgpu::CallbackTrait for SceneCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen: &egui_wgpu::ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if let Some(renderer) = resources.get_mut::<SceneRenderer>() {
            renderer.upload_frame(device, queue, &self.frame);
        }
        Vec::new()
    }

    fn paint(
        &self,
        _info: eframe::egui::epaint::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        resources: &egui_wgpu::CallbackResources,
    ) {
        if let Some(renderer) = resources.get::<SceneRenderer>() {
            renderer.draw(&self.frame, pass);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(mesh: usize, edges: bool) -> DrawItem {
        DrawItem {
            mesh,
            model: [[0.0; 4]; 4],
            color: [1.0; 4],
            mode: if edges {
                DisplayMode::ShadedEdges
            } else {
                DisplayMode::Shaded
            },
            depth: 0.0,
            edges: edges.then_some(EdgeStyle {
                color: [0.0, 0.0, 0.0, 1.0],
                width: 1.0,
                halo: false,
            }),
        }
    }

    #[test]
    fn edges_are_built_for_meshes_drawn_with_edges_the_first_time_only() {
        // Mesh 0 and 3 drawn with edges (0 twice), 1 shaded, 2 with edges
        // already built, 4 with edges but not held by the renderer.
        let items = [
            item(3, true),
            item(0, true),
            item(1, false),
            item(2, true),
            item(0, true),
            item(4, true),
        ];
        let held = |id: usize| match id {
            0 | 1 | 3 => Some(false),
            2 => Some(true),
            _ => None,
        };
        assert_eq!(edges_to_build(&items, held), vec![0, 3]);
        // Once built, the next frame builds nothing.
        assert!(edges_to_build(&items, |id| (id < 4).then_some(true)).is_empty());
        // Only shaded: nothing, even though no mesh has edges.
        let shaded = [item(0, false), item(1, false)];
        assert!(edges_to_build(&shaded, |_| Some(false)).is_empty());
    }
}
