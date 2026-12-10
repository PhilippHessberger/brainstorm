use std::collections::HashMap;

use brainstorm_core::{BBox, Camera, CanvasState, MediaKind, Stroke, WorldPoint};
use glow::HasContext;

use crate::media::{decode_image_bytes, target_pdf_width_bucket, DecodedImage, PdfRenderWorker};
use crate::{
    adaptive_grid_spacing, classify_stroke_lod_with_config, clip_segment_to_rect, RenderConfig,
    RenderStats, StrokeLod,
};

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct CapsuleInstance {
    pub p0: [f32; 2],
    pub p1: [f32; 2],
    pub r0: f32,
    pub r1: f32,
    pub color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PolyVertex {
    pub pos: [f32; 2],
    pub color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct TexVertex {
    pos: [f32; 2],
    uv: [f32; 2],
}

const MAX_VRAM_TEXTURE_BYTES: usize = 256 * 1024 * 1024;

struct CachedTexture {
    texture: glow::Texture,
    tex_width: u32,
    #[allow(dead_code)]
    tex_height: u32,
    byte_size: usize,
    last_used_frame: u64,
}

unsafe fn as_byte_slice<T>(slice: &[T]) -> &[u8] {
    core::slice::from_raw_parts(slice.as_ptr() as *const u8, core::mem::size_of_val(slice))
}

pub struct GpuRenderer {
    gl: glow::Context,
    grid_program: glow::Program,
    capsule_program: glow::Program,
    poly_program: glow::Program,
    tex_program: glow::Program,

    grid_vao: glow::VertexArray,
    capsule_vao: glow::VertexArray,
    capsule_vbo: glow::Buffer,
    poly_vao: glow::VertexArray,
    poly_vbo: glow::Buffer,
    tex_vao: glow::VertexArray,
    tex_vbo: glow::Buffer,

    // Uniform locations
    grid_locs: GridUniforms,
    capsule_locs: CapsuleUniforms,
    poly_locs: PolyUniforms,
    tex_locs: TexUniforms,

    textures: HashMap<(u64, u32), CachedTexture>,
    total_texture_bytes: usize,
    frame_counter: u64,
    pub instances: Vec<CapsuleInstance>,
    pub poly_verts: Vec<PolyVertex>,
    queried_entries: Vec<(u64, usize)>,
    remote_cursors: HashMap<u32, (WorldPoint, [f32; 3])>,
}

struct GridUniforms {
    u_viewport: glow::UniformLocation,
    u_scale: glow::UniformLocation,
    u_fine_px: glow::UniformLocation,
    u_coarse_px: glow::UniformLocation,
    u_origin_fine: glow::UniformLocation,
    u_origin_coarse: glow::UniformLocation,
    u_fine_alpha: glow::UniformLocation,
    u_coarse_alpha: glow::UniformLocation,
    u_bg_color: glow::UniformLocation,
    u_grid_fine_color: glow::UniformLocation,
    u_grid_coarse_color: glow::UniformLocation,
}

struct CapsuleUniforms {
    u_viewport: glow::UniformLocation,
}

struct PolyUniforms {
    u_viewport: glow::UniformLocation,
}

struct TexUniforms {
    u_viewport: glow::UniformLocation,
    u_tex: glow::UniformLocation,
}

impl GpuRenderer {
    /// # Safety
    /// The caller must ensure that a valid OpenGL context is active and current.
    pub unsafe fn new(gl: glow::Context) -> Result<Self, String> {
        // Compile shaders
        let grid_vs_src = "#version 330 core\n\
            void main() {\n\
                float x = float((gl_VertexID & 1) << 2);\n\
                float y = float((gl_VertexID & 2) << 1);\n\
                gl_Position = vec4(x - 1.0, y - 1.0, 0.0, 1.0);\n\
            }";

        let grid_fs_src = "#version 330 core\n\
            out vec4 frag_color;\n\
            uniform vec2 u_viewport;\n\
            uniform float u_scale;\n\
            uniform float u_fine_px;\n\
            uniform float u_coarse_px;\n\
            uniform vec2 u_origin_fine;\n\
            uniform vec2 u_origin_coarse;\n\
            uniform float u_fine_alpha;\n\
            uniform float u_coarse_alpha;\n\
            uniform vec3 u_bg_color;\n\
            uniform vec3 u_grid_fine_color;\n\
            uniform vec3 u_grid_coarse_color;\n\
            void main() {\n\
                vec2 p = vec2(gl_FragCoord.x / u_scale, u_viewport.y - gl_FragCoord.y / u_scale);\n\
                vec2 df = mod(p - u_origin_fine + 0.5 * u_fine_px, u_fine_px) - 0.5 * u_fine_px;\n\
                float dist_f = length(df);\n\
                float dot_f = smoothstep(1.1 + 0.5, 1.1 - 0.5, dist_f);\n\
                vec2 dc = mod(p - u_origin_coarse + 0.5 * u_coarse_px, u_coarse_px) - 0.5 * u_coarse_px;\n\
                float dist_c = length(dc);\n\
                float dot_c = smoothstep(1.8 + 0.5, 1.8 - 0.5, dist_c);\n\
                vec3 col = u_bg_color;\n\
                col = mix(col, u_grid_fine_color, dot_f * u_fine_alpha);\n\
                col = mix(col, u_grid_coarse_color, dot_c * u_coarse_alpha);\n\
                frag_color = vec4(col, 1.0);\n\
            }";

        let capsule_vs_src = "#version 330 core\n\
            layout(location = 0) in vec2 a_p0;\n\
            layout(location = 1) in vec2 a_p1;\n\
            layout(location = 2) in float a_r0;\n\
            layout(location = 3) in float a_r1;\n\
            layout(location = 4) in vec4 a_color;\n\
            uniform vec2 u_viewport;\n\
            out vec2 v_pos;\n\
            out vec2 v_p0;\n\
            out vec2 v_p1;\n\
            out float v_r0;\n\
            out float v_r1;\n\
            out vec4 v_color;\n\
            void main() {\n\
                float max_r = max(a_r0, a_r1);\n\
                vec2 bmin = clamp(min(a_p0, a_p1) - vec2(max_r + 1.5), vec2(0.0), u_viewport);\n\
                vec2 bmax = clamp(max(a_p0, a_p1) + vec2(max_r + 1.5), vec2(0.0), u_viewport);\n\
                vec2 corner = vec2(float((gl_VertexID & 1)), float((gl_VertexID & 2) >> 1));\n\
                vec2 pos = mix(bmin, bmax, corner);\n\
                vec2 ndc = vec2(pos.x / u_viewport.x * 2.0 - 1.0, 1.0 - pos.y / u_viewport.y * 2.0);\n\
                gl_Position = vec4(ndc, 0.0, 1.0);\n\
                v_pos = pos;\n\
                v_p0 = a_p0;\n\
                v_p1 = a_p1;\n\
                v_r0 = a_r0;\n\
                v_r1 = a_r1;\n\
                v_color = a_color;\n\
            }";

        let capsule_fs_src = "#version 330 core\n\
            in vec2 v_pos;\n\
            in vec2 v_p0;\n\
            in vec2 v_p1;\n\
            in float v_r0;\n\
            in float v_r1;\n\
            in vec4 v_color;\n\
            out vec4 frag_color;\n\
            void main() {\n\
                vec2 pa = v_pos - v_p0;\n\
                vec2 ba = v_p1 - v_p0;\n\
                float len_sq = dot(ba, ba);\n\
                float h = (len_sq > 1e-6) ? clamp(dot(pa, ba) / len_sq, 0.0, 1.0) : 0.0;\n\
                float r = mix(v_r0, v_r1, h);\n\
                float d = length(pa - ba * h) - r;\n\
                float cov = smoothstep(0.6, -0.6, d);\n\
                if (cov <= 0.0) discard;\n\
                frag_color = vec4(v_color.rgb, v_color.a * cov);\n\
            }";

        let poly_vs_src = "#version 330 core\n\
            layout(location = 0) in vec2 a_pos;\n\
            layout(location = 1) in vec4 a_color;\n\
            uniform vec2 u_viewport;\n\
            out vec4 v_color;\n\
            void main() {\n\
                vec2 ndc = vec2(a_pos.x / u_viewport.x * 2.0 - 1.0, 1.0 - a_pos.y / u_viewport.y * 2.0);\n\
                gl_Position = vec4(ndc, 0.0, 1.0);\n\
                v_color = a_color;\n\
            }";

        let poly_fs_src = "#version 330 core\n\
            in vec4 v_color;\n\
            out vec4 frag_color;\n\
            void main() {\n\
                frag_color = v_color;\n\
            }";

        let tex_vs_src = "#version 330 core\n\
            layout(location = 0) in vec2 a_pos;\n\
            layout(location = 1) in vec2 a_uv;\n\
            uniform vec2 u_viewport;\n\
            out vec2 v_uv;\n\
            void main() {\n\
                vec2 ndc = vec2(a_pos.x / u_viewport.x * 2.0 - 1.0, 1.0 - a_pos.y / u_viewport.y * 2.0);\n\
                gl_Position = vec4(ndc, 0.0, 1.0);\n\
                v_uv = a_uv;\n\
            }";

        let tex_fs_src = "#version 330 core\n\
            in vec2 v_uv;\n\
            uniform sampler2D u_tex;\n\
            out vec4 frag_color;\n\
            void main() {\n\
                frag_color = texture(u_tex, v_uv);\n\
            }";

        let grid_program = link_program(&gl, grid_vs_src, grid_fs_src)?;
        let capsule_program = link_program(&gl, capsule_vs_src, capsule_fs_src)?;
        let poly_program = link_program(&gl, poly_vs_src, poly_fs_src)?;
        let tex_program = link_program(&gl, tex_vs_src, tex_fs_src)?;

        let grid_locs = GridUniforms {
            u_viewport: gl
                .get_uniform_location(grid_program, "u_viewport")
                .ok_or_else(|| "Missing u_viewport in grid shader".to_string())?,
            u_scale: gl
                .get_uniform_location(grid_program, "u_scale")
                .ok_or_else(|| "Missing u_scale in grid shader".to_string())?,
            u_fine_px: gl
                .get_uniform_location(grid_program, "u_fine_px")
                .ok_or_else(|| "Missing u_fine_px in grid shader".to_string())?,
            u_coarse_px: gl
                .get_uniform_location(grid_program, "u_coarse_px")
                .ok_or_else(|| "Missing u_coarse_px in grid shader".to_string())?,
            u_origin_fine: gl
                .get_uniform_location(grid_program, "u_origin_fine")
                .ok_or_else(|| "Missing u_origin_fine in grid shader".to_string())?,
            u_origin_coarse: gl
                .get_uniform_location(grid_program, "u_origin_coarse")
                .ok_or_else(|| "Missing u_origin_coarse in grid shader".to_string())?,
            u_fine_alpha: gl
                .get_uniform_location(grid_program, "u_fine_alpha")
                .ok_or_else(|| "Missing u_fine_alpha in grid shader".to_string())?,
            u_coarse_alpha: gl
                .get_uniform_location(grid_program, "u_coarse_alpha")
                .ok_or_else(|| "Missing u_coarse_alpha in grid shader".to_string())?,
            u_bg_color: gl
                .get_uniform_location(grid_program, "u_bg_color")
                .ok_or_else(|| "Missing u_bg_color in grid shader".to_string())?,
            u_grid_fine_color: gl
                .get_uniform_location(grid_program, "u_grid_fine_color")
                .ok_or_else(|| "Missing u_grid_fine_color in grid shader".to_string())?,
            u_grid_coarse_color: gl
                .get_uniform_location(grid_program, "u_grid_coarse_color")
                .ok_or_else(|| "Missing u_grid_coarse_color in grid shader".to_string())?,
        };

        let capsule_locs = CapsuleUniforms {
            u_viewport: gl
                .get_uniform_location(capsule_program, "u_viewport")
                .ok_or_else(|| "Missing u_viewport in capsule shader".to_string())?,
        };

        let poly_locs = PolyUniforms {
            u_viewport: gl
                .get_uniform_location(poly_program, "u_viewport")
                .ok_or_else(|| "Missing u_viewport in poly shader".to_string())?,
        };

        let tex_locs = TexUniforms {
            u_viewport: gl
                .get_uniform_location(tex_program, "u_viewport")
                .ok_or_else(|| "Missing u_viewport in tex shader".to_string())?,
            u_tex: gl
                .get_uniform_location(tex_program, "u_tex")
                .ok_or_else(|| "Missing u_tex in tex shader".to_string())?,
        };

        let grid_vao = gl.create_vertex_array()?;

        let capsule_vao = gl.create_vertex_array()?;
        let capsule_vbo = gl.create_buffer()?;
        gl.bind_vertex_array(Some(capsule_vao));
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(capsule_vbo));

        let stride = core::mem::size_of::<CapsuleInstance>() as i32;
        // p0: vec2 (loc 0)
        gl.enable_vertex_attrib_array(0);
        gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, stride, 0);
        gl.vertex_attrib_divisor(0, 1);

        // p1: vec2 (loc 1)
        gl.enable_vertex_attrib_array(1);
        gl.vertex_attrib_pointer_f32(1, 2, glow::FLOAT, false, stride, 8);
        gl.vertex_attrib_divisor(1, 1);

        // r0: float (loc 2)
        gl.enable_vertex_attrib_array(2);
        gl.vertex_attrib_pointer_f32(2, 1, glow::FLOAT, false, stride, 16);
        gl.vertex_attrib_divisor(2, 1);

        // r1: float (loc 3)
        gl.enable_vertex_attrib_array(3);
        gl.vertex_attrib_pointer_f32(3, 1, glow::FLOAT, false, stride, 20);
        gl.vertex_attrib_divisor(3, 1);

        // color: vec4 (loc 4)
        gl.enable_vertex_attrib_array(4);
        gl.vertex_attrib_pointer_f32(4, 4, glow::FLOAT, false, stride, 24);
        gl.vertex_attrib_divisor(4, 1);

        gl.bind_vertex_array(None);
        gl.bind_buffer(glow::ARRAY_BUFFER, None);

        let poly_vao = gl.create_vertex_array()?;
        let poly_vbo = gl.create_buffer()?;
        gl.bind_vertex_array(Some(poly_vao));
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(poly_vbo));

        let poly_stride = core::mem::size_of::<PolyVertex>() as i32;
        // pos: vec2 (loc 0)
        gl.enable_vertex_attrib_array(0);
        gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, poly_stride, 0);
        // color: vec4 (loc 1)
        gl.enable_vertex_attrib_array(1);
        gl.vertex_attrib_pointer_f32(1, 4, glow::FLOAT, false, poly_stride, 8);

        gl.bind_vertex_array(None);
        gl.bind_buffer(glow::ARRAY_BUFFER, None);

        let tex_vao = gl.create_vertex_array()?;
        let tex_vbo = gl.create_buffer()?;
        gl.bind_vertex_array(Some(tex_vao));
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(tex_vbo));

        let tex_stride = core::mem::size_of::<TexVertex>() as i32;
        // pos: vec2 (loc 0)
        gl.enable_vertex_attrib_array(0);
        gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, tex_stride, 0);
        // uv: vec2 (loc 1)
        gl.enable_vertex_attrib_array(1);
        gl.vertex_attrib_pointer_f32(1, 2, glow::FLOAT, false, tex_stride, 8);

        gl.bind_vertex_array(None);
        gl.bind_buffer(glow::ARRAY_BUFFER, None);

        Ok(Self {
            gl,
            grid_program,
            capsule_program,
            poly_program,
            tex_program,
            grid_vao,
            capsule_vao,
            capsule_vbo,
            poly_vao,
            poly_vbo,
            tex_vao,
            tex_vbo,
            grid_locs,
            capsule_locs,
            poly_locs,
            tex_locs,
            textures: HashMap::new(),
            total_texture_bytes: 0,
            frame_counter: 0,
            instances: Vec::new(),
            poly_verts: Vec::new(),
            queried_entries: Vec::new(),
            remote_cursors: HashMap::new(),
        })
    }

    pub fn set_remote_cursor(&mut self, peer_id: u32, cursor: Option<(WorldPoint, [f32; 3])>) {
        match cursor {
            Some(c) => {
                self.remote_cursors.insert(peer_id, c);
            }
            None => {
                self.remote_cursors.remove(&peer_id);
            }
        }
    }

    pub fn clear_remote_cursors(&mut self) {
        self.remote_cursors.clear();
    }

    pub fn upload_decoded_texture(&mut self, asset_id: u64, page_index: u32, img: &DecodedImage) {
        if img.width == 0 || img.height == 0 {
            return;
        }
        let key = (asset_id, page_index);
        if let Some(existing) = self.textures.get(&key) {
            if existing.tex_width > img.width {
                return;
            }
        }
        self.insert_texture_with_lru(key, img);
    }

    fn insert_texture_with_lru(&mut self, key: (u64, u32), img: &DecodedImage) {
        unsafe {
            let Ok(mut cached) = upload_rgba_texture(&self.gl, img) else {
                return;
            };
            cached.last_used_frame = self.frame_counter;
            let new_bytes = cached.byte_size;

            if let Some(old) = self.textures.insert(key, cached) {
                self.total_texture_bytes = self.total_texture_bytes.saturating_sub(old.byte_size);
                self.gl.delete_texture(old.texture);
            }
            self.total_texture_bytes = self.total_texture_bytes.saturating_add(new_bytes);

            while self.total_texture_bytes > MAX_VRAM_TEXTURE_BYTES && self.textures.len() > 1 {
                let oldest_key = self
                    .textures
                    .iter()
                    .filter(|(&k, _)| k != key)
                    .min_by_key(|(_, v)| v.last_used_frame)
                    .map(|(&k, _)| k);
                let Some(evict_key) = oldest_key else {
                    break;
                };
                if let Some(evicted) = self.textures.remove(&evict_key) {
                    self.total_texture_bytes =
                        self.total_texture_bytes.saturating_sub(evicted.byte_size);
                    self.gl.delete_texture(evicted.texture);
                }
            }
        }
    }

    pub fn render(
        &mut self,
        state: &CanvasState,
        logical_w: f64,
        logical_h: f64,
        scale_factor: i32,
    ) -> RenderStats {
        self.render_with_options(
            state,
            None,
            None,
            None,
            &RenderConfig::default(),
            logical_w,
            logical_h,
            scale_factor,
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_with_options(
        &mut self,
        state: &CanvasState,
        camera_override: Option<&Camera>,
        highlight_viewport: Option<BBox>,
        lod_reference: Option<(&Camera, BBox)>,
        config: &RenderConfig,
        logical_w: f64,
        logical_h: f64,
        scale_factor: i32,
        selected_media_id: Option<u64>,
        pdf_worker: Option<&PdfRenderWorker>,
    ) -> RenderStats {
        let mut stats = RenderStats::default();
        self.frame_counter = self.frame_counter.saturating_add(1);
        let is_overview = lod_reference.is_some();
        let camera = camera_override.unwrap_or(&state.camera);
        let ref_cam = match lod_reference {
            Some((rc, _)) => rc,
            None => camera,
        };

        unsafe {
            self.gl.viewport(
                0,
                0,
                (logical_w as i32) * scale_factor,
                (logical_h as i32) * scale_factor,
            );

            self.gl.enable(glow::BLEND);
            self.gl
                .blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);

            // -----------------------------------------------------------------
            // Pass 1: Dot-Grid
            // -----------------------------------------------------------------
            if !config.show_grid {
                self.gl.clear_color(
                    config.bg_color[0],
                    config.bg_color[1],
                    config.bg_color[2],
                    1.0,
                );
                self.gl.clear(glow::COLOR_BUFFER_BIT);
            } else {
                let gl = &self.gl;
                gl.use_program(Some(self.grid_program));

                let fine_spacing = adaptive_grid_spacing(camera.zoom, 24.0);
                let coarse_spacing = fine_spacing * 10.0;
                let fine_px = (fine_spacing * camera.zoom) as f32;
                let coarse_px = (coarse_spacing * camera.zoom) as f32;

                let fine_alpha = ((fine_px - 24.0) / 100.0).clamp(0.0, 1.0) * 0.35;
                let coarse_alpha = 0.45f32;

                let (ox, oy) =
                    camera.world_to_screen(WorldPoint::new(0.0, 0.0), logical_w, logical_h);
                let origin_fine_x = ox.rem_euclid(fine_spacing * camera.zoom) as f32;
                let origin_fine_y = oy.rem_euclid(fine_spacing * camera.zoom) as f32;
                let origin_coarse_x = ox.rem_euclid(coarse_spacing * camera.zoom) as f32;
                let origin_coarse_y = oy.rem_euclid(coarse_spacing * camera.zoom) as f32;

                gl.uniform_2_f32(
                    Some(&self.grid_locs.u_viewport),
                    logical_w as f32,
                    logical_h as f32,
                );
                gl.uniform_1_f32(Some(&self.grid_locs.u_scale), scale_factor as f32);
                gl.uniform_1_f32(Some(&self.grid_locs.u_fine_px), fine_px);
                gl.uniform_1_f32(Some(&self.grid_locs.u_coarse_px), coarse_px);
                gl.uniform_2_f32(
                    Some(&self.grid_locs.u_origin_fine),
                    origin_fine_x,
                    origin_fine_y,
                );
                gl.uniform_2_f32(
                    Some(&self.grid_locs.u_origin_coarse),
                    origin_coarse_x,
                    origin_coarse_y,
                );
                gl.uniform_1_f32(Some(&self.grid_locs.u_fine_alpha), fine_alpha);
                gl.uniform_1_f32(Some(&self.grid_locs.u_coarse_alpha), coarse_alpha);
                gl.uniform_3_f32(
                    Some(&self.grid_locs.u_bg_color),
                    config.bg_color[0],
                    config.bg_color[1],
                    config.bg_color[2],
                );
                gl.uniform_3_f32(
                    Some(&self.grid_locs.u_grid_fine_color),
                    config.grid_fine_color[0],
                    config.grid_fine_color[1],
                    config.grid_fine_color[2],
                );
                gl.uniform_3_f32(
                    Some(&self.grid_locs.u_grid_coarse_color),
                    config.grid_coarse_color[0],
                    config.grid_coarse_color[1],
                    config.grid_coarse_color[2],
                );

                gl.bind_vertex_array(Some(self.grid_vao));
                gl.draw_arrays(glow::TRIANGLES, 0, 3);
                gl.bind_vertex_array(None);
            }

            self.instances.clear();
            self.poly_verts.clear();
            let viewport_world = camera.visible_world_bounds(logical_w, logical_h);

            // -----------------------------------------------------------------
            // Pass 1.5: Media (Images & PDF Pages)
            // -----------------------------------------------------------------
            if !state.media_items().is_empty() {
                #[derive(Clone, Copy, PartialEq, Eq)]
                enum ActiveMediaProgram {
                    None,
                    Tex,
                    Poly,
                }
                let mut active_prog = ActiveMediaProgram::None;

                for item in state.media_items() {
                    if !item.bounds().intersects(&viewport_world) {
                        continue;
                    }

                    let [tl_w, tr_w, br_w, bl_w] = item.corners_world();
                    let (tl_x, tl_y) = camera.world_to_screen(tl_w, logical_w, logical_h);
                    let (tr_x, tr_y) = camera.world_to_screen(tr_w, logical_w, logical_h);
                    let (br_x, br_y) = camera.world_to_screen(br_w, logical_w, logical_h);
                    let (bl_x, bl_y) = camera.world_to_screen(bl_w, logical_w, logical_h);

                    let screen_w = (tr_x - tl_x).hypot(tr_y - tl_y);
                    let screen_h = (bl_x - tl_x).hypot(bl_y - tl_y);
                    if screen_w < 2.0 || screen_h < 2.0 {
                        continue;
                    }

                    let key = match item.kind {
                        MediaKind::Image => (item.asset_id, 0),
                        MediaKind::PdfPage { page_index } => (item.asset_id, page_index),
                    };

                    let desired_w = target_pdf_width_bucket(screen_w * scale_factor.max(1) as f64);

                    let mut tex_to_draw: Option<glow::Texture> = None;
                    let mut draw_paper_placeholder = false;

                    match item.kind {
                        MediaKind::Image => {
                            if !self.textures.contains_key(&key) {
                                if let Some(asset) = state.media_asset(item.asset_id) {
                                    if let Ok(decoded) = decode_image_bytes(&asset.data) {
                                        self.insert_texture_with_lru(key, &decoded);
                                    }
                                }
                            }
                            if let Some(cached) = self.textures.get_mut(&key) {
                                cached.last_used_frame = self.frame_counter;
                                tex_to_draw = Some(cached.texture);
                            }
                        }
                        MediaKind::PdfPage { page_index } => {
                            if is_overview {
                                draw_paper_placeholder = true;
                            } else {
                                let mut needs_request = false;
                                if let Some(cached) = self.textures.get_mut(&key) {
                                    cached.last_used_frame = self.frame_counter;
                                    tex_to_draw = Some(cached.texture);
                                    if cached.tex_width < desired_w {
                                        needs_request = true;
                                    }
                                } else {
                                    draw_paper_placeholder = true;
                                    needs_request = true;
                                }
                                if needs_request {
                                    if let (Some(worker), Some(asset)) =
                                        (pdf_worker, state.media_asset(item.asset_id))
                                    {
                                        worker.request_page(
                                            item.asset_id,
                                            page_index,
                                            desired_w,
                                            &asset.data,
                                        );
                                    }
                                }
                            }
                        }
                    }

                    let tl = [tl_x as f32, tl_y as f32];
                    let tr = [tr_x as f32, tr_y as f32];
                    let br = [br_x as f32, br_y as f32];
                    let bl = [bl_x as f32, bl_y as f32];

                    if let Some(texture) = tex_to_draw {
                        let gl = &self.gl;
                        if active_prog != ActiveMediaProgram::Tex {
                            gl.use_program(Some(self.tex_program));
                            gl.uniform_2_f32(
                                Some(&self.tex_locs.u_viewport),
                                logical_w as f32,
                                logical_h as f32,
                            );
                            gl.uniform_1_i32(Some(&self.tex_locs.u_tex), 0);
                            gl.active_texture(glow::TEXTURE0);
                            gl.bind_vertex_array(Some(self.tex_vao));
                            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.tex_vbo));
                            active_prog = ActiveMediaProgram::Tex;
                        }

                        let verts = [
                            TexVertex {
                                pos: tl,
                                uv: [0.0, 0.0],
                            },
                            TexVertex {
                                pos: tr,
                                uv: [1.0, 0.0],
                            },
                            TexVertex {
                                pos: br,
                                uv: [1.0, 1.0],
                            },
                            TexVertex {
                                pos: tl,
                                uv: [0.0, 0.0],
                            },
                            TexVertex {
                                pos: br,
                                uv: [1.0, 1.0],
                            },
                            TexVertex {
                                pos: bl,
                                uv: [0.0, 1.0],
                            },
                        ];

                        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                        gl.buffer_data_u8_slice(
                            glow::ARRAY_BUFFER,
                            as_byte_slice(&verts),
                            glow::STREAM_DRAW,
                        );
                        gl.draw_arrays(glow::TRIANGLES, 0, 6);
                    } else if draw_paper_placeholder {
                        let gl = &self.gl;
                        if active_prog != ActiveMediaProgram::Poly {
                            if active_prog == ActiveMediaProgram::Tex {
                                gl.bind_texture(glow::TEXTURE_2D, None);
                            }
                            gl.use_program(Some(self.poly_program));
                            gl.uniform_2_f32(
                                Some(&self.poly_locs.u_viewport),
                                logical_w as f32,
                                logical_h as f32,
                            );
                            gl.bind_vertex_array(Some(self.poly_vao));
                            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.poly_vbo));
                            active_prog = ActiveMediaProgram::Poly;
                        }

                        let paper_color = if is_overview {
                            [0.97, 0.97, 0.98, 0.95]
                        } else {
                            [1.0, 1.0, 1.0, 1.0]
                        };
                        let verts = [
                            PolyVertex {
                                pos: tl,
                                color: paper_color,
                            },
                            PolyVertex {
                                pos: tr,
                                color: paper_color,
                            },
                            PolyVertex {
                                pos: br,
                                color: paper_color,
                            },
                            PolyVertex {
                                pos: tl,
                                color: paper_color,
                            },
                            PolyVertex {
                                pos: br,
                                color: paper_color,
                            },
                            PolyVertex {
                                pos: bl,
                                color: paper_color,
                            },
                        ];

                        gl.buffer_data_u8_slice(
                            glow::ARRAY_BUFFER,
                            as_byte_slice(&verts),
                            glow::STREAM_DRAW,
                        );
                        gl.draw_arrays(glow::TRIANGLES, 0, 6);
                    }

                    if matches!(item.kind, MediaKind::PdfPage { .. }) {
                        let border_color = if is_overview {
                            [0.65, 0.68, 0.74, 0.9]
                        } else {
                            [0.75, 0.77, 0.82, 0.9]
                        };
                        let border_r = 0.5;
                        for (p0, p1) in [(tl, tr), (tr, br), (br, bl), (bl, tl)] {
                            self.instances.push(CapsuleInstance {
                                p0,
                                p1,
                                r0: border_r,
                                r1: border_r,
                                color: border_color,
                            });
                        }
                    }
                }

                if active_prog != ActiveMediaProgram::None {
                    let gl = &self.gl;
                    if active_prog == ActiveMediaProgram::Tex {
                        gl.bind_texture(glow::TEXTURE_2D, None);
                    }
                    gl.bind_vertex_array(None);
                    gl.bind_buffer(glow::ARRAY_BUFFER, None);
                }
            }

            let gl = &self.gl;

            // -----------------------------------------------------------------
            // Pass 2 & 3: Strokes (Collect & Render)
            // -----------------------------------------------------------------
            stats.strokes_total = state.stroke_count();

            let mut process_stroke = |stroke: &Stroke, min_seg_px_override: Option<f64>| {
                if stroke.points.is_empty() {
                    return;
                }

                let lod_res = if let Some((ref_cam_inner, ref_viewport)) = lod_reference {
                    classify_stroke_lod_with_config(stroke, ref_cam_inner, &ref_viewport, config)
                } else {
                    match min_seg_px_override {
                        Some(val) => StrokeLod::Full {
                            min_segment_px: val,
                        },
                        None => {
                            classify_stroke_lod_with_config(stroke, camera, &viewport_world, config)
                        }
                    }
                };

                match lod_res {
                    StrokeLod::Culled => {
                        stats.strokes_culled += 1;
                        if lod_reference.is_none() {
                            return;
                        }
                    }
                    StrokeLod::DotHint => {
                        stats.strokes_dot_hint += 1;
                        let pt = stroke.points[0];
                        let (sx, sy) = camera.world_to_screen(pt.pos, logical_w, logical_h);
                        let color = if config.color_by_lod || lod_reference.is_some() {
                            [0.15, 0.45, 0.95, 0.85]
                        } else {
                            [0.25, 0.45, 0.75, 0.55]
                        };
                        self.instances.push(CapsuleInstance {
                            p0: [sx as f32, sy as f32],
                            p1: [sx as f32, sy as f32],
                            r0: 1.8,
                            r1: 1.8,
                            color,
                        });
                        if lod_reference.is_none() {
                            return;
                        }
                    }
                    StrokeLod::Full { .. } => {
                        stats.strokes_full += 1;
                    }
                }

                let min_segment_px = match lod_res {
                    StrokeLod::Full { min_segment_px } => min_segment_px,
                    _ => 0.0,
                };

                let mut last_screen_pt: Option<(f64, f64)> = None;
                let mut last_r = 0.0;
                let mut last_world_r = 0.0;

                for (i, pt) in stroke.points.iter().enumerate() {
                    let (sx, sy) = camera.world_to_screen(pt.pos, logical_w, logical_h);
                    let world_r = 0.5 * stroke.base_width * (0.2 + 1.3 * pt.pressure as f64);
                    let r = world_r * camera.zoom;

                    if i == 0 {
                        last_screen_pt = Some((sx, sy));
                        last_r = r;
                        last_world_r = world_r;
                        continue;
                    }

                    let Some((prev_x, prev_y)) = last_screen_pt else {
                        continue;
                    };
                    let dist = (sx - prev_x).hypot(sy - prev_y);

                    if min_seg_px_override.is_none()
                        && dist < min_segment_px
                        && i < stroke.points.len() - 1
                    {
                        continue;
                    }

                    let x0 = prev_x;
                    let y0 = prev_y;
                    let x1 = sx;
                    let y1 = sy;
                    let r0 = last_r;
                    let r1 = r;
                    let world_r_avg = (last_world_r + world_r) * 0.5;
                    let ref_r = world_r_avg * ref_cam.zoom;

                    let fade_start = config.fade_start_radius_px;
                    let fade_end = config.fade_end_radius_px.max(fade_start + 1.0);

                    if !matches!(lod_res, StrokeLod::Culled) && ref_r >= fade_end {
                        if lod_reference.is_some() {
                            // Debug overview: very pale orange-gray
                            let raw_max_r = r0.max(r1);
                            let min_bx = x0.min(x1) - raw_max_r - 2.0;
                            let max_bx = x0.max(x1) + raw_max_r + 2.0;
                            let min_by = y0.min(y1) - raw_max_r - 2.0;
                            let max_by = y0.max(y1) + raw_max_r + 2.0;
                            if max_bx >= 0.0
                                && min_bx <= logical_w
                                && max_by >= 0.0
                                && min_by <= logical_h
                            {
                                self.instances.push(CapsuleInstance {
                                    p0: [x0 as f32, y0 as f32],
                                    p1: [x1 as f32, y1 as f32],
                                    r0: r0.max(0.25) as f32,
                                    r1: r1.max(0.25) as f32,
                                    color: [0.92, 0.55, 0.2, 0.25],
                                });
                            }
                        }
                        // Otherwise (main view): completely skip (0 GPU cost)
                        last_screen_pt = Some((sx, sy));
                        last_r = r;
                        last_world_r = world_r;
                        continue;
                    }

                    let mut alpha_factor = 1.0f32;
                    let mut is_fade_zone = false;
                    if ref_r > fade_start {
                        alpha_factor = (1.0 - (ref_r - fade_start) / (fade_end - fade_start))
                            .clamp(0.0, 1.0) as f32;
                        is_fade_zone = true;
                    }

                    let raw_max_r = r0.max(r1);
                    let base_alpha = ((raw_max_r * 2.0) / 0.5).clamp(0.04, 1.0) as f32;
                    let alpha = base_alpha * alpha_factor;

                    let capsule_color = match lod_res {
                        StrokeLod::Culled => [0.55, 0.55, 0.55, 0.5],
                        StrokeLod::DotHint => [0.15, 0.45, 0.95, 0.85],
                        StrokeLod::Full { .. } => {
                            if is_fade_zone && (config.color_by_lod || lod_reference.is_some()) {
                                [0.92, 0.42, 0.05, alpha]
                            } else if config.color_by_lod || lod_reference.is_some() {
                                [0.1, 0.55, 0.2, alpha]
                            } else {
                                [stroke.color.r, stroke.color.g, stroke.color.b, alpha]
                            }
                        }
                    };

                    // Quick BBox check
                    let min_bx = x0.min(x1) - raw_max_r - 2.0;
                    let max_bx = x0.max(x1) + raw_max_r + 2.0;
                    let min_by = y0.min(y1) - raw_max_r - 2.0;
                    let max_by = y0.max(y1) + raw_max_r + 2.0;

                    if max_bx >= 0.0 && min_bx <= logical_w && max_by >= 0.0 && min_by <= logical_h
                    {
                        let pad = raw_max_r + 8.0;
                        let (cx0, cy0, cx1, cy1) = if x0 < -1e6
                            || x0 > 1e6
                            || y0 < -1e6
                            || y0 > 1e6
                            || x1 < -1e6
                            || x1 > 1e6
                            || y1 < -1e6
                            || y1 > 1e6
                        {
                            match clip_segment_to_rect(
                                x0,
                                y0,
                                x1,
                                y1,
                                -pad,
                                -pad,
                                logical_w + pad,
                                logical_h + pad,
                            ) {
                                Some(((bx0, by0), (bx1, by1))) => (bx0, by0, bx1, by1),
                                None => {
                                    last_screen_pt = Some((sx, sy));
                                    last_r = r;
                                    last_world_r = world_r;
                                    continue;
                                }
                            }
                        } else {
                            (x0, y0, x1, y1)
                        };

                        let r0_draw = r0.max(0.25) as f32;
                        let r1_draw = r1.max(0.25) as f32;

                        self.instances.push(CapsuleInstance {
                            p0: [cx0 as f32, cy0 as f32],
                            p1: [cx1 as f32, cy1 as f32],
                            r0: r0_draw,
                            r1: r1_draw,
                            color: capsule_color,
                        });
                    }

                    last_screen_pt = Some((sx, sy));
                    last_r = r;
                    last_world_r = world_r;
                }

                if stroke.points.len() == 1 {
                    let pt = stroke.points[0];
                    let (sx, sy) = camera.world_to_screen(pt.pos, logical_w, logical_h);
                    let world_r = 0.5 * stroke.base_width * (0.2 + 1.3 * pt.pressure as f64);
                    let r = world_r * camera.zoom;
                    let ref_r = world_r * ref_cam.zoom;

                    let fade_start = config.fade_start_radius_px;
                    let fade_end = config.fade_end_radius_px.max(fade_start + 1.0);

                    if !matches!(lod_res, StrokeLod::Culled) && ref_r >= fade_end {
                        if lod_reference.is_some() {
                            let min_bx = sx - r - 2.0;
                            let max_bx = sx + r + 2.0;
                            let min_by = sy - r - 2.0;
                            let max_by = sy + r + 2.0;
                            if max_bx >= 0.0
                                && min_bx <= logical_w
                                && max_by >= 0.0
                                && min_by <= logical_h
                            {
                                self.instances.push(CapsuleInstance {
                                    p0: [sx as f32, sy as f32],
                                    p1: [sx as f32, sy as f32],
                                    r0: r.max(0.25) as f32,
                                    r1: r.max(0.25) as f32,
                                    color: [0.92, 0.55, 0.2, 0.25],
                                });
                            }
                        }
                        return;
                    }

                    let mut alpha_factor = 1.0f32;
                    let mut is_fade_zone = false;
                    if ref_r > fade_start {
                        alpha_factor = (1.0 - (ref_r - fade_start) / (fade_end - fade_start))
                            .clamp(0.0, 1.0) as f32;
                        is_fade_zone = true;
                    }

                    let base_alpha = ((r * 2.0) / 0.5).clamp(0.04, 1.0) as f32;
                    let alpha = base_alpha * alpha_factor;

                    let capsule_color = match lod_res {
                        StrokeLod::Culled => [0.55, 0.55, 0.55, 0.5],
                        StrokeLod::DotHint => [0.15, 0.45, 0.95, 0.85],
                        StrokeLod::Full { .. } => {
                            if is_fade_zone && (config.color_by_lod || lod_reference.is_some()) {
                                [0.92, 0.42, 0.05, alpha]
                            } else if config.color_by_lod || lod_reference.is_some() {
                                [0.1, 0.55, 0.2, alpha]
                            } else {
                                [stroke.color.r, stroke.color.g, stroke.color.b, alpha]
                            }
                        }
                    };

                    let min_bx = sx - r - 2.0;
                    let max_bx = sx + r + 2.0;
                    let min_by = sy - r - 2.0;
                    let max_by = sy + r + 2.0;

                    if max_bx >= 0.0 && min_bx <= logical_w && max_by >= 0.0 && min_by <= logical_h
                    {
                        let r_draw = r.max(0.25) as f32;
                        self.instances.push(CapsuleInstance {
                            p0: [sx as f32, sy as f32],
                            p1: [sx as f32, sy as f32],
                            r0: r_draw,
                            r1: r_draw,
                            color: capsule_color,
                        });
                    }
                }
            };

            let mut queried = std::mem::take(&mut self.queried_entries);
            state.query_viewport_sorted_slots(viewport_world, &mut queried);
            for &(_, slot) in &queried {
                if let Some(stroke) = state.stroke_by_slot(slot) {
                    stats.strokes_queried += 1;
                    process_stroke(stroke, None);
                }
            }
            self.queried_entries = queried;

            if let Some(active) = &state.active_stroke {
                process_stroke(active, Some(0.0));
            }

            stats.strokes_culled = stats
                .strokes_total
                .saturating_sub(stats.strokes_full + stats.strokes_dot_hint);

            // Viewport Highlight Rahmen (`highlight_viewport: Option<BBox>`)
            if let Some(hv) = highlight_viewport {
                let tl = camera.world_to_screen(
                    WorldPoint::new(hv.min_x, hv.min_y),
                    logical_w,
                    logical_h,
                );
                let tr = camera.world_to_screen(
                    WorldPoint::new(hv.max_x, hv.min_y),
                    logical_w,
                    logical_h,
                );
                let br = camera.world_to_screen(
                    WorldPoint::new(hv.max_x, hv.max_y),
                    logical_w,
                    logical_h,
                );
                let bl = camera.world_to_screen(
                    WorldPoint::new(hv.min_x, hv.max_y),
                    logical_w,
                    logical_h,
                );

                let frame_color = [0.9, 0.15, 0.15, 0.9];
                let frame_r = 1.5;

                let edges = [(tl, tr), (tr, br), (br, bl), (bl, tl)];

                for (p0, p1) in edges {
                    self.instances.push(CapsuleInstance {
                        p0: [p0.0 as f32, p0.1 as f32],
                        p1: [p1.0 as f32, p1.1 as f32],
                        r0: frame_r,
                        r1: frame_r,
                        color: frame_color,
                    });
                }

                let frame_w = (tr.0 - tl.0).abs();
                let frame_h = (bl.1 - tl.1).abs();
                if frame_w < 4.0 || frame_h < 4.0 {
                    let cx = (hv.min_x + hv.max_x) * 0.5;
                    let cy = (hv.min_y + hv.max_y) * 0.5;
                    let (csx, csy) =
                        camera.world_to_screen(WorldPoint::new(cx, cy), logical_w, logical_h);
                    self.instances.push(CapsuleInstance {
                        p0: [csx as f32, csy as f32],
                        p1: [csx as f32, csy as f32],
                        r0: 4.0,
                        r1: 4.0,
                        color: frame_color,
                    });
                }
            }

            // Auswahl-Overlay für selektiertes MediaItem in der Hauptansicht
            if !is_overview {
                if let Some(sel_id) = selected_media_id {
                    if let Some(item) = state.media_item(sel_id) {
                        let [tl_w, tr_w, br_w, bl_w] = item.corners_world();
                        let (tl_x, tl_y) = camera.world_to_screen(tl_w, logical_w, logical_h);
                        let (tr_x, tr_y) = camera.world_to_screen(tr_w, logical_w, logical_h);
                        let (br_x, br_y) = camera.world_to_screen(br_w, logical_w, logical_h);
                        let (bl_x, bl_y) = camera.world_to_screen(bl_w, logical_w, logical_h);

                        let screen_w = (tr_x - tl_x).hypot(tr_y - tl_y);
                        let screen_h = (bl_x - tl_x).hypot(bl_y - tl_y);
                        if screen_w >= 2.0 && screen_h >= 2.0 {
                            let sel_color = [0.15, 0.45, 0.95, 0.95];
                            let handle_fill = [1.0, 1.0, 1.0, 1.0];
                            let tl = [tl_x as f32, tl_y as f32];
                            let tr = [tr_x as f32, tr_y as f32];
                            let br = [br_x as f32, br_y as f32];
                            let bl = [bl_x as f32, bl_y as f32];

                            for (p0, p1) in [(tl, tr), (tr, br), (br, bl), (bl, tl)] {
                                self.instances.push(CapsuleInstance {
                                    p0,
                                    p1,
                                    r0: 1.5,
                                    r1: 1.5,
                                    color: sel_color,
                                });
                            }

                            // Dreh-Handle 26 px oberhalb der oberen Mitte
                            let top_mid = [(tl_x + tr_x) * 0.5, (tl_y + tr_y) * 0.5];
                            let up_dx = tl_x - bl_x;
                            let up_dy = tl_y - bl_y;
                            let up_len = up_dx.hypot(up_dy);
                            let (ux, uy) = if up_len > 1e-6 {
                                (up_dx / up_len, up_dy / up_len)
                            } else {
                                (0.0, -1.0)
                            };
                            let rot_pos = [
                                (top_mid[0] + ux * 26.0) as f32,
                                (top_mid[1] + uy * 26.0) as f32,
                            ];
                            let top_mid_f = [top_mid[0] as f32, top_mid[1] as f32];

                            self.instances.push(CapsuleInstance {
                                p0: top_mid_f,
                                p1: rot_pos,
                                r0: 1.25,
                                r1: 1.25,
                                color: sel_color,
                            });

                            for corner in [tl, tr, br, bl] {
                                self.instances.push(CapsuleInstance {
                                    p0: corner,
                                    p1: corner,
                                    r0: 6.0,
                                    r1: 6.0,
                                    color: sel_color,
                                });
                                self.instances.push(CapsuleInstance {
                                    p0: corner,
                                    p1: corner,
                                    r0: 3.8,
                                    r1: 3.8,
                                    color: handle_fill,
                                });
                            }

                            self.instances.push(CapsuleInstance {
                                p0: rot_pos,
                                p1: rot_pos,
                                r0: 6.0,
                                r1: 6.0,
                                color: sel_color,
                            });
                            self.instances.push(CapsuleInstance {
                                p0: rot_pos,
                                p1: rot_pos,
                                r0: 3.8,
                                r1: 3.8,
                                color: handle_fill,
                            });
                        }
                    }
                }
            }

            // Remote-Cursor in der Hauptansicht
            if !is_overview {
                for &(pos, [r, g, b]) in self.remote_cursors.values() {
                    let (sx, sy) = camera.world_to_screen(pos, logical_w, logical_h);
                    if sx.is_finite()
                        && sy.is_finite()
                        && sx >= -16.0
                        && sx <= logical_w + 16.0
                        && sy >= -16.0
                        && sy <= logical_h + 16.0
                    {
                        let p = [sx as f32, sy as f32];
                        self.instances.push(CapsuleInstance {
                            p0: p,
                            p1: p,
                            r0: 7.0,
                            r1: 7.0,
                            color: [r, g, b, 0.9],
                        });
                        self.instances.push(CapsuleInstance {
                            p0: p,
                            p1: p,
                            r0: 3.0,
                            r1: 3.0,
                            color: [1.0, 1.0, 1.0, 0.95],
                        });
                    }
                }
            }

            // Render Capsule Instances
            if !self.instances.is_empty() {
                gl.use_program(Some(self.capsule_program));
                gl.uniform_2_f32(
                    Some(&self.capsule_locs.u_viewport),
                    logical_w as f32,
                    logical_h as f32,
                );

                gl.bind_vertex_array(Some(self.capsule_vao));
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.capsule_vbo));
                gl.buffer_data_u8_slice(
                    glow::ARRAY_BUFFER,
                    as_byte_slice(&self.instances),
                    glow::DYNAMIC_DRAW,
                );

                gl.draw_arrays_instanced(glow::TRIANGLE_STRIP, 0, 4, self.instances.len() as i32);
                gl.bind_vertex_array(None);
                gl.bind_buffer(glow::ARRAY_BUFFER, None);
            }

            // Render Polygons (mega strokes)
            if !self.poly_verts.is_empty() {
                gl.use_program(Some(self.poly_program));
                gl.uniform_2_f32(
                    Some(&self.poly_locs.u_viewport),
                    logical_w as f32,
                    logical_h as f32,
                );

                gl.bind_vertex_array(Some(self.poly_vao));
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.poly_vbo));
                gl.buffer_data_u8_slice(
                    glow::ARRAY_BUFFER,
                    as_byte_slice(&self.poly_verts),
                    glow::DYNAMIC_DRAW,
                );

                gl.draw_arrays(glow::TRIANGLES, 0, self.poly_verts.len() as i32);
                gl.bind_vertex_array(None);
                gl.bind_buffer(glow::ARRAY_BUFFER, None);
            }

            stats.capsule_instances = self.instances.len();
            stats.poly_triangles = self.poly_verts.len() / 3;
            stats
        }
    }

    /// # Safety
    /// The caller must ensure that a valid OpenGL context is active and current when clearing textures.
    pub unsafe fn clear_textures(&mut self) {
        let gl = &self.gl;
        for (_, cached) in self.textures.drain() {
            gl.delete_texture(cached.texture);
        }
        self.total_texture_bytes = 0;
    }

    /// # Safety
    /// The caller must ensure that a valid OpenGL context is active and current when destroying GL objects.
    pub unsafe fn destroy(&self) {
        let gl = &self.gl;
        for cached in self.textures.values() {
            gl.delete_texture(cached.texture);
        }
        gl.delete_program(self.grid_program);
        gl.delete_program(self.capsule_program);
        gl.delete_program(self.poly_program);
        gl.delete_program(self.tex_program);
        gl.delete_vertex_array(self.grid_vao);
        gl.delete_vertex_array(self.capsule_vao);
        gl.delete_buffer(self.capsule_vbo);
        gl.delete_vertex_array(self.poly_vao);
        gl.delete_buffer(self.poly_vbo);
        gl.delete_vertex_array(self.tex_vao);
        gl.delete_buffer(self.tex_vbo);
    }
}

unsafe fn upload_rgba_texture(
    gl: &glow::Context,
    img: &DecodedImage,
) -> Result<CachedTexture, String> {
    let tex = gl.create_texture()?;
    gl.bind_texture(glow::TEXTURE_2D, Some(tex));
    gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
    gl.tex_parameter_i32(
        glow::TEXTURE_2D,
        glow::TEXTURE_MIN_FILTER,
        glow::LINEAR_MIPMAP_LINEAR as i32,
    );
    gl.tex_parameter_i32(
        glow::TEXTURE_2D,
        glow::TEXTURE_MAG_FILTER,
        glow::LINEAR as i32,
    );
    gl.tex_parameter_i32(
        glow::TEXTURE_2D,
        glow::TEXTURE_WRAP_S,
        glow::CLAMP_TO_EDGE as i32,
    );
    gl.tex_parameter_i32(
        glow::TEXTURE_2D,
        glow::TEXTURE_WRAP_T,
        glow::CLAMP_TO_EDGE as i32,
    );
    gl.tex_image_2d(
        glow::TEXTURE_2D,
        0,
        glow::RGBA8 as i32,
        img.width as i32,
        img.height as i32,
        0,
        glow::RGBA,
        glow::UNSIGNED_BYTE,
        Some(&img.rgba),
    );
    gl.generate_mipmap(glow::TEXTURE_2D);
    gl.bind_texture(glow::TEXTURE_2D, None);
    let byte_size = img.rgba.len();
    Ok(CachedTexture {
        texture: tex,
        tex_width: img.width,
        tex_height: img.height,
        byte_size,
        last_used_frame: 0,
    })
}

unsafe fn compile_shader(
    gl: &glow::Context,
    shader_type: u32,
    source: &str,
) -> Result<glow::Shader, String> {
    let shader = gl.create_shader(shader_type)?;
    gl.shader_source(shader, source);
    gl.compile_shader(shader);
    if gl.get_shader_compile_status(shader) {
        Ok(shader)
    } else {
        let log = gl.get_shader_info_log(shader);
        gl.delete_shader(shader);
        Err(log)
    }
}

unsafe fn link_program(
    gl: &glow::Context,
    vs_src: &str,
    fs_src: &str,
) -> Result<glow::Program, String> {
    let program = gl.create_program()?;
    let vs = compile_shader(gl, glow::VERTEX_SHADER, vs_src)?;
    let fs = compile_shader(gl, glow::FRAGMENT_SHADER, fs_src)?;
    gl.attach_shader(program, vs);
    gl.attach_shader(program, fs);
    gl.link_program(program);

    gl.detach_shader(program, vs);
    gl.detach_shader(program, fs);
    gl.delete_shader(vs);
    gl.delete_shader(fs);

    if gl.get_program_link_status(program) {
        Ok(program)
    } else {
        let log = gl.get_program_info_log(program);
        gl.delete_program(program);
        Err(log)
    }
}
