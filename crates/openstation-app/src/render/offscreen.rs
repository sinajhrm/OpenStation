//! A picture of the 3D view without a window: `view` under `--mcp
//! --headless`, `--serve` and the built-in assistant's runs without the
//! window (M8, stage 1's "headless needs an offscreen render").
//!
//! The window's own renderer ([`SceneRenderer`]) draws the station's part of
//! a frame ([`super::frame::station_frame`]) into a texture instead of the
//! window, over the background the window paints for the theme, and the
//! texture is read back. So the picture is the window's, without its egui
//! overlays: the same pipelines, lines, transparency and depth. The window
//! keeps taking its own screenshot (it shows what the user sees).
//!
//! No executor and no new crate: wgpu comes with eframe, and its adapter
//! and device requests are driven by a short polling loop with a no-op
//! waker. The GPU objects are made on the first picture and kept for the
//! process. Nothing here opens a connection or starts a program. For the
//! full story: docs/decisions.md, package M8-2a11.

use super::frame::{StationView, station_frame};
use super::{DEPTH_FORMAT, SceneFrame, SceneRenderer};
use crate::hook::AppAutomation;
use crate::i18n::{WorkText as W, tw};
use crate::settings::{Settings, Theme};
use eframe::egui_wgpu::wgpu;
use glam::DVec2;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use viewport::camera::{Camera, ViewPreset};

/// The size a picture is drawn at, pixels: the size the window's
/// verification screenshots use.
pub const DRAW_W: u32 = 1280;
/// … its height.
pub const DRAW_H: u32 = 800;
/// The longest side of the picture sent, pixels (the window's pictures for
/// AI clients are shrunk to the same).
pub const MAX_PICTURE: usize = 1024;

/// The colour format drawn into. egui-wgpu prefers `Rgba8Unorm` or
/// `Bgra8Unorm` for the window's surface and falls back to the first format
/// the surface offers when it offers neither; the two it prefers hold the
/// same values, since the scene shader writes gamma-encoded colour itself
/// (`Globals::misc.w`). This one needs no swap on readback. A window that
/// fell back to an sRGB format encodes twice and looks lighter than this
/// picture; the window logs its format at start ("graphics: window colour
/// format …") so a difference can be told apart.
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// How long a request to the graphics system may take before it counts as
/// failed.
const WAIT: Duration = Duration::from_secs(30);

/// The 3D view's background as the window paints it before the scene:
/// sRGB bytes at its top and bottom (the same twice for one colour).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Background {
    /// At the top edge.
    pub top: [u8; 4],
    /// At the bottom edge.
    pub bottom: [u8; 4],
}

impl Background {
    /// The pixels of a `w` x `h` view (RGBA, top row first): each row the
    /// colour egui gives a pixel centre of the window's gradient, a straight
    /// blend in sRGB from top to bottom.
    #[must_use]
    pub fn pixels(&self, w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::with_capacity(w as usize * h as usize * 4);
        for y in 0..h {
            let t = (f64::from(y) + 0.5) / f64::from(h.max(1));
            let mut px = [0u8; 4];
            for (k, v) in px.iter_mut().enumerate() {
                let a = f64::from(self.top[k]);
                let b = f64::from(self.bottom[k]);
                // In 0..=255: a blend of two bytes.
                *v = (a + (b - a) * t).round().clamp(0.0, 255.0) as u8;
            }
            for _ in 0..w {
                out.extend_from_slice(&px);
            }
        }
        out
    }
}

/// What a picture takes from the settings: the theme (background and line
/// colours), the gradient switch and the line pens.
#[derive(Debug, Clone, PartialEq)]
pub struct ViewLook {
    /// The theme.
    pub theme: Theme,
    /// A gradient behind the scene.
    pub gradient: bool,
    /// How lines look (Preferences, 3D lines).
    pub strokes: crate::look::Strokes,
}

impl ViewLook {
    /// From settings.
    #[must_use]
    pub fn of(settings: &Settings) -> Self {
        Self {
            theme: settings.theme(),
            gradient: settings.gradient(),
            strokes: settings.strokes().clone(),
        }
    }

    /// The background the window paints behind the scene.
    #[must_use]
    pub fn background(&self) -> Background {
        let (top, bottom) = crate::ui::view_background(self.theme, self.gradient);
        Background { top, bottom }
    }
}

/// The look pictures take in this process: the defaults until
/// [`use_settings`] (a run with saved settings sets them at its start).
static LOOK: Mutex<Option<ViewLook>> = Mutex::new(None);

/// Pictures from now on take these settings' look (`--mcp`, `--serve`,
/// `--script` and `--exec` call it with the saved settings; tests and
/// verification runs keep the defaults).
pub fn use_settings(settings: &Settings) {
    if let Ok(mut g) = LOOK.lock() {
        *g = Some(ViewLook::of(settings));
    }
}

/// The look pictures take now.
#[must_use]
pub fn look() -> ViewLook {
    LOOK.lock()
        .ok()
        .and_then(|g| g.clone())
        .unwrap_or_else(|| ViewLook::of(&Settings::in_memory()))
}

/// Drive a future to its end on this thread: poll it with a waker that does
/// nothing, sleeping a millisecond between tries. `None` when it is not
/// done within [`WAIT`].
// ASSUMPTION: wgpu's adapter and device requests complete when polled this
// way on native back ends (wgpu 30's own `Device::noop` polls them once
// with a no-op waker); checked by the offscreen picture's test, not by
// wgpu's documentation (docs/decisions.md, package M8-2a11).
fn block_on<F: Future>(future: F) -> Option<F::Output> {
    let mut future = std::pin::pin!(future);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    let started = Instant::now();
    loop {
        if let std::task::Poll::Ready(v) = future.as_mut().poll(&mut cx) {
            return Some(v);
        }
        if started.elapsed() > WAIT {
            return None;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// The renderer drawing into a texture, with its own device.
pub struct Offscreen {
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: SceneRenderer,
    /// The adapter's name and back end, for the log.
    adapter: String,
    /// The first error the device reported since the last picture began.
    error: Arc<Mutex<Option<String>>>,
}

impl Offscreen {
    /// A device on the graphics adapter the window would take, else on a
    /// software adapter the system has; with the back ends the window uses
    /// (`WGPU_BACKEND` chooses others, as it does for the window).
    ///
    /// # Errors
    /// The no-adapter sentence when there is no adapter or no device.
    pub fn new() -> Result<Self, String> {
        Self::with_backends(
            wgpu::Backends::from_env().unwrap_or(wgpu::Backends::PRIMARY | wgpu::Backends::GL),
        )
    }

    /// As [`Offscreen::new`], with these back ends only (none: there is no
    /// adapter, as on a computer without graphics).
    ///
    /// # Errors
    /// The no-adapter sentence when there is no adapter or no device.
    pub fn with_backends(backends: wgpu::Backends) -> Result<Self, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends,
            flags: wgpu::InstanceFlags::from_build_config().with_env(),
            memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
            backend_options: wgpu::BackendOptions::from_env_or_default(),
            display: None,
        });
        // The window's choice first (egui-wgpu's default: high performance
        // unless `WGPU_POWER_PREF` says otherwise), then a software adapter.
        // ASSUMPTION: an adapter can be requested with no surface, and
        // `force_fallback_adapter` gives the system's software adapter where
        // one exists (WARP on Windows, a software Vulkan driver on Linux);
        // read in wgpu-types 30's `RequestAdapterOptions`, checked by the
        // offscreen picture's test (docs/decisions.md, package M8-2a11).
        let power =
            wgpu::PowerPreference::from_env().unwrap_or(wgpu::PowerPreference::HighPerformance);
        let adapter = [false, true].into_iter().find_map(|fallback| {
            block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: power,
                force_fallback_adapter: fallback,
                compatible_surface: None,
                apply_limit_buckets: false,
            }))
            .and_then(Result::ok)
        });
        let Some(adapter) = adapter else {
            log::info!(target: "openstation", "offscreen picture: no graphics adapter");
            return Err(tw(W::ViewNoAdapter).to_owned());
        };
        let info = adapter.get_info();
        let name = format!("{} ({:?})", info.name, info.backend);
        let device = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("openstation_offscreen"),
            required_features: wgpu::Features::empty(),
            // Exactly what the adapter has: always a valid request.
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .and_then(Result::ok);
        let Some((device, queue)) = device else {
            log::info!(target: "openstation", "offscreen picture: no device on {name}");
            return Err(tw(W::ViewNoAdapter).to_owned());
        };
        // A validation error is reported here, not as a panic.
        let error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let sink = Arc::clone(&error);
        device.on_uncaptured_error(Arc::new(move |e: wgpu::Error| {
            if let Ok(mut g) = sink.lock()
                && g.is_none()
            {
                *g = Some(e.to_string());
            }
        }));
        log::info!(target: "openstation", "offscreen picture on {name}");
        let renderer = SceneRenderer::new(&device, FORMAT, 1);
        Ok(Self {
            device,
            queue,
            renderer,
            adapter: name,
            error,
        })
    }

    /// The adapter it draws on (name and back end).
    #[must_use]
    pub fn adapter(&self) -> &str {
        &self.adapter
    }

    /// Draw `frame` at `w` x `h` over `background`: the pixels, RGBA, the
    /// top row first.
    ///
    /// # Errors
    /// A sentence when the graphics system fails to draw or read back.
    pub fn picture(
        &mut self,
        frame: &SceneFrame,
        w: u32,
        h: u32,
        background: Background,
    ) -> Result<Vec<u8>, String> {
        if let Ok(mut g) = self.error.lock() {
            *g = None;
        }
        let failed = |why: &str| crate::i18n::fill(tw(W::ViewDrawFailed), &[why]);
        let size = wgpu::Extent3d {
            width: w.max(1),
            height: h.max(1),
            depth_or_array_layers: 1,
        };
        let target = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("openstation_offscreen_target"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let depth = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("openstation_offscreen_depth"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        // The background first, as the window paints its gradient before
        // the scene; the scene is drawn over it without clearing.
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &background.pixels(size.width, size.height),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * size.width),
                rows_per_image: Some(size.height),
            },
            size,
        );
        self.renderer.upload_frame(&self.device, &self.queue, frame);
        let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());
        // Rows of a copy to a buffer start at multiples of 256 bytes.
        let row = 4 * size.width;
        let padded =
            row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("openstation_offscreen_readback"),
            size: u64::from(padded) * u64::from(size.height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("openstation_offscreen"),
            });
        {
            let mut pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("openstation_offscreen_scene"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &target_view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                        depth_slice: None,
                    })],
                    // As egui-wgpu clears the window's depth buffer.
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: wgpu::StoreOp::Discard,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                })
                .forget_lifetime();
            self.renderer.draw(frame, &mut pass);
        }
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(size.height),
                },
            },
            size,
        );
        self.queue.submit([encoder.finish()]);
        let mapped: Arc<Mutex<Option<Result<(), wgpu::BufferAsyncError>>>> =
            Arc::new(Mutex::new(None));
        let done = Arc::clone(&mapped);
        readback.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            if let Ok(mut g) = done.lock() {
                *g = Some(r);
            }
        });
        // Waits until the copy is done and the map's callback has run.
        if let Err(e) = self.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(WAIT),
        }) {
            return Err(failed(&e.to_string()));
        }
        if let Some(e) = self.error.lock().ok().and_then(|mut g| g.take()) {
            return Err(failed(&e));
        }
        match mapped.lock().ok().and_then(|mut g| g.take()) {
            Some(Ok(())) => {}
            Some(Err(e)) => return Err(failed(&e.to_string())),
            None => return Err(failed("the picture was not read back in time")),
        }
        let view = readback
            .slice(..)
            .get_mapped_range()
            .map_err(|e| failed(&e.to_string()))?;
        let mut out = Vec::with_capacity(row as usize * size.height as usize);
        for line in view.chunks(padded as usize).take(size.height as usize) {
            out.extend_from_slice(line.get(..row as usize).unwrap_or(line));
        }
        drop(view);
        readback.unmap();
        Ok(out)
    }
}

/// The renderer of this process, made on the first picture (`Err`: there is
/// no adapter; remembered, so a computer without one is asked once).
static SHARED: Mutex<Option<Result<Offscreen, String>>> = Mutex::new(None);

/// A side of the view by its `view` word (`None`: as it is).
///
/// # Errors
/// A sentence naming the words when `word` is none of them.
pub fn preset_of(word: &str) -> Result<Option<ViewPreset>, String> {
    Ok(Some(match word.trim().to_ascii_lowercase().as_str() {
        "" | "current" => return Ok(None),
        "iso" => ViewPreset::Iso,
        "top" => ViewPreset::Top,
        "bottom" => ViewPreset::Bottom,
        "front" => ViewPreset::Front,
        "back" => ViewPreset::Back,
        "left" => ViewPreset::Left,
        "right" => ViewPreset::Right,
        _ => return Err(crate::i18n::fill(tw(W::ViewUnknownSide), &[word])),
    }))
}

/// The camera a picture is taken with: a copy of the station's, fitted to
/// what `fit` names (selected on a trial copy, as the window's `view` selects
/// and fits) and turned to `view`, its clip planes covering the scene. The
/// station's own camera and selection do not change.
///
/// # Errors
/// An unknown `view` word.
pub fn picture_camera(
    app: &AppAutomation,
    view: &str,
    fit: Option<&str>,
    aspect: f64,
) -> Result<Camera, String> {
    let preset = preset_of(view)?;
    let mut camera = app.state.camera;
    if let Some(names) = fit {
        let mut copy = app.trial_copy();
        let mut ctx = crate::api::Ctx {
            app: &mut copy,
            settings: None,
        };
        // Whatever kind the names are, as the window does.
        let picked = ["objects", "paths", "targets"].into_iter().any(|k| {
            crate::api::run(&mut ctx, &crate::api::Call::new("select").with(k, names)).is_ok()
        });
        if picked && let Some(bounds) = copy.state.multi_selection_bounds() {
            camera.fit(bounds, aspect);
        }
    }
    if let Some(p) = preset {
        camera.set_preset(p);
    }
    // As the window keeps them every frame (`AppState::update_scene_radius`).
    if let Some(bounds) = app.state.scene_bounds() {
        let centre_offset = (bounds.center().as_dvec3() - camera.target).length();
        camera.set_scene_radius(centre_offset + f64::from(bounds.bounding_radius()));
    }
    Ok(camera)
}

/// What a picture of `app` draws from `camera`: the station's part of the
/// window's frame, every mesh handed over again (a picture holds nothing
/// from the one before), and an opened backup's lines as the window shows
/// them when it opens one. Takes the look's pens ([`crate::look::sync`]).
#[must_use]
pub fn picture_frame(app: &AppAutomation, camera: &Camera, look: &ViewLook) -> SceneFrame {
    crate::look::sync(&look.strokes, look.theme == Theme::Light);
    let size = DVec2::new(f64::from(DRAW_W), f64::from(DRAW_H));
    let mut frame = station_frame(&app.state, camera, &StationView::default(), size);
    frame.reset_meshes = true;
    crate::ui::plain_cell_lines(&app.state, &mut frame.lines);
    frame
}

/// `view` without the window: a PNG of the 3D view of `app` from `view`,
/// fitted to `fit`, drawn at [`DRAW_W`] x [`DRAW_H`] and shrunk to
/// [`MAX_PICTURE`] as the window's pictures are. A tool result: the picture,
/// or the sentence that says why there is none.
#[must_use]
pub fn view_result(app: &AppAutomation, view: &str, fit: Option<&str>) -> mcp::ToolResult {
    match view_png(app, view, fit) {
        Ok((png, w, h)) => mcp::ToolResult::text(crate::i18n::fill(
            tw(W::McpPicture),
            &[&w.to_string(), &h.to_string()],
        ))
        .with_png(&png),
        Err(e) => mcp::ToolResult::error(e),
    }
}

/// [`view_result`]'s picture: the PNG and its size.
///
/// # Errors
/// An unknown side, no adapter, or a failure to draw.
pub fn view_png(
    app: &AppAutomation,
    view: &str,
    fit: Option<&str>,
) -> Result<(Vec<u8>, usize, usize), String> {
    let aspect = f64::from(DRAW_W) / f64::from(DRAW_H);
    let camera = picture_camera(app, view, fit, aspect)?;
    let look = look();
    let frame = picture_frame(app, &camera, &look);
    let rgba = {
        let mut shared = SHARED.lock().map_err(|_| tw(W::ViewNoAdapter).to_owned())?;
        let made = shared.get_or_insert_with(Offscreen::new);
        let offscreen = made.as_mut().map_err(|e| e.clone())?;
        offscreen.picture(&frame, DRAW_W, DRAW_H, look.background())?
    };
    let (w, h) = (DRAW_W as usize, DRAW_H as usize);
    let scale = MAX_PICTURE as f64 / w.max(h) as f64;
    let (nw, nh) = if scale < 1.0 {
        (
            ((w as f64 * scale).round() as usize).max(1),
            ((h as f64 * scale).round() as usize).max(1),
        )
    } else {
        (w, h)
    };
    let small = crate::assistant::pictures::shrink_rgba(w, h, &rgba, nw, nh);
    let png = crate::shot::encode_png_small(nw, nh, &small).map_err(|e| e.to_string())?;
    Ok((png, nw, nh))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use crate::api::{self, Call, Ctx};
    use crate::state::AppState;
    use glam::DVec3;

    #[test]
    fn view_without_an_adapter_says_so() {
        // GIVEN a graphics system with no back end at all (as a computer
        // without graphics), WHEN a picture's renderer is asked for, THEN
        // the sentence comes back, not a panic.
        let Err(said) = Offscreen::with_backends(wgpu::Backends::empty()) else {
            panic!("an adapter with no back ends");
        };
        assert_eq!(said, tw(W::ViewNoAdapter));
        assert!(said.contains("overview and describe still work"), "{said}");
    }

    #[test]
    fn headless_view_camera_does_not_move_the_station_camera() {
        // GIVEN the demo station with the camera turned somewhere and a
        // target selected.
        let mut app = AppAutomation::new(AppState::demo());
        app.state.camera.orbit(0.4, -0.2);
        let mut ctx = Ctx {
            app: &mut app,
            settings: None,
        };
        api::run(&mut ctx, &Call::parse("select targets=Target_10").unwrap()).unwrap();
        let camera = app.state.camera;
        let selection = app.state.selection.clone();
        // WHEN a picture's camera is made from the top, fitted to the plate.
        let aspect = f64::from(DRAW_W) / f64::from(DRAW_H);
        let top = picture_camera(&app, "top", Some("Plate"), aspect).unwrap();
        // THEN it looks down at the plate …
        let plate = app.state.object_by_name("Plate").unwrap();
        let bounds = app.state.station.world_bounds(plate).unwrap();
        assert!((top.target - bounds.center().as_dvec3()).length() < 1e-6);
        assert!((top.back() - DVec3::Z).length() < 1e-9, "{:?}", top.back());
        // … while the station's camera and selection are as they were,
        // also after a whole picture (drawn or refused for want of an
        // adapter: either way nothing of the station moves).
        assert_eq!(app.state.camera, camera);
        assert_eq!(app.state.selection, selection);
        let r = view_result(&app, "top", Some("Plate"));
        assert_eq!(app.state.camera, camera);
        assert_eq!(app.state.selection, selection);
        let said = r.to_json()["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(
            said.starts_with("The 3D view (1024 × 640 px)") || said == tw(W::ViewNoAdapter),
            "{said}"
        );
        // "current" keeps the station's camera (its clip planes aside).
        let same = picture_camera(&app, "current", None, aspect).unwrap();
        assert_eq!(
            (same.target, same.yaw(), same.pitch()),
            (camera.target, camera.yaw(), camera.pitch())
        );
        assert_eq!(same.distance(), camera.distance());
    }

    #[test]
    fn a_side_that_is_not_one_is_refused_with_the_words() {
        assert_eq!(preset_of("current"), Ok(None));
        assert_eq!(preset_of(" ISO "), Ok(Some(ViewPreset::Iso)));
        assert_eq!(preset_of("left"), Ok(Some(ViewPreset::Left)));
        let Err(said) = preset_of("diagonal") else {
            panic!("diagonal is no side")
        };
        assert!(
            said.contains("diagonal") && said.contains("iso, top"),
            "{said}"
        );
        // The tool's result says it, with no picture.
        let app = AppAutomation::new(AppState::demo());
        let r = view_result(&app, "diagonal", None);
        assert!(r.is_error);
        assert_eq!(r.content.len(), 1);
    }

    #[test]
    fn the_sides_the_tool_lists_are_the_sides_taken_and_named() {
        // GIVEN the `view` tool's list of sides an AI client may send.
        let tools = crate::agent::tools();
        let tool = tools
            .iter()
            .find(|t| t["name"] == crate::agent::VIEW_TOOL)
            .unwrap();
        let mut listed: Vec<&str> = tool["inputSchema"]["properties"]["view"]["enum"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        // THEN every one is taken …
        for side in &listed {
            assert!(preset_of(side).is_ok(), "{side}");
        }
        // … and the refusal names exactly those, so a client that follows
        // it never sends a value the tool's own list forbids.
        let said = preset_of("diagonal").unwrap_err();
        let (_, words) = said.rsplit_once("give ").unwrap();
        let mut named: Vec<&str> = words
            .split([',', ' '])
            .filter(|w| !w.is_empty() && *w != "or")
            .collect();
        listed.sort_unstable();
        named.sort_unstable();
        assert_eq!(named, listed);
    }

    #[test]
    fn a_picture_of_an_opened_backup_holds_its_targets_and_paths() {
        use crate::look::Pen;
        // GIVEN the sample backup opened (no window: nothing of the
        // window's backup state exists).
        let dir = std::env::temp_dir().join(format!(
            "openstation_offscreen_backup_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let backup = dir.join("SampleCell");
        crate::imported::write_sample_backup(&backup).unwrap();
        let mut state = AppState::default();
        state.import_backup(&backup).unwrap();
        let app = AppAutomation::new(state);
        let pen = |f: &SceneFrame, p: Pen| {
            let p = u32::from(p as u8);
            f.lines.iter().filter(|v| v.pen == p).count()
        };
        // WHEN a picture's frame is built, and the station's part alone.
        let camera = app.state.camera;
        let look = ViewLook::of(&Settings::in_memory());
        let picture = picture_frame(&app, &camera, &look);
        let size = DVec2::new(f64::from(DRAW_W), f64::from(DRAW_H));
        let station = station_frame(&app.state, &camera, &StationView::default(), size);
        // THEN the picture adds the backup's work object frames, targets
        // and paths (a triad is three lines, two ends each) …
        assert!(
            pen(&picture, Pen::Target) >= pen(&station, Pen::Target) + 6,
            "{} targets' line ends",
            pen(&picture, Pen::Target)
        );
        assert!(pen(&picture, Pen::Frame) >= pen(&station, Pen::Frame) + 6);
        assert!(pen(&picture, Pen::Path) >= pen(&station, Pen::Path) + 2);
        // … after the station's own lines, which it keeps as they are.
        assert_eq!(picture.lines[..station.lines.len()], station.lines[..]);
        assert!(picture.reset_meshes);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_background_is_the_windows_gradient_row_by_row() {
        // Two-byte blends only: exact on every system.
        let g = Background {
            top: [58, 66, 80, 255],
            bottom: [16, 18, 22, 255],
        };
        let px = g.pixels(3, 4);
        assert_eq!(px.len(), 3 * 4 * 4);
        // Row 0 at t = 1/8, row 3 at t = 7/8, every pixel of a row alike.
        let row = |y: usize| &px[y * 12..y * 12 + 4];
        assert_eq!(row(0), [53, 60, 73, 255]);
        assert_eq!(row(3), [21, 24, 29, 255]);
        assert_eq!(&px[0..4], &px[8..12]);
        let flat = Background {
            top: [12, 12, 12, 255],
            bottom: [12, 12, 12, 255],
        };
        assert!(flat.pixels(5, 5).chunks(4).all(|p| p == [12, 12, 12, 255]));
        // The window's background for the default look.
        let look = ViewLook::of(&Settings::in_memory());
        let (top, bottom) = crate::ui::view_background(look.theme, look.gradient);
        assert_eq!(look.background(), Background { top, bottom });
        // Without the gradient: the window's clear colour, both ends.
        let (a, b) = crate::ui::view_background(Theme::Dark, false);
        assert_eq!((a, b), ([12, 12, 12, 255], [12, 12, 12, 255]));
    }
}
