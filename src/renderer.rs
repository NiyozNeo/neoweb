use std::collections::HashMap;
use std::f32::consts::TAU;
use std::sync::Arc;
use std::time::Duration;

use egui::{
    Align2, Color32, CornerRadius, FontId, Margin, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2,
};
use winit::dpi::PhysicalSize;
use winit::event::WindowEvent;
use winit::window::Window;

use crate::browser::{BrowserManager, OsrFrameData, Tab, TabId, WORKSPACES};
use crate::storage::SearchEngine;
use crate::updater::{CURRENT_VERSION, UpdateStatus};

const NEOWEB_LOGO_PNG: &[u8] = include_bytes!("../assets/neoweb_64.png");

pub fn url_bar_id() -> egui::Id {
    egui::Id::unique("browser_url_bar")
}

pub fn find_bar_id() -> egui::Id {
    egui::Id::unique("browser_find_bar")
}

pub fn palette_input_id() -> egui::Id {
    egui::Id::unique("browser_command_palette_input")
}

// ---------------------------------------------------------------------------
// NeoWeb Modern Dark Palette
// ---------------------------------------------------------------------------
const BG_TAB_STRIP: Color32 = Color32::from_rgb(14, 16, 22);
const BG_SIDEBAR: Color32 = Color32::from_rgb(16, 18, 25);
const BG_TOOLBAR: Color32 = Color32::from_rgb(24, 27, 36);
const BG_TAB_HOVER: Color32 = Color32::from_rgb(22, 25, 34);
const BG_OMNIBOX: Color32 = Color32::from_rgb(16, 18, 25);
const BG_OMNIBOX_HOVER: Color32 = Color32::from_rgb(19, 22, 30);
const BG_BUTTON_HOVER: Color32 = Color32::from_rgb(40, 45, 60);
const BG_BUTTON_ACTIVE: Color32 = Color32::from_rgb(52, 58, 77);
const BG_BOOKMARK_HOVER: Color32 = Color32::from_rgb(38, 43, 56);
const BG_POPUP: Color32 = Color32::from_rgb(22, 25, 34);
const BG_CLOSE_HOVER: Color32 = Color32::from_rgb(232, 17, 35);
const BG_CLOSE_ACTIVE: Color32 = Color32::from_rgb(196, 20, 36);
const BORDER_SUBTLE: Color32 = Color32::from_rgb(38, 43, 57);
const BORDER_OMNIBOX: Color32 = Color32::from_rgb(45, 51, 68);
const BORDER_TAB_DIVIDER: Color32 = Color32::from_rgb(35, 39, 51);
const ACCENT_BLUE: Color32 = Color32::from_rgb(86, 152, 255);
const ACCENT_BLUE_DIM: Color32 = Color32::from_rgb(56, 108, 196);
const SECURE_GREEN: Color32 = Color32::from_rgb(74, 212, 134);
const SHIELD_BG: Color32 = Color32::from_rgb(24, 48, 40);
const STAR_GOLD: Color32 = Color32::from_rgb(250, 204, 21);
const TEXT_PRIMARY: Color32 = Color32::from_rgb(236, 240, 248);
const TEXT_SECONDARY: Color32 = Color32::from_rgb(156, 165, 184);
const TEXT_MUTED: Color32 = Color32::from_rgb(88, 96, 114);
const BG_VIEWPORT_EMPTY: Color32 = Color32::from_rgb(15, 17, 24);

struct TabTexture {
    texture: wgpu::Texture,
    _view: wgpu::TextureView,
    texture_id: egui::TextureId,
    width: u32,
    height: u32,
}

/// Actions triggered by interacting with the `egui` browser chrome UI.
#[derive(Debug, Clone)]
pub enum UiAction {
    NewTab,
    NewTabUrl(String),
    CloseTab(usize),
    SwitchTab(usize),
    MoveTab(usize, usize),
    ToggleMuteTab(usize),
    Back,
    Forward,
    ReloadOrStop,
    Home,
    ToggleBookmark,
    ToggleAdblock,
    ToggleSplitView,
    ToggleVerticalTabs,
    ToggleBookmarksBar,
    SetSearchEngine(SearchEngine),
    ToggleHistory,
    ClearHistory,
    ToggleSettings,
    CheckForUpdates,
    DownloadUpdate,
    InstallUpdate,
    ToggleAutoCheckUpdates,
    SwitchWorkspace(usize),
    TogglePinTab(usize),
    ToggleDarkReader,
    ToggleCommandPalette,
    CaptureScreenshot,
    DismissToast,
    ZoomReset,
    Navigate(String),
    FindQueryChanged,
    FindNext,
    FindPrev,
    CloseFind,
    DismissDownload(u32),
    RevealDownload(String),
    CopyText(String),
    InspectAt(i32, i32),
    DismissContextMenu,
    OpenDevTools,
    FocusViewport,
    DragWindow,
    MinimizeWindow,
    ToggleMaximizeWindow,
    CloseWindow,
}

/// Per-frame layout and interaction metadata returned from [`Renderer::render`].
pub struct FrameOutput {
    pub viewport_rect: egui::Rect,
    pub split_viewport_rect: Option<egui::Rect>,
    pub pointer_in_viewport: bool,
    pub actions: Vec<UiAction>,
    pub repaint_after: Duration,
}

/// Owns the `wgpu` surface/device/queue, `egui` context/state/renderer, and per-tab OSR textures.
pub struct Renderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface_config: wgpu::SurfaceConfiguration,
    egui_ctx: egui::Context,
    egui_state: egui_winit::State,
    egui_renderer: egui_wgpu::Renderer,
    tab_textures: HashMap<TabId, TabTexture>,
    favicon_textures: HashMap<TabId, egui::TextureHandle>,
    logo_texture: Option<egui::TextureHandle>,
    dragging_tab: Option<usize>,
}

impl Renderer {
    /// Initializes `wgpu` and `egui` for the given `winit` window.
    pub fn new(window: Arc<Window>) -> Self {
        let size = window.inner_size();
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle(
            Box::new(Arc::clone(&window)),
        ));
        let surface = instance
            .create_surface(Arc::clone(&window))
            .expect("Failed to create wgpu surface");

        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .expect("Failed to find suitable GPU adapter");

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("neoweb_wgpu_device"),
            ..Default::default()
        }))
        .expect("Failed to request wgpu device");

        let caps = surface.get_capabilities(&adapter);
        let surface_format = caps
            .formats
            .iter()
            .copied()
            .find(|f| {
                matches!(
                    f,
                    wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm
                )
            })
            .unwrap_or(caps.formats[0]);

        let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Fifo) {
            wgpu::PresentMode::Fifo
        } else {
            caps.present_modes[0]
        };

        let mut surface_config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .expect("Surface is not supported by adapter");
        surface_config.format = surface_format;
        surface_config.present_mode = present_mode;
        surface.configure(&device, &surface_config);

        let egui_ctx = egui::Context::default();
        apply_browser_theme(&egui_ctx);

        let logo_texture = image::load_from_memory(NEOWEB_LOGO_PNG).ok().map(|img| {
            let rgba = img.to_rgba8();
            let (w, h) = rgba.dimensions();
            let color_image = egui::ColorImage::from_rgba_unmultiplied(
                [w as usize, h as usize],
                rgba.as_raw(),
            );
            egui_ctx.load_texture("neoweb_logo", color_image, egui::TextureOptions::LINEAR)
        });

        let max_texture_side = device.limits().max_texture_dimension_2d as usize;
        let egui_state = egui_winit::State::new(
            egui_ctx.clone(),
            egui::ViewportId::ROOT,
            window.as_ref(),
            Some(window.scale_factor() as f32),
            window.theme(),
            Some(max_texture_side),
        );

        let egui_renderer = egui_wgpu::Renderer::new(
            &device,
            surface_format,
            egui_wgpu::RendererOptions::default(),
        );

        Self {
            surface,
            device,
            queue,
            surface_config,
            egui_ctx,
            egui_state,
            egui_renderer,
            tab_textures: HashMap::new(),
            favicon_textures: HashMap::new(),
            logo_texture,
            dragging_tab: None,
        }
    }

    pub fn resize(&mut self, new_size: PhysicalSize<u32>) {
        if new_size.width == 0 || new_size.height == 0 {
            return;
        }
        self.surface_config.width = new_size.width;
        self.surface_config.height = new_size.height;
        self.surface.configure(&self.device, &self.surface_config);
    }

    pub fn handle_window_event(
        &mut self,
        window: &Window,
        event: &WindowEvent,
    ) -> egui_winit::EventResponse {
        self.egui_state.on_window_event(window, event)
    }

    pub fn unfocus_url_bar(&self) {
        self.egui_ctx.memory_mut(|mem| {
            mem.surrender_focus(url_bar_id());
            mem.surrender_focus(find_bar_id());
        });
    }

    pub fn set_clipboard_text(&mut self, text: String) {
        self.egui_state.set_clipboard_text(text);
    }

    pub fn remove_tab_texture(&mut self, tab_id: TabId) {
        if let Some(tex) = self.tab_textures.remove(&tab_id) {
            self.egui_renderer.free_texture(&tex.texture_id);
        }
        self.favicon_textures.remove(&tab_id);
    }

    fn sync_favicons(&mut self, manager: &mut BrowserManager) {
        for tab in &mut manager.tabs {
            if !tab.favicon_dirty {
                continue;
            }
            tab.favicon_dirty = false;
            if let Some((rgba, w, h)) = &tab.favicon_rgba {
                let color_image =
                    egui::ColorImage::from_rgba_unmultiplied([*w as usize, *h as usize], rgba);
                let handle = self.egui_ctx.load_texture(
                    format!("favicon_{}", tab.id.0),
                    color_image,
                    egui::TextureOptions::LINEAR,
                );
                self.favicon_textures.insert(tab.id, handle);
            } else {
                self.favicon_textures.remove(&tab.id);
            }
        }
    }

    fn upload_tab_frame(&mut self, tab: &Tab) {
        let Ok(mut fb) = tab.frame_buffer.lock() else {
            return;
        };
        if !fb.dirty {
            return;
        }

        let Some(frame) = fb.frame.as_ref() else {
            fb.dirty = false;
            return;
        };

        match frame {
            OsrFrameData::CpuBgra {
                pixels,
                width,
                height,
            } => {
                let w = *width;
                let h = *height;
                if w == 0 || h == 0 {
                    fb.dirty = false;
                    return;
                }

                let needs_recreate = self
                    .tab_textures
                    .get(&tab.id)
                    .is_none_or(|t| t.width != w || t.height != h);

                if needs_recreate {
                    let texture = self.device.create_texture(&wgpu::TextureDescriptor {
                        label: Some("neoweb_osr_tab_texture"),
                        size: wgpu::Extent3d {
                            width: w,
                            height: h,
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: wgpu::TextureFormat::Bgra8Unorm,
                        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                        view_formats: &[],
                    });
                    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

                    if let Some(existing) = self.tab_textures.get_mut(&tab.id) {
                        self.egui_renderer.update_egui_texture_from_wgpu_texture(
                            &self.device,
                            &view,
                            wgpu::FilterMode::Linear,
                            existing.texture_id,
                        );
                        existing.texture = texture;
                        existing._view = view;
                        existing.width = w;
                        existing.height = h;
                    } else {
                        let texture_id = self.egui_renderer.register_native_texture(
                            &self.device,
                            &view,
                            wgpu::FilterMode::Linear,
                        );
                        self.tab_textures.insert(
                            tab.id,
                            TabTexture {
                                texture,
                                _view: view,
                                texture_id,
                                width: w,
                                height: h,
                            },
                        );
                    }
                }

                if let Some(tab_tex) = self.tab_textures.get(&tab.id) {
                    self.queue.write_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: &tab_tex.texture,
                            mip_level: 0,
                            origin: wgpu::Origin3d::ZERO,
                            aspect: wgpu::TextureAspect::All,
                        },
                        pixels,
                        wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(4 * w),
                            rows_per_image: Some(h),
                        },
                        wgpu::Extent3d {
                            width: w,
                            height: h,
                            depth_or_array_layers: 1,
                        },
                    );
                }
            }
        }

        fb.dirty = false;
    }

    /// Renders NeoWeb chrome, active + split viewports, and overlays, then presents.
    pub fn render(&mut self, window: &Window, manager: &mut BrowserManager) -> FrameOutput {
        if self.surface_config.width == 0 || self.surface_config.height == 0 {
            return FrameOutput {
                viewport_rect: egui::Rect::NOTHING,
                split_viewport_rect: None,
                pointer_in_viewport: false,
                actions: Vec::new(),
                repaint_after: Duration::MAX,
            };
        }

        self.sync_favicons(manager);

        if let Some(active_tab) = manager.active_tab() {
            let tab_ptr: *const Tab = active_tab;
            unsafe {
                self.upload_tab_frame(&*tab_ptr);
            }
        }
        if let Some(split_tab) = manager.split_tab() {
            let tab_ptr: *const Tab = split_tab;
            unsafe {
                self.upload_tab_frame(&*tab_ptr);
            }
        }

        let active_texture = manager
            .active_tab()
            .and_then(|t| self.tab_textures.get(&t.id))
            .map(|tex| tex.texture_id);
        let split_texture = manager
            .split_tab()
            .and_then(|t| self.tab_textures.get(&t.id))
            .map(|tex| tex.texture_id);
        let has_split = manager.split_tab().is_some();

        let raw_input = self.egui_state.take_egui_input(window);
        let mut actions = Vec::new();
        let mut viewport_rect = egui::Rect::NOTHING;
        let mut split_viewport_rect: Option<Rect> = None;
        let mut pointer_in_viewport = false;
        let mut omnibox_rect = Rect::NOTHING;

        let any_loading = manager.tabs.iter().any(|t| t.is_loading);
        let is_maximized = window.is_maximized();
        let logo_id = self.logo_texture.as_ref().map(|t| t.id());
        let favicon_ids: HashMap<TabId, egui::TextureId> = self
            .favicon_textures
            .iter()
            .map(|(k, h)| (*k, h.id()))
            .collect();
        let mut dragging_tab = self.dragging_tab;

        let mut full_output = self.egui_ctx.run_ui(raw_input, |ui| {
            let time = ui.input(|i| i.time) as f32;
            if any_loading {
                ui.ctx().request_repaint_after(Duration::from_millis(16));
            }

            if !manager.is_fullscreen {
                if manager.settings.vertical_tabs {
                    // Vertical Sidebar Mode: slim top nav bar with window controls + left sidebar
                    omnibox_rect = render_nav_bar(
                        ui,
                        manager,
                        time,
                        true,
                        is_maximized,
                        &mut actions,
                    );
                    render_vertical_sidebar(
                        ui,
                        manager,
                        logo_id,
                        &favicon_ids,
                        &mut dragging_tab,
                        time,
                        &mut actions,
                    );
                } else {
                    // Classic Merged Top Tab Strip Mode
                    render_tab_strip(
                        ui,
                        manager,
                        logo_id,
                        &favicon_ids,
                        &mut dragging_tab,
                        is_maximized,
                        time,
                        &mut actions,
                    );
                    omnibox_rect = render_nav_bar(
                        ui,
                        manager,
                        time,
                        false,
                        is_maximized,
                        &mut actions,
                    );
                }

                if manager.settings.show_bookmarks_bar {
                    render_bookmarks_bar(ui, manager, &mut actions);
                }

                if !manager.downloads.is_empty() {
                    render_downloads_bar(ui, manager, &mut actions);
                }
            }

            // Central Web Viewport (Single or Split View with draggable divider)
            egui::CentralPanel::no_frame().show(ui, |ui| {
                let full_rect = ui.available_rect_before_wrap();

                if has_split && !manager.is_fullscreen {
                    let divider_w = 5.0;
                    let total_w = full_rect.width().max(200.0);
                    let left_w = ((total_w - divider_w) * manager.split_ratio)
                        .clamp(160.0, (total_w - divider_w - 160.0).max(160.0));
                    let left_rect = Rect::from_min_max(
                        full_rect.min,
                        Pos2::new(full_rect.min.x + left_w, full_rect.max.y),
                    );
                    let div_rect = Rect::from_min_max(
                        Pos2::new(left_rect.max.x, full_rect.min.y),
                        Pos2::new(left_rect.max.x + divider_w, full_rect.max.y),
                    );
                    let right_rect = Rect::from_min_max(
                        Pos2::new(div_rect.max.x, full_rect.min.y),
                        full_rect.max,
                    );

                    viewport_rect = left_rect;
                    split_viewport_rect = Some(right_rect);

                    // Paint primary (left) pane
                    if let Some(tex_id) = active_texture {
                        ui.painter().image(
                            tex_id,
                            left_rect,
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    } else {
                        paint_loading_rect(ui.painter(), left_rect, time, "Loading...");
                    }
                    // Subtle top active accent bar on left (focused) pane
                    ui.painter().line_segment(
                        [
                            Pos2::new(left_rect.min.x, left_rect.min.y + 1.0),
                            Pos2::new(left_rect.max.x, left_rect.min.y + 1.0),
                        ],
                        Stroke::new(2.0, ACCENT_BLUE),
                    );

                    // Paint secondary (right) pane
                    if let Some(tex_id) = split_texture {
                        ui.painter().image(
                            tex_id,
                            right_rect,
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    } else {
                        paint_loading_rect(ui.painter(), right_rect, time, "Loading split tab...");
                    }

                    // Interactive draggable divider
                    let div_resp = ui.interact(
                        div_rect,
                        egui::Id::unique("split_view_divider"),
                        Sense::drag(),
                    );
                    let div_color = if div_resp.dragged() || div_resp.hovered() {
                        ACCENT_BLUE
                    } else {
                        BORDER_SUBTLE
                    };
                    ui.painter().rect_filled(div_rect, 0.0, BG_TAB_STRIP);
                    ui.painter().line_segment(
                        [
                            Pos2::new(div_rect.center().x, div_rect.min.y),
                            Pos2::new(div_rect.center().x, div_rect.max.y),
                        ],
                        Stroke::new(1.0, div_color),
                    );
                    // Centered pill grip handle so Split View divider feels tactile & draggable
                    let grip_r = Rect::from_center_size(
                        div_rect.center(),
                        Vec2::new(3.0, if div_resp.hovered() || div_resp.dragged() { 44.0 } else { 28.0 }),
                    );
                    ui.painter().rect_filled(
                        grip_r,
                        CornerRadius::same(2),
                        if div_resp.hovered() || div_resp.dragged() {
                            ACCENT_BLUE
                        } else {
                            TEXT_MUTED
                        },
                    );
                    if div_resp.hovered() || div_resp.dragged() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                    }
                    if div_resp.dragged() {
                        let delta_x = div_resp.drag_delta().x;
                        manager.split_ratio =
                            (manager.split_ratio + delta_x / total_w).clamp(0.2, 0.8);
                    }

                    // Allocate full space so egui accounts for the central panel
                    let _ = ui.allocate_space(full_rect.size().max(Vec2::splat(1.0)));
                } else {
                    viewport_rect = full_rect;
                    if let Some(tex_id) = active_texture {
                        let (_id, rect) =
                            ui.allocate_space(viewport_rect.size().max(Vec2::splat(1.0)));
                        ui.painter().image(
                            tex_id,
                            rect,
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    } else {
                        render_empty_viewport(ui, manager, viewport_rect, time);
                    }
                }

                pointer_in_viewport = ui.input(|i| {
                    i.pointer
                        .hover_pos()
                        .is_some_and(|pos| viewport_rect.contains(pos))
                });
            });

            let full_content_rect = if let Some(sr) = split_viewport_rect {
                viewport_rect.union(sr)
            } else {
                viewport_rect
            };

            // Omnibox Autocomplete Dropdown
            if !manager.is_fullscreen && manager.url_bar_focused && omnibox_rect.is_positive() {
                render_autocomplete_dropdown(ui, manager, omnibox_rect, &mut actions);
            }

            // Floating Find-in-Page Overlay (`Ctrl+F`)
            if manager.find_open && full_content_rect.is_positive() {
                render_find_overlay(ui, manager, full_content_rect, &mut actions);
            } else {
                manager.find_bar_focused = false;
            }

            // History Drawer (`Ctrl+H`)
            if manager.history_open && full_content_rect.is_positive() {
                render_history_drawer(ui, manager, full_content_rect, &mut actions);
            }

            // Settings Drawer (`Ctrl+,`)
            if manager.settings_open && full_content_rect.is_positive() {
                render_settings_drawer(ui, manager, full_content_rect, &mut actions);
            }

            // Command Palette (`Ctrl+K`)
            if manager.command_palette_open && full_content_rect.is_positive() {
                render_command_palette(ui, manager, full_content_rect, &mut actions);
            } else {
                manager.palette_focused = false;
            }

            // Bottom-Left Link-Hover URL Preview Bubble
            if !manager.status_message.is_empty() && full_content_rect.is_positive() {
                render_status_bubble(ui, &manager.status_message, full_content_rect);
            }

            // Bottom-Right Toast Notification (Screenshot saved, Dark Reader, etc.)
            if let Some((msg, path, _)) = manager.toast.clone()
                && full_content_rect.is_positive()
            {
                render_toast(ui, &msg, path.as_deref(), full_content_rect, &mut actions);
            }

            // Custom Dark Right-Click Context Menu
            if let Some(menu) = manager.context_menu.clone()
                && viewport_rect.is_positive()
            {
                render_context_menu(ui, manager, &menu, viewport_rect, &mut actions);
            }
        });

        self.dragging_tab = dragging_tab;
        self.egui_state
            .handle_platform_output(window, full_output.platform_output);

        let has_overlay = manager.find_open
            || manager.command_palette_open
            || manager.context_menu.is_some()
            || manager.history_open
            || manager.settings_open
            || manager.url_bar_focused;
        let over_overlay = self.egui_ctx.is_pointer_over_egui() && has_overlay;
        if pointer_in_viewport && !over_overlay {
            window.set_cursor(manager.active_cursor());
        }

        let repaint_after = full_output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map_or(Duration::MAX, |out| out.repaint_delay);

        let paint_jobs = self
            .egui_ctx
            .tessellate(full_output.shapes, full_output.pixels_per_point);

        for (id, deltas) in full_output.textures_delta.set.drain() {
            for image_delta in deltas {
                self.egui_renderer
                    .update_texture(&self.device, &self.queue, id, &image_delta);
            }
        }

        let screen_descriptor = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [self.surface_config.width, self.surface_config.height],
            pixels_per_point: full_output.pixels_per_point,
        };

        let surface_texture = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(tex)
            | wgpu::CurrentSurfaceTexture::Suboptimal(tex) => tex,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                for id in full_output.textures_delta.free.drain() {
                    self.egui_renderer.free_texture(&id);
                }
                self.resize(window.inner_size());
                return FrameOutput {
                    viewport_rect,
                    split_viewport_rect,
                    pointer_in_viewport,
                    actions,
                    repaint_after: Duration::ZERO,
                };
            }
            wgpu::CurrentSurfaceTexture::Timeout => {
                for id in full_output.textures_delta.free.drain() {
                    self.egui_renderer.free_texture(&id);
                }
                return FrameOutput {
                    viewport_rect,
                    split_viewport_rect,
                    pointer_in_viewport,
                    actions,
                    repaint_after: Duration::ZERO,
                };
            }
            wgpu::CurrentSurfaceTexture::Occluded => {
                for id in full_output.textures_delta.free.drain() {
                    self.egui_renderer.free_texture(&id);
                }
                return FrameOutput {
                    viewport_rect,
                    split_viewport_rect,
                    pointer_in_viewport,
                    actions,
                    repaint_after: Duration::MAX,
                };
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                eprintln!("wgpu surface validation error while acquiring frame");
                for id in full_output.textures_delta.free.drain() {
                    self.egui_renderer.free_texture(&id);
                }
                return FrameOutput {
                    viewport_rect,
                    split_viewport_rect,
                    pointer_in_viewport,
                    actions,
                    repaint_after: Duration::MAX,
                };
            }
        };
        let surface_view = surface_texture
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("neoweb_render_encoder"),
            });

        let user_cmds = self.egui_renderer.update_buffers(
            &self.device,
            &self.queue,
            &mut encoder,
            &paint_jobs,
            &screen_descriptor,
        );

        {
            let render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("neoweb_egui_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &surface_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            let mut render_pass = render_pass.forget_lifetime();
            self.egui_renderer
                .render(&mut render_pass, &paint_jobs, &screen_descriptor);
        }

        self.queue.submit(
            user_cmds
                .into_iter()
                .chain(std::iter::once(encoder.finish())),
        );
        self.queue.present(surface_texture);

        for id in full_output.textures_delta.free.drain() {
            self.egui_renderer.free_texture(&id);
        }

        FrameOutput {
            viewport_rect,
            split_viewport_rect,
            pointer_in_viewport,
            actions,
            repaint_after,
        }
    }
}

// ---------------------------------------------------------------------------
// Theme Configuration
// ---------------------------------------------------------------------------

fn apply_browser_theme(ctx: &egui::Context) {
    // Load native Windows Segoe UI so tabs, omnibox, and drawers match Windows 11 typography.
    let mut fonts = egui::FontDefinitions::default();
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\segoeui.ttf") {
        fonts.font_data.insert(
            "segoe_ui".to_owned(),
            Arc::new(egui::FontData::from_owned(bytes)),
        );
        if let Some(family) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
            family.insert(0, "segoe_ui".to_owned());
        }
    }
    ctx.set_fonts(fonts);

    let mut style = (*ctx.global_style()).clone();
    style.visuals = egui::Visuals::dark();
    style.visuals.panel_fill = BG_TOOLBAR;
    style.visuals.window_fill = BG_POPUP;
    style.visuals.extreme_bg_color = BG_OMNIBOX;
    style.visuals.selection.bg_fill = ACCENT_BLUE_DIM;
    style.visuals.selection.stroke = Stroke::new(1.0, TEXT_PRIMARY);
    style.visuals.override_text_color = Some(TEXT_PRIMARY);
    style.visuals.widgets.noninteractive.bg_stroke = Stroke::NONE;
    style.visuals.widgets.inactive.bg_stroke = Stroke::NONE;
    style.visuals.widgets.hovered.bg_stroke = Stroke::NONE;
    style.visuals.widgets.active.bg_stroke = Stroke::NONE;
    style.visuals.popup_shadow = egui::epaint::Shadow {
        offset: [0, 6],
        blur: 16,
        spread: 0,
        color: Color32::from_black_alpha(150),
    };
    style.spacing.item_spacing = Vec2::new(4.0, 0.0);
    style.spacing.button_padding = Vec2::new(6.0, 4.0);
    style.interaction.tooltip_delay = 0.45;
    ctx.set_global_style(style);
}

// ---------------------------------------------------------------------------
// 1A. Classic Merged Top Tab Strip (with NeoWeb Brand Logo + Mute + Drag)
// ---------------------------------------------------------------------------

fn render_tab_strip(
    ui: &mut egui::Ui,
    manager: &BrowserManager,
    logo_id: Option<egui::TextureId>,
    favicon_ids: &HashMap<TabId, egui::TextureId>,
    dragging_tab: &mut Option<usize>,
    is_maximized: bool,
    time: f32,
    actions: &mut Vec<UiAction>,
) {
    let strip_height = 40.0;
    let tab_top_pad = 6.0;
    let tab_height = strip_height - tab_top_pad;
    let caption_btn_w = 46.0;
    let caption_total_w = caption_btn_w * 3.0;

    if !ui.input(|i| i.pointer.primary_down()) {
        *dragging_tab = None;
    }

    let tab_strip_frame = egui::Frame::new()
        .fill(BG_TAB_STRIP)
        .inner_margin(Margin {
            left: 8,
            right: 0,
            top: 0,
            bottom: 0,
        });

    egui::Panel::top("tab_bar")
        .exact_size(strip_height)
        .show_separator_line(false)
        .frame(tab_strip_frame)
        .show(ui, |ui| {
            let ws_tabs: Vec<(usize, &Tab)> = manager
                .tabs
                .iter()
                .enumerate()
                .filter(|(_, t)| t.workspace_id == manager.active_workspace)
                .collect();
            let pinned_count = ws_tabs.iter().filter(|(_, t)| t.pinned).count();
            let unpinned_count = ws_tabs.len().saturating_sub(pinned_count).max(1) as f32;
            let pinned_w = 40.0;
            let left_brand_w = 34.0;
            let workspace_pills_w = 132.0;
            let new_tab_space = 38.0;
            let min_drag_space = 44.0;
            let avail_for_tabs = (ui.available_width()
                - left_brand_w
                - workspace_pills_w
                - (pinned_count as f32) * (pinned_w + 2.0)
                - caption_total_w
                - new_tab_space
                - min_drag_space)
                .max(100.0);
            let tab_width = ((avail_for_tabs - (unpinned_count - 1.0) * 2.0) / unpinned_count)
                .clamp(84.0, 224.0);

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;

                // NeoWeb logo mark on top-left (click toggles vertical sidebar!)
                let (brand_slot, brand_resp) =
                    ui.allocate_exact_size(Vec2::new(28.0, strip_height), Sense::click());
                let brand_c = Pos2::new(
                    brand_slot.center().x,
                    brand_slot.min.y + tab_top_pad + tab_height * 0.5,
                );
                if brand_resp.hovered() {
                    ui.painter()
                        .circle_filled(brand_c, 13.0, BG_BUTTON_HOVER);
                }
                if let Some(lid) = logo_id {
                    let lr = Rect::from_center_size(brand_c, Vec2::splat(20.0));
                    ui.painter().image(
                        lid,
                        lr,
                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );
                }
                if brand_resp
                    .on_hover_text("NeoWeb — Toggle Vertical Sidebar (Ctrl+B)")
                    .clicked()
                {
                    actions.push(UiAction::ToggleVerticalTabs);
                }
                ui.add_space(4.0);

                // Compact Workspace Switcher Pills (Personal / Work / Dev)
                for (ws_idx, (ws_name, rgb)) in WORKSPACES.iter().enumerate() {
                    let is_ws = ws_idx == manager.active_workspace;
                    let accent = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
                    let w = if is_ws { 66.0 } else { 24.0 };
                    let (ws_slot, ws_resp) =
                        ui.allocate_exact_size(Vec2::new(w, strip_height), Sense::click());
                    let pill_r = Rect::from_center_size(
                        Pos2::new(
                            ws_slot.center().x,
                            ws_slot.min.y + tab_top_pad + tab_height * 0.5,
                        ),
                        Vec2::new(w - 2.0, 22.0),
                    );
                    let pill_bg = if is_ws {
                        BG_TOOLBAR
                    } else if ws_resp.hovered() {
                        BG_BUTTON_HOVER
                    } else {
                        Color32::from_rgb(20, 23, 32)
                    };
                    ui.painter()
                        .rect_filled(pill_r, CornerRadius::same(11), pill_bg);
                    if is_ws {
                        ui.painter().rect_stroke(
                            pill_r,
                            CornerRadius::same(11),
                            Stroke::new(1.0, accent.gamma_multiply(0.6)),
                            StrokeKind::Inside,
                        );
                        ui.painter().circle_filled(
                            Pos2::new(pill_r.min.x + 10.0, pill_r.center().y),
                            3.5,
                            accent,
                        );
                        ui.painter().text(
                            Pos2::new(pill_r.min.x + 18.0, pill_r.center().y),
                            Align2::LEFT_CENTER,
                            *ws_name,
                            FontId::proportional(11.0),
                            TEXT_PRIMARY,
                        );
                    } else {
                        ui.painter().circle_filled(pill_r.center(), 4.0, accent);
                    }
                    if ws_resp
                        .on_hover_text(format!("{ws_name} Workspace (Ctrl+Alt+{})", ws_idx + 1))
                        .clicked()
                    {
                        actions.push(UiAction::SwitchWorkspace(ws_idx));
                    }
                }
                ui.add_space(6.0);

                let active_index = manager.active_index;
                let split_id = manager.split_tab_id;
                let pointer_pos = ui.input(|i| i.pointer.hover_pos());

                for (pos, &(idx, tab)) in ws_tabs.iter().enumerate() {
                    let is_active = idx == active_index;
                    let is_split = split_id == Some(tab.id) && !is_active;
                    let next_is_active = ws_tabs
                        .get(pos + 1)
                        .is_some_and(|(next_idx, _)| *next_idx == active_index);

                    if tab.pinned {
                        let (slot_rect, resp) = ui.allocate_exact_size(
                            Vec2::new(pinned_w, strip_height),
                            Sense::click(),
                        );
                        let rect = Rect::from_min_max(
                            Pos2::new(slot_rect.min.x, slot_rect.min.y + tab_top_pad),
                            slot_rect.max,
                        );
                        let painter = ui.painter();
                        if is_active {
                            painter.rect_filled(
                                rect,
                                CornerRadius { nw: 9, ne: 9, sw: 0, se: 0 },
                                BG_TOOLBAR,
                            );
                        } else if resp.hovered() {
                            let hr = Rect::from_min_max(
                                Pos2::new(rect.min.x, rect.min.y + 2.0),
                                Pos2::new(rect.max.x, rect.max.y - 3.0),
                            );
                            painter.rect_filled(hr, CornerRadius::same(8), BG_TAB_HOVER);
                        }
                        let icon_c = rect.center();
                        if tab.is_loading {
                            draw_spinner(painter, icon_c, 6.0, time, ACCENT_BLUE);
                        } else if let Some(&tex_id) = favicon_ids.get(&tab.id) {
                            painter.image(
                                tex_id,
                                Rect::from_center_size(icon_c, Vec2::splat(16.0)),
                                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                Color32::WHITE,
                            );
                        } else {
                            draw_site_badge(painter, icon_c, &tab.url, is_active);
                        }
                        // Tiny blue pin indicator dot at top-right
                        painter.circle_filled(
                            Pos2::new(rect.max.x - 6.0, rect.min.y + 6.0),
                            2.2,
                            ACCENT_BLUE,
                        );
                        let resp = resp.on_hover_text(format!(
                            "{} (Pinned — Right-click to unpin)",
                            tab.title
                        ));
                            if resp.clicked() {
                            actions.push(UiAction::SwitchTab(idx));
                        } else if resp.secondary_clicked() {
                            actions.push(UiAction::TogglePinTab(idx));
                        } else if resp.middle_clicked() {
                            actions.push(UiAction::CloseTab(idx));
                        }
                        continue;
                    }

                    let (slot_rect, resp) = ui.allocate_exact_size(
                        Vec2::new(tab_width, strip_height),
                        Sense::click_and_drag(),
                    );
                    let rect = Rect::from_min_max(
                        Pos2::new(slot_rect.min.x, slot_rect.min.y + tab_top_pad),
                        slot_rect.max,
                    );

                    if resp.drag_started_by(egui::PointerButton::Primary) {
                        *dragging_tab = Some(idx);
                        actions.push(UiAction::SwitchTab(idx));
                    }
                    if let Some(drag_idx) = *dragging_tab
                        && drag_idx != idx
                        && pointer_pos.is_some_and(|p| slot_rect.contains(p))
                    {
                        actions.push(UiAction::MoveTab(drag_idx, idx));
                        *dragging_tab = Some(idx);
                    }

                    let close_center = Pos2::new(rect.max.x - 16.0, rect.center().y);
                    let close_rect = Rect::from_center_size(close_center, Vec2::splat(18.0));
                    let mute_center = Pos2::new(rect.max.x - 34.0, rect.center().y);
                    let mute_rect = Rect::from_center_size(mute_center, Vec2::splat(18.0));
                    let close_hovered = pointer_pos.is_some_and(|p| close_rect.contains(p));
                    let mute_hovered =
                        tab.is_muted && pointer_pos.is_some_and(|p| mute_rect.contains(p));
                    let tab_hovered = resp.hovered();

                    let painter = ui.painter();
                    if is_active {
                        let radius = CornerRadius {
                            nw: 10,
                            ne: 10,
                            sw: 0,
                            se: 0,
                        };
                        painter.rect_filled(rect, radius, BG_TOOLBAR);
                        // Concave bottom-corner flares connecting active tab smoothly into toolbar
                        let flare = 6.0;
                        let bl = Pos2::new(rect.min.x, rect.max.y);
                        painter.add(egui::Shape::convex_polygon(
                            vec![
                                bl,
                                Pos2::new(bl.x - flare, bl.y),
                                Pos2::new(bl.x - flare * 0.35, bl.y - flare * 0.2),
                                Pos2::new(bl.x, bl.y - flare),
                            ],
                            BG_TOOLBAR,
                            Stroke::NONE,
                        ));
                        let br = Pos2::new(rect.max.x, rect.max.y);
                        painter.add(egui::Shape::convex_polygon(
                            vec![
                                br,
                                Pos2::new(br.x, br.y - flare),
                                Pos2::new(br.x + flare * 0.35, br.y - flare * 0.2),
                                Pos2::new(br.x + flare, br.y),
                            ],
                            BG_TOOLBAR,
                            Stroke::NONE,
                        ));
                        painter.line_segment(
                            [
                                Pos2::new(rect.min.x + 10.0, rect.min.y + 0.5),
                                Pos2::new(rect.max.x - 10.0, rect.min.y + 0.5),
                            ],
                            Stroke::new(1.0, Color32::from_rgb(55, 62, 82)),
                        );
                    } else if is_split {
                        let hover_rect = Rect::from_min_max(
                            Pos2::new(rect.min.x, rect.min.y + 2.0),
                            Pos2::new(rect.max.x, rect.max.y - 3.0),
                        );
                        painter.rect_filled(hover_rect, CornerRadius::same(8), BG_TAB_HOVER);
                        painter.rect_stroke(
                            hover_rect,
                            CornerRadius::same(8),
                            Stroke::new(1.0, ACCENT_BLUE_DIM),
                            StrokeKind::Inside,
                        );
                    } else if tab_hovered {
                        let hover_rect = Rect::from_min_max(
                            Pos2::new(rect.min.x, rect.min.y + 2.0),
                            Pos2::new(rect.max.x, rect.max.y - 4.0),
                        );
                        painter.rect_filled(hover_rect, CornerRadius::same(8), BG_TAB_HOVER);
                    }

                    if !is_active && !next_is_active && idx + 1 < manager.tabs.len() && !tab_hovered
                    {
                        painter.line_segment(
                            [
                                Pos2::new(rect.max.x + 1.0, rect.min.y + 9.0),
                                Pos2::new(rect.max.x + 1.0, rect.max.y - 9.0),
                            ],
                            Stroke::new(1.0, BORDER_TAB_DIVIDER),
                        );
                    }

                    // Spinner, real favicon, or colored monogram
                    let badge_center = Pos2::new(rect.min.x + 16.0, rect.center().y);
                    if tab.is_loading {
                        draw_spinner(painter, badge_center, 6.0, time, ACCENT_BLUE);
                    } else if let Some(&tex_id) = favicon_ids.get(&tab.id) {
                        let icon_rect = Rect::from_center_size(badge_center, Vec2::splat(15.0));
                        painter.image(
                            tex_id,
                            icon_rect,
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    } else {
                        draw_site_badge(painter, badge_center, &tab.url, is_active);
                    }

                    let text_left = rect.min.x + 30.0;
                    let text_right = if tab.is_muted {
                        mute_rect.min.x - 4.0
                    } else {
                        close_rect.min.x - 6.0
                    };
                    let max_chars = ((text_right - text_left) / 6.8).floor().max(4.0) as usize;
                    let title = truncate_title(&tab.title, max_chars);
                    let title_color = if is_active {
                        TEXT_PRIMARY
                    } else if tab_hovered {
                        Color32::from_rgb(205, 212, 226)
                    } else {
                        TEXT_SECONDARY
                    };
                    painter.text(
                        Pos2::new(text_left, rect.center().y),
                        Align2::LEFT_CENTER,
                        title,
                        FontId::proportional(12.5),
                        title_color,
                    );

                    // Muted speaker badge (clickable to unmute)
                    if tab.is_muted {
                        if mute_hovered {
                            painter.circle_filled(mute_center, 8.5, BG_BUTTON_HOVER);
                        }
                        draw_icon(
                            painter,
                            IconKind::Muted,
                            mute_center,
                            4.8,
                            Color32::from_rgb(248, 113, 113),
                        );
                    }

                    if is_active || tab_hovered {
                        if close_hovered {
                            painter.circle_filled(close_center, 9.0, BG_BUTTON_HOVER);
                        }
                        let x_color = if close_hovered {
                            TEXT_PRIMARY
                        } else if is_active {
                            TEXT_SECONDARY
                        } else {
                            TEXT_MUTED
                        };
                        draw_icon(painter, IconKind::Close, close_center, 4.0, x_color);
                    }

                    if dragging_tab.is_none() {
                        let tip = if tab.url.is_empty() || tab.url.starts_with("file://") {
                            tab.title.clone()
                        } else {
                            format!("{}\n{}", tab.title, tab.url)
                        };
                        resp.clone().on_hover_text(tip);
                    }

                    if resp.clicked() {
                        let click_pos = ui.input(|i| i.pointer.interact_pos());
                        if click_pos.is_some_and(|p| close_rect.contains(p)) {
                            actions.push(UiAction::CloseTab(idx));
                        } else if tab.is_muted && click_pos.is_some_and(|p| mute_rect.contains(p))
                        {
                            actions.push(UiAction::ToggleMuteTab(idx));
                        } else {
                            actions.push(UiAction::SwitchTab(idx));
                        }
                    } else if resp.secondary_clicked() {
                        actions.push(UiAction::TogglePinTab(idx));
                    } else if resp.middle_clicked() {
                        actions.push(UiAction::CloseTab(idx));
                    }
                }

                ui.add_space(4.0);

                // Circular '+' New Tab button
                let (plus_slot, plus_resp) =
                    ui.allocate_exact_size(Vec2::new(28.0, strip_height), Sense::click());
                let plus_center = Pos2::new(
                    plus_slot.center().x,
                    plus_slot.min.y + tab_top_pad + tab_height * 0.5,
                );
                if plus_resp.is_pointer_button_down_on() {
                    ui.painter()
                        .circle_filled(plus_center, 13.0, BG_BUTTON_ACTIVE);
                } else if plus_resp.hovered() {
                    ui.painter()
                        .circle_filled(plus_center, 13.0, BG_BUTTON_HOVER);
                }
                let plus_color = if plus_resp.hovered() {
                    TEXT_PRIMARY
                } else {
                    TEXT_SECONDARY
                };
                draw_icon(ui.painter(), IconKind::Plus, plus_center, 5.5, plus_color);
                if plus_resp.on_hover_text("New Tab (Ctrl+T)").clicked() {
                    actions.push(UiAction::NewTab);
                }

                // Draggable empty titlebar spacer
                let drag_w = (ui.available_width() - caption_total_w).max(0.0);
                if drag_w > 0.0 {
                    let (_drag_rect, drag_resp) = ui.allocate_exact_size(
                        Vec2::new(drag_w, strip_height),
                        Sense::click_and_drag(),
                    );
                    if drag_resp.double_clicked() {
                        actions.push(UiAction::ToggleMaximizeWindow);
                    } else if drag_resp.drag_started_by(egui::PointerButton::Primary) {
                        actions.push(UiAction::DragWindow);
                    }
                }

                // Flush Windows-style caption controls
                render_caption_controls(ui, is_maximized, caption_btn_w, strip_height, actions);
            });
        });
}

// ---------------------------------------------------------------------------
// 1B. Arc / Zen-Style Collapsible Vertical Sidebar
// ---------------------------------------------------------------------------

fn render_vertical_sidebar(
    ui: &mut egui::Ui,
    manager: &BrowserManager,
    logo_id: Option<egui::TextureId>,
    favicon_ids: &HashMap<TabId, egui::TextureId>,
    dragging_tab: &mut Option<usize>,
    time: f32,
    actions: &mut Vec<UiAction>,
) {
    if !ui.input(|i| i.pointer.primary_down()) {
        *dragging_tab = None;
    }

    let sidebar_frame = egui::Frame::new()
        .fill(BG_SIDEBAR)
        .inner_margin(Margin::symmetric(8, 10));

    let resp = egui::Panel::left("vertical_sidebar")
        .exact_size(220.0)
        .show_separator_line(false)
        .frame(sidebar_frame)
        .show(ui, |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;

                // NeoWeb Brand Header (draggable window titlebar area in sidebar mode)
                ui.horizontal(|ui| {
                    let drag_w = (ui.available_width() - 28.0).max(80.0);
                    let (hdr_r, hdr_resp) =
                        ui.allocate_exact_size(Vec2::new(drag_w, 26.0), Sense::click_and_drag());
                    if let Some(lid) = logo_id {
                        let lr = Rect::from_center_size(
                            Pos2::new(hdr_r.min.x + 11.0, hdr_r.center().y),
                            Vec2::splat(20.0),
                        );
                        ui.painter().image(
                            lid,
                            lr,
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                    ui.painter().text(
                        Pos2::new(hdr_r.min.x + 28.0, hdr_r.center().y),
                        Align2::LEFT_CENTER,
                        "NeoWeb",
                        FontId::proportional(14.5),
                        TEXT_PRIMARY,
                    );
                    if hdr_resp.double_clicked() {
                        actions.push(UiAction::ToggleMaximizeWindow);
                    } else if hdr_resp.drag_started_by(egui::PointerButton::Primary) {
                        actions.push(UiAction::DragWindow);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if small_circle_icon(ui, IconKind::Sidebar, "Switch to Top Tabs (Ctrl+B)")
                            .clicked()
                        {
                            actions.push(UiAction::ToggleVerticalTabs);
                        }
                    });
                });

                ui.add_space(6.0);

                // Workspace Switcher Bar (Personal / Work / Dev)
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let pill_w = (ui.available_width() - 8.0) / (WORKSPACES.len() as f32);
                    for (ws_idx, (ws_name, rgb)) in WORKSPACES.iter().enumerate() {
                        let is_ws = ws_idx == manager.active_workspace;
                        let accent = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
                        let (r, resp) =
                            ui.allocate_exact_size(Vec2::new(pill_w, 24.0), Sense::click());
                        let bg = if is_ws {
                            BG_BUTTON_HOVER
                        } else if resp.hovered() {
                            BG_TAB_HOVER
                        } else {
                            BG_OMNIBOX
                        };
                        ui.painter().rect_filled(r, CornerRadius::same(7), bg);
                        if is_ws {
                            ui.painter().rect_stroke(
                                r,
                                CornerRadius::same(7),
                                Stroke::new(1.0, accent.gamma_multiply(0.7)),
                                StrokeKind::Inside,
                            );
                        }
                        ui.painter().circle_filled(
                            Pos2::new(r.min.x + 8.0, r.center().y),
                            3.0,
                            accent,
                        );
                        ui.painter().text(
                            Pos2::new(r.min.x + 15.0, r.center().y),
                            Align2::LEFT_CENTER,
                            *ws_name,
                            FontId::proportional(10.5),
                            if is_ws { TEXT_PRIMARY } else { TEXT_SECONDARY },
                        );
                        if resp
                            .on_hover_text(format!("{ws_name} Workspace (Ctrl+Alt+{})", ws_idx + 1))
                            .clicked()
                        {
                            actions.push(UiAction::SwitchWorkspace(ws_idx));
                        }
                    }
                });

                ui.add_space(6.0);

                // "+ New Tab" full-width pill button
                let (new_rect, new_resp) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::click());
                let new_bg = if new_resp.hovered() {
                    BG_BUTTON_HOVER
                } else {
                    BG_TOOLBAR
                };
                ui.painter()
                    .rect_filled(new_rect, CornerRadius::same(8), new_bg);
                draw_icon(
                    ui.painter(),
                    IconKind::Plus,
                    Pos2::new(new_rect.min.x + 16.0, new_rect.center().y),
                    5.0,
                    ACCENT_BLUE,
                );
                ui.painter().text(
                    Pos2::new(new_rect.min.x + 30.0, new_rect.center().y),
                    Align2::LEFT_CENTER,
                    "New Tab",
                    FontId::proportional(12.5),
                    TEXT_PRIMARY,
                );
                if new_resp.clicked() {
                    actions.push(UiAction::NewTab);
                }

                ui.add_space(6.0);

                // Scrollable vertical tab list
                let list_h = (ui.available_height() - 40.0).max(80.0);
                let pointer_pos = ui.input(|i| i.pointer.hover_pos());
                let active_index = manager.active_index;
                let split_id = manager.split_tab_id;

                egui::ScrollArea::vertical()
                    .max_height(list_h)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        for (idx, tab) in manager.tabs.iter().enumerate() {
                            if tab.workspace_id != manager.active_workspace {
                                continue;
                            }
                            let is_active = idx == active_index;
                            let is_split = split_id == Some(tab.id) && !is_active;
                            let (rect, resp) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width(), 32.0),
                                Sense::click_and_drag(),
                            );

                            if resp.drag_started_by(egui::PointerButton::Primary) {
                                *dragging_tab = Some(idx);
                                actions.push(UiAction::SwitchTab(idx));
                            }
                            if let Some(drag_idx) = *dragging_tab
                                && drag_idx != idx
                                && pointer_pos.is_some_and(|p| rect.contains(p))
                            {
                                actions.push(UiAction::MoveTab(drag_idx, idx));
                                *dragging_tab = Some(idx);
                            }

                            let close_c = Pos2::new(rect.max.x - 14.0, rect.center().y);
                            let close_rect = Rect::from_center_size(close_c, Vec2::splat(18.0));
                            let close_hov = pointer_pos.is_some_and(|p| close_rect.contains(p));

                            let painter = ui.painter();
                            if is_active {
                                painter.rect_filled(rect, CornerRadius::same(8), BG_BUTTON_HOVER);
                            } else if is_split {
                                painter.rect_filled(rect, CornerRadius::same(8), BG_TOOLBAR);
                                painter.rect_stroke(
                                    rect,
                                    CornerRadius::same(8),
                                    Stroke::new(1.0, ACCENT_BLUE_DIM),
                                    StrokeKind::Inside,
                                );
                            } else if resp.hovered() {
                                painter.rect_filled(rect, CornerRadius::same(8), BG_TAB_HOVER);
                            }

                            let badge_c = Pos2::new(rect.min.x + 15.0, rect.center().y);
                            if tab.is_loading {
                                draw_spinner(painter, badge_c, 6.0, time, ACCENT_BLUE);
                            } else if let Some(&tex_id) = favicon_ids.get(&tab.id) {
                                painter.image(
                                    tex_id,
                                    Rect::from_center_size(badge_c, Vec2::splat(15.0)),
                                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                    Color32::WHITE,
                                );
                            } else {
                                draw_site_badge(painter, badge_c, &tab.url, is_active);
                            }

                            painter.text(
                                Pos2::new(rect.min.x + 29.0, rect.center().y),
                                Align2::LEFT_CENTER,
                                truncate_title(&tab.title, 20),
                                FontId::proportional(12.5),
                                if is_active {
                                    TEXT_PRIMARY
                                } else {
                                    TEXT_SECONDARY
                                },
                            );

                            if is_active || resp.hovered() {
                                if close_hov {
                                    painter.circle_filled(close_c, 8.5, BG_BUTTON_ACTIVE);
                                }
                                draw_icon(
                                    painter,
                                    IconKind::Close,
                                    close_c,
                                    3.8,
                                    if close_hov {
                                        TEXT_PRIMARY
                                    } else {
                                        TEXT_SECONDARY
                                    },
                                );
                            }

                            if tab.pinned {
                                painter.circle_filled(
                                    Pos2::new(rect.min.x + 5.0, rect.min.y + 6.0),
                                    2.5,
                                    ACCENT_BLUE,
                                );
                            }

                            if resp.clicked() {
                                if ui.input(|i| {
                                    i.pointer
                                        .interact_pos()
                                        .is_some_and(|p| close_rect.contains(p))
                                }) {
                                    actions.push(UiAction::CloseTab(idx));
                                } else {
                                    actions.push(UiAction::SwitchTab(idx));
                                }
                            } else if resp.secondary_clicked() {
                                actions.push(UiAction::TogglePinTab(idx));
                            } else if resp.middle_clicked() {
                                actions.push(UiAction::CloseTab(idx));
                            }
                        }
                    });

                // Bottom footer buttons (History + Settings)
                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    ui.horizontal(|ui| {
                        if icon_button(ui, IconKind::History, true, "History (Ctrl+H)").clicked() {
                            actions.push(UiAction::ToggleHistory);
                        }
                        if icon_button(ui, IconKind::Settings, true, "Settings (Ctrl+,)").clicked()
                        {
                            actions.push(UiAction::ToggleSettings);
                        }
                    });
                });
            });
        });

    let r = resp.response.rect;
    ui.painter().line_segment(
        [
            Pos2::new(r.max.x - 0.5, r.min.y),
            Pos2::new(r.max.x - 0.5, r.max.y),
        ],
        Stroke::new(1.0, BORDER_SUBTLE),
    );
}

fn render_caption_controls(
    ui: &mut egui::Ui,
    is_maximized: bool,
    caption_btn_w: f32,
    height: f32,
    actions: &mut Vec<UiAction>,
) {
    ui.spacing_mut().item_spacing.x = 0.0;
    if caption_button(ui, CaptionKind::Minimize, caption_btn_w, height).clicked() {
        actions.push(UiAction::MinimizeWindow);
    }
    let max_kind = if is_maximized {
        CaptionKind::Restore
    } else {
        CaptionKind::Maximize
    };
    if caption_button(ui, max_kind, caption_btn_w, height).clicked() {
        actions.push(UiAction::ToggleMaximizeWindow);
    }
    if caption_button(ui, CaptionKind::Close, caption_btn_w, height).clicked() {
        actions.push(UiAction::CloseWindow);
    }
}

#[derive(Clone, Copy)]
enum CaptionKind {
    Minimize,
    Maximize,
    Restore,
    Close,
}

fn caption_button(ui: &mut egui::Ui, kind: CaptionKind, width: f32, height: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    let is_close = matches!(kind, CaptionKind::Close);

    if resp.is_pointer_button_down_on() {
        let fill = if is_close {
            BG_CLOSE_ACTIVE
        } else {
            BG_BUTTON_ACTIVE
        };
        ui.painter().rect_filled(rect, 0.0, fill);
    } else if resp.hovered() {
        let fill = if is_close {
            BG_CLOSE_HOVER
        } else {
            BG_BUTTON_HOVER
        };
        ui.painter().rect_filled(rect, 0.0, fill);
    }

    let color = if resp.hovered() {
        Color32::WHITE
    } else {
        TEXT_SECONDARY
    };
    let c = rect.center();
    let stroke = Stroke::new(1.2, color);
    let painter = ui.painter();

    match kind {
        CaptionKind::Minimize => {
            painter.line_segment(
                [Pos2::new(c.x - 5.0, c.y + 0.5), Pos2::new(c.x + 5.0, c.y + 0.5)],
                stroke,
            );
        }
        CaptionKind::Maximize => {
            let sq = Rect::from_center_size(c, Vec2::splat(9.5));
            painter.rect_stroke(sq, 1.0, stroke, StrokeKind::Inside);
        }
        CaptionKind::Restore => {
            let front = Rect::from_center_size(Pos2::new(c.x - 1.2, c.y + 1.2), Vec2::splat(8.0));
            painter.rect_stroke(front, 1.0, stroke, StrokeKind::Inside);
            let bx0 = front.min.x + 2.2;
            let by0 = front.min.y - 2.2;
            let bx1 = front.max.x + 2.2;
            let by1 = front.max.y - 2.2;
            painter.line_segment([Pos2::new(bx0, by0), Pos2::new(bx1, by0)], stroke);
            painter.line_segment([Pos2::new(bx1, by0), Pos2::new(bx1, by1)], stroke);
        }
        CaptionKind::Close => {
            let r = 4.8;
            painter.line_segment(
                [Pos2::new(c.x - r, c.y - r), Pos2::new(c.x + r, c.y + r)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(c.x + r, c.y - r), Pos2::new(c.x - r, c.y + r)],
                stroke,
            );
        }
    }

    let tip = match kind {
        CaptionKind::Minimize => "Minimize",
        CaptionKind::Maximize => "Maximize",
        CaptionKind::Restore => "Restore",
        CaptionKind::Close => "Close",
    };
    resp.on_hover_text(tip)
}

// ---------------------------------------------------------------------------
// 2. Navigation Toolbar + Pill Omnibox + Split / Shield / History / Settings
// ---------------------------------------------------------------------------

fn render_nav_bar(
    ui: &mut egui::Ui,
    manager: &mut BrowserManager,
    time: f32,
    include_window_controls: bool,
    is_maximized: bool,
    actions: &mut Vec<UiAction>,
) -> Rect {
    let is_loading = manager.active_tab().is_some_and(|t| t.is_loading);
    let mut omnibox_rect = Rect::NOTHING;
    let bar_h = 44.0;

    let nav_frame = egui::Frame::new()
        .fill(BG_TOOLBAR)
        .inner_margin(Margin {
            left: 10,
            right: if include_window_controls { 0 } else { 10 },
            top: if include_window_controls { 0 } else { 6 },
            bottom: if include_window_controls { 0 } else { 6 },
        });

    let panel_resp = egui::Panel::top("nav_bar")
        .exact_size(bar_h)
        .show_separator_line(false)
        .frame(nav_frame)
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;

                let can_back = manager.active_tab().is_some_and(|t| t.can_go_back);
                let can_forward = manager.active_tab().is_some_and(|t| t.can_go_forward);

                if icon_button(ui, IconKind::Back, can_back, "Back").clicked() {
                    actions.push(UiAction::Back);
                }
                if icon_button(ui, IconKind::Forward, can_forward, "Forward").clicked() {
                    actions.push(UiAction::Forward);
                }
                let reload_icon = if is_loading {
                    IconKind::Stop
                } else {
                    IconKind::Reload
                };
                let reload_tip = if is_loading {
                    "Stop loading"
                } else {
                    "Reload (Ctrl+R)"
                };
                if icon_button(ui, reload_icon, true, reload_tip).clicked() {
                    actions.push(UiAction::ReloadOrStop);
                }
                if icon_button(ui, IconKind::Home, true, "NeoWeb Home").clicked() {
                    actions.push(UiAction::Home);
                }

                ui.add_space(6.0);

                let adblock_on = manager.is_adblock_enabled();
                let blocked_count = manager.blocked_ads();
                let update_status = manager.updater.status();
                let update_pill_w = match &update_status {
                    UpdateStatus::Available(_) => 104.0,
                    UpdateStatus::Downloading { .. } => 108.0,
                    UpdateStatus::Verifying { .. } => 96.0,
                    UpdateStatus::ReadyToInstall { .. } => 126.0,
                    _ => 0.0,
                };
                let shield_w = if adblock_on && blocked_count > 0 {
                    52.0
                } else {
                    28.0
                };
                let caption_w = if include_window_controls {
                    46.0 * 3.0 + 64.0
                } else {
                    0.0
                };
                // Split + Shield + History + Settings + optional Update pill
                let right_toolbar_width = shield_w + 104.0 + caption_w + update_pill_w;
                let omnibox_width = (ui.available_width() - right_toolbar_width).max(160.0);
                let omnibox_height = 32.0;
                let is_bookmarked = manager.is_active_bookmarked();
                let is_https = manager
                    .url_input
                    .trim()
                    .to_ascii_lowercase()
                    .starts_with("https://");
                let zoom_pct = manager.active_zoom_percent();

                let focused_now =
                    manager.url_bar_focused || ui.ctx().memory(|m| m.has_focus(url_bar_id()));
                let pill_fill = if focused_now {
                    BG_OMNIBOX
                } else {
                    BG_OMNIBOX_HOVER
                };
                let pill_stroke = if focused_now {
                    Stroke::new(1.5, ACCENT_BLUE)
                } else {
                    Stroke::new(1.0, BORDER_OMNIBOX)
                };

                let pill_resp = egui::Frame::new()
                    .fill(pill_fill)
                    .stroke(pill_stroke)
                    .corner_radius(CornerRadius::same(16))
                    .inner_margin(Margin {
                        left: 11,
                        right: 6,
                        top: 0,
                        bottom: 0,
                    })
                    .show(ui, |ui| {
                        ui.set_width(omnibox_width - 17.0);
                        ui.set_height(omnibox_height - 2.0);
                        ui.horizontal_centered(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;

                            let (sec_rect, sec_resp) =
                                ui.allocate_exact_size(Vec2::new(16.0, 20.0), Sense::hover());
                            if is_https {
                                draw_icon(
                                    ui.painter(),
                                    IconKind::Lock,
                                    sec_rect.center(),
                                    5.5,
                                    SECURE_GREEN,
                                );
                                sec_resp.on_hover_text("Connection is secure (HTTPS)");
                            } else {
                                draw_icon(
                                    ui.painter(),
                                    IconKind::Globe,
                                    sec_rect.center(),
                                    6.0,
                                    TEXT_MUTED,
                                );
                                sec_resp.on_hover_text("Address or search");
                            }

                            let zoom_pill_w = if zoom_pct != 100 { 46.0 } else { 0.0 };
                            let inline_buttons_w = 28.0 + zoom_pill_w;
                            let edit_w = (ui.available_width() - inline_buttons_w).max(60.0);

                            let hint = format!(
                                "Search with {} or enter web address",
                                manager.settings.search_engine.label()
                            );
                            let mut url_output = egui::TextEdit::singleline(&mut manager.url_input)
                                .id(url_bar_id())
                                .frame(egui::Frame::NONE)
                                .font(FontId::proportional(13.5))
                                .text_color(TEXT_PRIMARY)
                                .desired_width(edit_w)
                                .hint_text(hint)
                                .show(ui);

                            if manager.focus_url_bar_requested || url_output.response.gained_focus()
                            {
                                if manager.focus_url_bar_requested {
                                    url_output.response.request_focus();
                                    manager.focus_url_bar_requested = false;
                                }
                                let len = manager.url_input.chars().count();
                                url_output.state.cursor.set_char_range(Some(
                                    egui::text::CCursorRange::two(
                                        egui::text::CCursor::new(0),
                                        egui::text::CCursor::new(len),
                                    ),
                                ));
                                url_output.state.store(ui.ctx(), url_bar_id());
                            }

                            let has_focus = url_output.response.has_focus();
                            if has_focus != focused_now {
                                ui.ctx().request_repaint();
                            }
                            manager.url_bar_focused = has_focus;
                            if has_focus {
                                manager.viewport_focused = false;
                            }

                            if url_output.response.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter))
                            {
                                actions.push(UiAction::Navigate(manager.url_input.clone()));
                                actions.push(UiAction::FocusViewport);
                            }

                            if zoom_pct != 100 {
                                let (z_rect, z_resp) =
                                    ui.allocate_exact_size(Vec2::new(40.0, 20.0), Sense::click());
                                let z_bg = if z_resp.hovered() {
                                    BG_BUTTON_ACTIVE
                                } else {
                                    BG_BUTTON_HOVER
                                };
                                ui.painter()
                                    .rect_filled(z_rect, CornerRadius::same(10), z_bg);
                                ui.painter().text(
                                    z_rect.center(),
                                    Align2::CENTER_CENTER,
                                    format!("{zoom_pct}%"),
                                    FontId::proportional(11.0),
                                    TEXT_PRIMARY,
                                );
                                if z_resp.on_hover_text("Reset zoom (Ctrl+0)").clicked() {
                                    actions.push(UiAction::ZoomReset);
                                }
                            }

                            let (star_rect, star_resp) =
                                ui.allocate_exact_size(Vec2::new(22.0, 22.0), Sense::click());
                            if star_resp.hovered() {
                                ui.painter()
                                    .circle_filled(star_rect.center(), 10.5, BG_BUTTON_HOVER);
                            }
                            let (star_kind, star_color) = if is_bookmarked {
                                (IconKind::StarFilled, STAR_GOLD)
                            } else if star_resp.hovered() {
                                (IconKind::Star, TEXT_PRIMARY)
                            } else {
                                (IconKind::Star, TEXT_SECONDARY)
                            };
                            draw_icon(ui.painter(), star_kind, star_rect.center(), 5.8, star_color);
                            if star_resp
                                .on_hover_text(if is_bookmarked {
                                    "Remove bookmark"
                                } else {
                                    "Bookmark this tab"
                                })
                                .clicked()
                            {
                                actions.push(UiAction::ToggleBookmark);
                            }
                        });
                    });
                omnibox_rect = pill_resp.response.rect;

                ui.add_space(4.0);

                // Split View toggle button
                let split_active = manager.split_tab().is_some();
                if toggle_icon_button(
                    ui,
                    IconKind::SplitView,
                    split_active,
                    "Split View (Ctrl+\\)",
                )
                .clicked()
                {
                    actions.push(UiAction::ToggleSplitView);
                }

                // Ad & Tracker Shield button
                let (sh_rect, sh_resp) =
                    ui.allocate_exact_size(Vec2::new(shield_w, 26.0), Sense::click());
                if adblock_on && blocked_count > 0 {
                    let fill = if sh_resp.hovered() {
                        Color32::from_rgb(32, 64, 52)
                    } else {
                        SHIELD_BG
                    };
                    ui.painter()
                        .rect_filled(sh_rect, CornerRadius::same(13), fill);
                    let icon_c = Pos2::new(sh_rect.min.x + 14.0, sh_rect.center().y);
                    draw_icon(ui.painter(), IconKind::Shield, icon_c, 5.5, SECURE_GREEN);
                    let count_str = if blocked_count > 99 {
                        String::from("99+")
                    } else {
                        blocked_count.to_string()
                    };
                    ui.painter().text(
                        Pos2::new(sh_rect.min.x + 25.0, sh_rect.center().y),
                        Align2::LEFT_CENTER,
                        count_str,
                        FontId::proportional(11.0),
                        SECURE_GREEN,
                    );
                } else {
                    if sh_resp.hovered() {
                        ui.painter()
                            .circle_filled(sh_rect.center(), 13.0, BG_BUTTON_HOVER);
                    }
                    let color = if adblock_on { SECURE_GREEN } else { TEXT_MUTED };
                    draw_icon(ui.painter(), IconKind::Shield, sh_rect.center(), 5.8, color);
                }
                let sh_tip = if adblock_on {
                    format!("NeoWeb Shield: ON ({blocked_count} blocked)")
                } else {
                    String::from("NeoWeb Shield: OFF (click to enable)")
                };
                if sh_resp.on_hover_text(sh_tip).clicked() {
                    actions.push(UiAction::ToggleAdblock);
                }

                if toggle_icon_button(ui, IconKind::History, manager.history_open, "History (Ctrl+H)")
                    .clicked()
                {
                    actions.push(UiAction::ToggleHistory);
                }

                if toggle_icon_button(
                    ui,
                    IconKind::Settings,
                    manager.settings_open,
                    "Settings (Ctrl+,)",
                )
                .clicked()
                {
                    actions.push(UiAction::ToggleSettings);
                }

                // Live Auto-Updater Pill (visible when an update is available, downloading, or ready)
                match &update_status {
                    UpdateStatus::Available(rel) => {
                        let (r, resp) =
                            ui.allocate_exact_size(Vec2::new(98.0, 24.0), Sense::click());
                        let bg = if resp.hovered() {
                            ACCENT_BLUE
                        } else {
                            ACCENT_BLUE_DIM
                        };
                        ui.painter().rect_filled(r, CornerRadius::same(12), bg);
                        ui.painter().text(
                            r.center(),
                            Align2::CENTER_CENTER,
                            format!("Update v{}", rel.version),
                            FontId::proportional(11.5),
                            Color32::WHITE,
                        );
                        if resp
                            .on_hover_text(format!(
                                "NeoWeb v{} is available ({}). Click to download.",
                                rel.version,
                                rel.effective_size_label()
                            ))
                            .clicked()
                        {
                            actions.push(UiAction::DownloadUpdate);
                        }
                    }
                    UpdateStatus::Downloading {
                        version,
                        downloaded,
                        total,
                    } => {
                        let pct = if *total > 0 {
                            ((*downloaded as f64 / *total as f64) * 100.0).min(100.0) as u32
                        } else {
                            0
                        };
                        let (r, resp) =
                            ui.allocate_exact_size(Vec2::new(102.0, 24.0), Sense::click());
                        ui.painter()
                            .rect_filled(r, CornerRadius::same(12), BG_OMNIBOX);
                        if *total > 0 {
                            let frac = (*downloaded as f32 / *total as f32).clamp(0.0, 1.0);
                            let fill_r = Rect::from_min_max(
                                r.min,
                                Pos2::new(r.min.x + r.width() * frac, r.max.y),
                            );
                            ui.painter().rect_filled(
                                fill_r,
                                CornerRadius::same(12),
                                Color32::from_rgb(38, 76, 146),
                            );
                        }
                        ui.painter().rect_stroke(
                            r,
                            CornerRadius::same(12),
                            Stroke::new(1.0, ACCENT_BLUE_DIM),
                            StrokeKind::Inside,
                        );
                        ui.painter().text(
                            r.center(),
                            Align2::CENTER_CENTER,
                            format!("Updating {pct}%"),
                            FontId::proportional(11.0),
                            TEXT_PRIMARY,
                        );
                        if resp
                            .on_hover_text(format!("Downloading NeoWeb v{version}..."))
                            .clicked()
                        {
                            actions.push(UiAction::ToggleSettings);
                        }
                    }
                    UpdateStatus::Verifying { version } => {
                        let (r, resp) =
                            ui.allocate_exact_size(Vec2::new(90.0, 24.0), Sense::hover());
                        ui.painter()
                            .rect_filled(r, CornerRadius::same(12), BG_OMNIBOX);
                        ui.painter().text(
                            r.center(),
                            Align2::CENTER_CENTER,
                            "Verifying...",
                            FontId::proportional(11.0),
                            ACCENT_BLUE,
                        );
                        resp.on_hover_text(format!("Verifying SHA-256 for NeoWeb v{version}"));
                    }
                    UpdateStatus::ReadyToInstall { version, .. } => {
                        let (r, resp) =
                            ui.allocate_exact_size(Vec2::new(120.0, 24.0), Sense::click());
                        let bg = if resp.hovered() {
                            Color32::from_rgb(52, 196, 118)
                        } else {
                            Color32::from_rgb(32, 152, 92)
                        };
                        ui.painter().rect_filled(r, CornerRadius::same(12), bg);
                        ui.painter().text(
                            r.center(),
                            Align2::CENTER_CENTER,
                            "Restart to Update",
                            FontId::proportional(11.5),
                            Color32::WHITE,
                        );
                        if resp
                            .on_hover_text(format!(
                                "NeoWeb v{version} is verified and ready. Click to restart & install."
                            ))
                            .clicked()
                        {
                            actions.push(UiAction::InstallUpdate);
                        }
                    }
                    _ => {}
                }

                if include_window_controls {
                    let drag_w = (ui.available_width() - 46.0 * 3.0).max(0.0);
                    if drag_w > 0.0 {
                        let (_, drag_resp) = ui.allocate_exact_size(
                            Vec2::new(drag_w, bar_h),
                            Sense::click_and_drag(),
                        );
                        if drag_resp.double_clicked() {
                            actions.push(UiAction::ToggleMaximizeWindow);
                        } else if drag_resp.drag_started_by(egui::PointerButton::Primary) {
                            actions.push(UiAction::DragWindow);
                        }
                    }
                    render_caption_controls(ui, is_maximized, 46.0, bar_h, actions);
                }
            });
        });

    if is_loading {
        let rect = panel_resp.response.rect;
        let bar_h = 2.0;
        let y = rect.max.y - bar_h * 0.5;
        let width = rect.width();
        let seg_w = (width * 0.28).max(120.0);
        let phase = (time * 1.15) % 1.0;
        let x0 = rect.min.x - seg_w + phase * (width + seg_w);
        let x1 = (x0 + seg_w).min(rect.max.x);
        let x0 = x0.max(rect.min.x);
        if x1 > x0 {
            ui.painter().line_segment(
                [Pos2::new(x0, y), Pos2::new(x1, y)],
                Stroke::new(bar_h, ACCENT_BLUE),
            );
        }
    }

    omnibox_rect
}

// ---------------------------------------------------------------------------
// 3. Omnibox Autocomplete Dropdown
// ---------------------------------------------------------------------------

fn render_autocomplete_dropdown(
    ui: &mut egui::Ui,
    manager: &BrowserManager,
    omnibox_rect: Rect,
    actions: &mut Vec<UiAction>,
) {
    let suggestions = manager.autocomplete_suggestions(&manager.url_input);
    if suggestions.is_empty() {
        return;
    }

    let anchor = Pos2::new(omnibox_rect.min.x, omnibox_rect.max.y + 4.0);
    let width = omnibox_rect.width().max(260.0);

    egui::Area::new(egui::Id::unique("omnibox_autocomplete"))
        .order(egui::Order::Foreground)
        .fixed_pos(anchor)
        .show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(BG_POPUP)
                .stroke(Stroke::new(1.0, BORDER_OMNIBOX))
                .corner_radius(CornerRadius::same(12))
                .shadow(egui::epaint::Shadow {
                    offset: [0, 8],
                    blur: 20,
                    spread: 0,
                    color: Color32::from_black_alpha(170),
                })
                .inner_margin(Margin::symmetric(6, 6))
                .show(ui, |ui| {
                    ui.set_width(width - 12.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        for item in &suggestions {
                            let (rect, resp) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width(), 30.0),
                                Sense::click(),
                            );
                            if resp.hovered() {
                                ui.painter().rect_filled(
                                    rect,
                                    CornerRadius::same(7),
                                    BG_BUTTON_HOVER,
                                );
                            }
                            let icon_c = Pos2::new(rect.min.x + 14.0, rect.center().y);
                            if item.is_bookmark {
                                draw_icon(
                                    ui.painter(),
                                    IconKind::StarFilled,
                                    icon_c,
                                    5.0,
                                    STAR_GOLD,
                                );
                            } else {
                                draw_icon(
                                    ui.painter(),
                                    IconKind::Globe,
                                    icon_c,
                                    5.2,
                                    TEXT_MUTED,
                                );
                            }
                            let title_str = truncate_title(&item.title, 34);
                            ui.painter().text(
                                Pos2::new(rect.min.x + 28.0, rect.center().y),
                                Align2::LEFT_CENTER,
                                &title_str,
                                FontId::proportional(12.5),
                                TEXT_PRIMARY,
                            );
                            ui.painter().text(
                                Pos2::new(rect.max.x - 10.0, rect.center().y),
                                Align2::RIGHT_CENTER,
                                truncate_title(&item.url, 42),
                                FontId::proportional(11.5),
                                TEXT_MUTED,
                            );
                            if resp.clicked() {
                                actions.push(UiAction::Navigate(item.url.clone()));
                                actions.push(UiAction::FocusViewport);
                            }
                        }
                    });
                });
        });
}

// ---------------------------------------------------------------------------
// 4. Bookmarks Bar & Downloads Shelf
// ---------------------------------------------------------------------------

fn render_bookmarks_bar(
    ui: &mut egui::Ui,
    manager: &BrowserManager,
    actions: &mut Vec<UiAction>,
) {
    let bm_frame = egui::Frame::new()
        .fill(BG_TOOLBAR)
        .inner_margin(Margin {
            left: 12,
            right: 12,
            top: 2,
            bottom: 4,
        });

    let panel_resp = egui::Panel::top("bookmarks_bar")
        .exact_size(28.0)
        .show_separator_line(false)
        .frame(bm_frame)
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;

                for bm in &manager.bookmarks {
                    let label = truncate_title(&bm.title, 18);
                    let font = FontId::proportional(12.0);
                    let galley = ui
                        .painter()
                        .layout_no_wrap(label.clone(), font, TEXT_SECONDARY);
                    let pill_w = galley.size().x + 26.0;
                    let (rect, resp) =
                        ui.allocate_exact_size(Vec2::new(pill_w, 22.0), Sense::click());

                    if resp.is_pointer_button_down_on() {
                        ui.painter()
                            .rect_filled(rect, CornerRadius::same(11), BG_BUTTON_ACTIVE);
                    } else if resp.hovered() {
                        ui.painter()
                            .rect_filled(rect, CornerRadius::same(11), BG_BOOKMARK_HOVER);
                    }

                    let dot_center = Pos2::new(rect.min.x + 11.0, rect.center().y);
                    ui.painter()
                        .circle_filled(dot_center, 3.5, domain_accent_color(&bm.url));

                    let text_color = if resp.hovered() {
                        TEXT_PRIMARY
                    } else {
                        TEXT_SECONDARY
                    };
                    ui.painter().text(
                        Pos2::new(rect.min.x + 20.0, rect.center().y),
                        Align2::LEFT_CENTER,
                        label,
                        FontId::proportional(12.0),
                        text_color,
                    );

                    if resp.on_hover_text(&bm.url).clicked() {
                        actions.push(UiAction::Navigate(bm.url.clone()));
                        actions.push(UiAction::FocusViewport);
                    }
                }
            });
        });

    let rect = panel_resp.response.rect;
    ui.painter().line_segment(
        [
            Pos2::new(rect.min.x, rect.max.y - 0.5),
            Pos2::new(rect.max.x, rect.max.y - 0.5),
        ],
        Stroke::new(1.0, BORDER_SUBTLE),
    );
}

fn render_downloads_bar(
    ui: &mut egui::Ui,
    manager: &BrowserManager,
    actions: &mut Vec<UiAction>,
) {
    let dl_frame = egui::Frame::new()
        .fill(BG_TOOLBAR)
        .stroke(Stroke::new(1.0, BORDER_SUBTLE))
        .inner_margin(Margin {
            left: 10,
            right: 10,
            top: 5,
            bottom: 5,
        });

    egui::Panel::bottom("downloads_bar")
        .exact_size(38.0)
        .show_separator_line(false)
        .frame(dl_frame)
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                for dl in &manager.downloads {
                    egui::Frame::new()
                        .fill(BG_OMNIBOX)
                        .stroke(Stroke::new(1.0, BORDER_OMNIBOX))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::symmetric(10, 4))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let status = if dl.is_complete {
                                    String::from("Done")
                                } else if dl.is_canceled {
                                    String::from("Canceled")
                                } else if dl.percent >= 0 {
                                    format!("{}%", dl.percent)
                                } else {
                                    format!("{} KB", dl.received_bytes / 1024)
                                };
                                let label =
                                    format!("{}  ({})", truncate_title(&dl.filename, 22), status);
                                let resp = ui
                                    .add(
                                        egui::Button::new(
                                            egui::RichText::new(label)
                                                .size(12.0)
                                                .color(if dl.is_complete {
                                                    SECURE_GREEN
                                                } else {
                                                    TEXT_PRIMARY
                                                }),
                                        )
                                        .frame(false),
                                    )
                                    .on_hover_text(&dl.full_path);
                                if resp.clicked() && !dl.full_path.is_empty() {
                                    actions.push(UiAction::RevealDownload(dl.full_path.clone()));
                                }
                                let (x_rect, x_resp) =
                                    ui.allocate_exact_size(Vec2::splat(16.0), Sense::click());
                                if x_resp.hovered() {
                                    ui.painter()
                                        .circle_filled(x_rect.center(), 8.0, BG_BUTTON_HOVER);
                                }
                                draw_icon(
                                    ui.painter(),
                                    IconKind::Close,
                                    x_rect.center(),
                                    3.6,
                                    TEXT_SECONDARY,
                                );
                                if x_resp.clicked() {
                                    actions.push(UiAction::DismissDownload(dl.id));
                                }
                            });
                        });
                }
            });
        });
}

// ---------------------------------------------------------------------------
// 5. Overlays: Find Bar, History Drawer, Settings Drawer, Context Menu
// ---------------------------------------------------------------------------

fn render_find_overlay(
    ui: &mut egui::Ui,
    manager: &mut BrowserManager,
    viewport_rect: Rect,
    actions: &mut Vec<UiAction>,
) {
    let bar_w = 320.0;
    let anchor = Pos2::new(
        (viewport_rect.max.x - bar_w - 18.0).max(viewport_rect.min.x + 8.0),
        viewport_rect.min.y + 10.0,
    );

    egui::Area::new(egui::Id::unique("find_overlay_area"))
        .order(egui::Order::Foreground)
        .fixed_pos(anchor)
        .show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(BG_POPUP)
                .stroke(Stroke::new(1.0, BORDER_OMNIBOX))
                .corner_radius(CornerRadius::same(12))
                .shadow(egui::epaint::Shadow {
                    offset: [0, 6],
                    blur: 16,
                    spread: 0,
                    color: Color32::from_black_alpha(150),
                })
                .inner_margin(Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.set_width(bar_w - 20.0);
                    ui.horizontal_centered(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;

                        let edit_resp = egui::TextEdit::singleline(&mut manager.find_query)
                            .id(find_bar_id())
                            .frame(egui::Frame::NONE)
                            .font(FontId::proportional(13.0))
                            .text_color(TEXT_PRIMARY)
                            .desired_width(156.0)
                            .hint_text("Find in page...")
                            .show(ui);

                        if manager.focus_find_requested {
                            edit_resp.response.request_focus();
                            manager.focus_find_requested = false;
                        }

                        manager.find_bar_focused = edit_resp.response.has_focus();
                        if manager.find_bar_focused {
                            manager.viewport_focused = false;
                        }

                        if edit_resp.response.changed() {
                            actions.push(UiAction::FindQueryChanged);
                        }
                        if edit_resp.response.lost_focus()
                            && ui.input(|i| i.key_pressed(egui::Key::Enter))
                        {
                            let shift = ui.input(|i| i.modifiers.shift);
                            actions.push(if shift {
                                UiAction::FindPrev
                            } else {
                                UiAction::FindNext
                            });
                            edit_resp.response.request_focus();
                        }

                        let (active_ord, count) = manager
                            .active_tab()
                            .map(|t| (t.find_active_ordinal, t.find_count))
                            .unwrap_or((0, 0));
                        let counter_text = if manager.find_query.is_empty() {
                            String::new()
                        } else {
                            format!("{active_ord}/{count}")
                        };
                        ui.label(
                            egui::RichText::new(counter_text)
                                .size(11.5)
                                .color(if count == 0 && !manager.find_query.is_empty() {
                                    Color32::from_rgb(248, 113, 113)
                                } else {
                                    TEXT_SECONDARY
                                }),
                        );

                        if small_circle_icon(ui, IconKind::ChevronUp, "Previous match").clicked() {
                            actions.push(UiAction::FindPrev);
                        }
                        if small_circle_icon(ui, IconKind::ChevronDown, "Next match").clicked() {
                            actions.push(UiAction::FindNext);
                        }
                        if small_circle_icon(ui, IconKind::Close, "Close (Esc)").clicked() {
                            actions.push(UiAction::CloseFind);
                        }
                    });
                });
        });
}

fn render_history_drawer(
    ui: &mut egui::Ui,
    manager: &mut BrowserManager,
    viewport_rect: Rect,
    actions: &mut Vec<UiAction>,
) {
    let drawer_w = 340.0;
    let drawer_h = (viewport_rect.height() - 28.0).clamp(240.0, 520.0);
    let anchor = Pos2::new(
        (viewport_rect.max.x - drawer_w - 14.0).max(viewport_rect.min.x + 8.0),
        viewport_rect.min.y + 10.0,
    );

    egui::Area::new(egui::Id::unique("history_drawer"))
        .order(egui::Order::Foreground)
        .fixed_pos(anchor)
        .show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(BG_POPUP)
                .stroke(Stroke::new(1.0, BORDER_OMNIBOX))
                .corner_radius(CornerRadius::same(14))
                .shadow(egui::epaint::Shadow {
                    offset: [0, 8],
                    blur: 24,
                    spread: 0,
                    color: Color32::from_black_alpha(180),
                })
                .inner_margin(Margin::same(14))
                .show(ui, |ui| {
                    ui.set_width(drawer_w - 28.0);
                    ui.set_min_height(drawer_h - 28.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new("History")
                                    .size(15.0)
                                    .strong()
                                    .color(TEXT_PRIMARY),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if small_circle_icon(ui, IconKind::Close, "Close (Esc)").clicked() {
                                    actions.push(UiAction::ToggleHistory);
                                }
                                if ui
                                    .add(
                                        egui::Button::new(
                                            egui::RichText::new("Clear")
                                                .size(11.5)
                                                .color(Color32::from_rgb(248, 113, 113)),
                                        )
                                        .frame(false),
                                    )
                                    .clicked()
                                {
                                    actions.push(UiAction::ClearHistory);
                                }
                            });
                        });

                        egui::Frame::new()
                            .fill(BG_OMNIBOX)
                            .stroke(Stroke::new(1.0, BORDER_OMNIBOX))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(8, 5))
                            .show(ui, |ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut manager.history_filter)
                                        .frame(egui::Frame::NONE)
                                        .desired_width(ui.available_width())
                                        .hint_text("Search history..."),
                                );
                            });

                        let q = manager.history_filter.trim().to_ascii_lowercase();
                        let mut items: Vec<_> = manager
                            .history
                            .iter()
                            .filter(|h| {
                                q.is_empty()
                                    || h.title.to_ascii_lowercase().contains(&q)
                                    || h.url.to_ascii_lowercase().contains(&q)
                            })
                            .cloned()
                            .collect();
                        items.sort_by_key(|h| std::cmp::Reverse(h.last_visited));

                        egui::ScrollArea::vertical()
                            .max_height(drawer_h - 110.0)
                            .show(ui, |ui| {
                                if items.is_empty() {
                                    ui.add_space(20.0);
                                    ui.label(
                                        egui::RichText::new("No browsing history yet.")
                                            .size(12.5)
                                            .color(TEXT_MUTED),
                                    );
                                } else {
                                    ui.spacing_mut().item_spacing.y = 3.0;
                                    for h in items.iter().take(60) {
                                        let (rect, resp) = ui.allocate_exact_size(
                                            Vec2::new(ui.available_width(), 38.0),
                                            Sense::click(),
                                        );
                                        if resp.hovered() {
                                            ui.painter().rect_filled(
                                                rect,
                                                CornerRadius::same(8),
                                                BG_BUTTON_HOVER,
                                            );
                                        }
                                        ui.painter().text(
                                            Pos2::new(rect.min.x + 8.0, rect.min.y + 12.0),
                                            Align2::LEFT_CENTER,
                                            truncate_title(&h.title, 34),
                                            FontId::proportional(12.5),
                                            TEXT_PRIMARY,
                                        );
                                        ui.painter().text(
                                            Pos2::new(rect.min.x + 8.0, rect.min.y + 27.0),
                                            Align2::LEFT_CENTER,
                                            truncate_title(&h.url, 40),
                                            FontId::proportional(11.0),
                                            TEXT_MUTED,
                                        );
                                        if resp.clicked() {
                                            actions.push(UiAction::Navigate(h.url.clone()));
                                            actions.push(UiAction::FocusViewport);
                                        }
                                    }
                                }
                            });
                    });
                });
        });
}

fn render_settings_drawer(
    ui: &mut egui::Ui,
    manager: &BrowserManager,
    viewport_rect: Rect,
    actions: &mut Vec<UiAction>,
) {
    let drawer_w = 320.0;
    let anchor = Pos2::new(
        (viewport_rect.max.x - drawer_w - 14.0).max(viewport_rect.min.x + 8.0),
        viewport_rect.min.y + 10.0,
    );

    egui::Area::new(egui::Id::unique("settings_drawer"))
        .order(egui::Order::Foreground)
        .fixed_pos(anchor)
        .show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(BG_POPUP)
                .stroke(Stroke::new(1.0, BORDER_OMNIBOX))
                .corner_radius(CornerRadius::same(14))
                .shadow(egui::epaint::Shadow {
                    offset: [0, 8],
                    blur: 24,
                    spread: 0,
                    color: Color32::from_black_alpha(180),
                })
                .inner_margin(Margin::same(14))
                .show(ui, |ui| {
                    ui.set_width(drawer_w - 28.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 10.0;

                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new("NeoWeb Settings")
                                    .size(15.0)
                                    .strong()
                                    .color(TEXT_PRIMARY),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if small_circle_icon(ui, IconKind::Close, "Close (Esc)").clicked() {
                                    actions.push(UiAction::ToggleSettings);
                                }
                            });
                        });

                        menu_divider(ui);

                        // Search Engine Selector
                        ui.label(
                            egui::RichText::new("Search Engine")
                                .size(12.0)
                                .color(TEXT_SECONDARY),
                        );
                        ui.horizontal(|ui| {
                            for engine in SearchEngine::ALL {
                                let selected = manager.settings.search_engine == engine;
                                let (r, resp) =
                                    ui.allocate_exact_size(Vec2::new(90.0, 26.0), Sense::click());
                                let bg = if selected {
                                    ACCENT_BLUE_DIM
                                } else if resp.hovered() {
                                    BG_BUTTON_HOVER
                                } else {
                                    BG_OMNIBOX
                                };
                                ui.painter().rect_filled(r, CornerRadius::same(7), bg);
                                ui.painter().text(
                                    r.center(),
                                    Align2::CENTER_CENTER,
                                    engine.label().split(' ').next().unwrap_or(engine.label()),
                                    FontId::proportional(12.0),
                                    if selected { Color32::WHITE } else { TEXT_SECONDARY },
                                );
                                if resp.clicked() {
                                    actions.push(UiAction::SetSearchEngine(engine));
                                }
                            }
                        });

                        menu_divider(ui);

                        if settings_toggle_row(
                            ui,
                            "Vertical Sidebar Tabs",
                            manager.settings.vertical_tabs,
                        ) {
                            actions.push(UiAction::ToggleVerticalTabs);
                        }
                        if settings_toggle_row(
                            ui,
                            "Show Bookmarks Bar",
                            manager.settings.show_bookmarks_bar,
                        ) {
                            actions.push(UiAction::ToggleBookmarksBar);
                        }
                        if settings_toggle_row(
                            ui,
                            "Ad & Tracker Shield",
                            manager.is_adblock_enabled(),
                        ) {
                            actions.push(UiAction::ToggleAdblock);
                        }
                        if settings_toggle_row(
                            ui,
                            "Dark Reader (Force Dark)",
                            manager.settings.dark_reader_enabled,
                        ) {
                            actions.push(UiAction::ToggleDarkReader);
                        }
                        if settings_toggle_row(
                            ui,
                            "Auto-Check for Updates",
                            manager.settings.auto_check_updates,
                        ) {
                            actions.push(UiAction::ToggleAutoCheckUpdates);
                        }

                        // Quick Power-User Actions
                        ui.horizontal(|ui| {
                            let third_w = (ui.available_width() - 8.0) / 3.0;
                            let (p_r, p_resp) =
                                ui.allocate_exact_size(Vec2::new(third_w, 26.0), Sense::click());
                            ui.painter().rect_filled(
                                p_r,
                                CornerRadius::same(7),
                                if p_resp.hovered() { BG_BUTTON_HOVER } else { BG_OMNIBOX },
                            );
                            ui.painter().text(
                                p_r.center(),
                                Align2::CENTER_CENTER,
                                "Palette",
                                FontId::proportional(11.0),
                                TEXT_PRIMARY,
                            );
                            if p_resp.on_hover_text("Command Palette (Ctrl+K)").clicked() {
                                actions.push(UiAction::ToggleCommandPalette);
                            }

                            let (s_r, s_resp) =
                                ui.allocate_exact_size(Vec2::new(third_w, 26.0), Sense::click());
                            ui.painter().rect_filled(
                                s_r,
                                CornerRadius::same(7),
                                if s_resp.hovered() { BG_BUTTON_HOVER } else { BG_OMNIBOX },
                            );
                            ui.painter().text(
                                s_r.center(),
                                Align2::CENTER_CENTER,
                                "Screenshot",
                                FontId::proportional(11.0),
                                TEXT_PRIMARY,
                            );
                            if s_resp.on_hover_text("Save viewport PNG (Ctrl+Shift+S)").clicked() {
                                actions.push(UiAction::CaptureScreenshot);
                            }

                            let (d_r, d_resp) =
                                ui.allocate_exact_size(Vec2::new(third_w, 26.0), Sense::click());
                            ui.painter().rect_filled(
                                d_r,
                                CornerRadius::same(7),
                                if d_resp.hovered() { BG_BUTTON_HOVER } else { BG_OMNIBOX },
                            );
                            ui.painter().text(
                                d_r.center(),
                                Align2::CENTER_CENTER,
                                "DevTools",
                                FontId::proportional(11.0),
                                TEXT_PRIMARY,
                            );
                            if d_resp.on_hover_text("Open DevTools (F12)").clicked() {
                                actions.push(UiAction::OpenDevTools);
                            }
                        });

                        menu_divider(ui);

                        // Auto-Updater Status & Controls
                        let upd_status = manager.updater.status();
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(format!("NeoWeb v{CURRENT_VERSION}"))
                                    .size(12.0)
                                    .strong()
                                    .color(TEXT_PRIMARY),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let (badge, color) = match &upd_status {
                                    UpdateStatus::Idle => ("Ready".to_string(), TEXT_MUTED),
                                    UpdateStatus::Checking => ("Checking...".to_string(), ACCENT_BLUE),
                                    UpdateStatus::UpToDate => ("Up to date".to_string(), SECURE_GREEN),
                                    UpdateStatus::Available(r) => {
                                        (format!("v{} available", r.version), ACCENT_BLUE)
                                    }
                                    UpdateStatus::Downloading { .. } => {
                                        ("Downloading...".to_string(), ACCENT_BLUE)
                                    }
                                    UpdateStatus::Verifying { .. } => {
                                        ("Verifying SHA-256...".to_string(), ACCENT_BLUE)
                                    }
                                    UpdateStatus::ReadyToInstall { version, .. } => {
                                        (format!("v{version} ready"), SECURE_GREEN)
                                    }
                                    UpdateStatus::Error(_) => {
                                        ("Check failed".to_string(), Color32::from_rgb(248, 113, 113))
                                    }
                                };
                                ui.label(egui::RichText::new(badge).size(11.5).color(color));
                            });
                        });

                        match &upd_status {
                            UpdateStatus::Downloading {
                                downloaded, total, ..
                            } => {
                                let frac = if *total > 0 {
                                    (*downloaded as f32 / *total as f32).clamp(0.0, 1.0)
                                } else {
                                    0.0
                                };
                                let (bar_r, _) = ui.allocate_exact_size(
                                    Vec2::new(ui.available_width(), 8.0),
                                    Sense::hover(),
                                );
                                ui.painter()
                                    .rect_filled(bar_r, CornerRadius::same(4), BG_OMNIBOX);
                                let fill_r = Rect::from_min_max(
                                    bar_r.min,
                                    Pos2::new(bar_r.min.x + bar_r.width() * frac, bar_r.max.y),
                                );
                                ui.painter().rect_filled(
                                    fill_r,
                                    CornerRadius::same(4),
                                    ACCENT_BLUE,
                                );
                                let dl_mb = *downloaded as f64 / (1024.0 * 1024.0);
                                let tot_mb = *total as f64 / (1024.0 * 1024.0);
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{dl_mb:.1} MB / {tot_mb:.1} MB ({:.0}%)",
                                        frac * 100.0
                                    ))
                                    .size(11.0)
                                    .color(TEXT_SECONDARY),
                                );
                            }
                            UpdateStatus::Available(rel) => {
                                let (btn_r, btn_resp) = ui.allocate_exact_size(
                                    Vec2::new(ui.available_width(), 30.0),
                                    Sense::click(),
                                );
                                let bg = if btn_resp.hovered() {
                                    ACCENT_BLUE
                                } else {
                                    ACCENT_BLUE_DIM
                                };
                                ui.painter().rect_filled(btn_r, CornerRadius::same(8), bg);
                                let eff_label = rel.effective_size_label();
                                let size_suffix = if eff_label.is_empty() {
                                    String::new()
                                } else {
                                    format!(" ({eff_label})")
                                };
                                ui.painter().text(
                                    btn_r.center(),
                                    Align2::CENTER_CENTER,
                                    format!("Download v{}{size_suffix}", rel.version),
                                    FontId::proportional(12.5),
                                    Color32::WHITE,
                                );
                                if btn_resp.clicked() {
                                    actions.push(UiAction::DownloadUpdate);
                                }
                            }
                            UpdateStatus::ReadyToInstall { version, .. } => {
                                let (btn_r, btn_resp) = ui.allocate_exact_size(
                                    Vec2::new(ui.available_width(), 30.0),
                                    Sense::click(),
                                );
                                let bg = if btn_resp.hovered() {
                                    Color32::from_rgb(52, 196, 118)
                                } else {
                                    Color32::from_rgb(32, 152, 92)
                                };
                                ui.painter().rect_filled(btn_r, CornerRadius::same(8), bg);
                                ui.painter().text(
                                    btn_r.center(),
                                    Align2::CENTER_CENTER,
                                    format!("Restart & Install v{version}"),
                                    FontId::proportional(12.5),
                                    Color32::WHITE,
                                );
                                if btn_resp.clicked() {
                                    actions.push(UiAction::InstallUpdate);
                                }
                            }
                            UpdateStatus::Checking | UpdateStatus::Verifying { .. } => {}
                            UpdateStatus::Idle | UpdateStatus::UpToDate | UpdateStatus::Error(_) => {
                                if let UpdateStatus::Error(msg) = &upd_status {
                                    ui.label(
                                        egui::RichText::new(msg)
                                            .size(11.0)
                                            .color(Color32::from_rgb(248, 113, 113)),
                                    );
                                }
                                let (btn_r, btn_resp) = ui.allocate_exact_size(
                                    Vec2::new(ui.available_width(), 28.0),
                                    Sense::click(),
                                );
                                let bg = if btn_resp.hovered() {
                                    BG_BUTTON_HOVER
                                } else {
                                    BG_OMNIBOX
                                };
                                ui.painter().rect_filled(btn_r, CornerRadius::same(8), bg);
                                ui.painter().rect_stroke(
                                    btn_r,
                                    CornerRadius::same(8),
                                    Stroke::new(1.0, BORDER_OMNIBOX),
                                    StrokeKind::Inside,
                                );
                                ui.painter().text(
                                    btn_r.center(),
                                    Align2::CENTER_CENTER,
                                    "Check for Updates",
                                    FontId::proportional(12.0),
                                    TEXT_PRIMARY,
                                );
                                if btn_resp.clicked() {
                                    actions.push(UiAction::CheckForUpdates);
                                }
                            }
                        }

                        menu_divider(ui);

                        let (clr_rect, clr_resp) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 30.0),
                            Sense::click(),
                        );
                        let clr_bg = if clr_resp.hovered() {
                            Color32::from_rgb(72, 28, 34)
                        } else {
                            Color32::from_rgb(48, 22, 26)
                        };
                        ui.painter()
                            .rect_filled(clr_rect, CornerRadius::same(8), clr_bg);
                        ui.painter().text(
                            clr_rect.center(),
                            Align2::CENTER_CENTER,
                            "Clear Browsing History",
                            FontId::proportional(12.5),
                            Color32::from_rgb(248, 113, 113),
                        );
                        if clr_resp.clicked() {
                            actions.push(UiAction::ClearHistory);
                        }
                    });
                });
        });
}

fn settings_toggle_row(ui: &mut egui::Ui, label: &str, value: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.0), Sense::click());
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(7), BG_BUTTON_HOVER);
    }
    ui.painter().text(
        Pos2::new(rect.min.x + 8.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(12.5),
        TEXT_PRIMARY,
    );
    // Pill toggle switch on right
    let sw_rect = Rect::from_center_size(
        Pos2::new(rect.max.x - 24.0, rect.center().y),
        Vec2::new(32.0, 17.0),
    );
    let sw_bg = if value { ACCENT_BLUE } else { BORDER_OMNIBOX };
    ui.painter()
        .rect_filled(sw_rect, CornerRadius::same(9), sw_bg);
    let knob_x = if value {
        sw_rect.max.x - 8.5
    } else {
        sw_rect.min.x + 8.5
    };
    ui.painter()
        .circle_filled(Pos2::new(knob_x, sw_rect.center().y), 6.0, Color32::WHITE);
    resp.clicked()
}

fn render_context_menu(
    ui: &mut egui::Ui,
    manager: &BrowserManager,
    menu: &crate::browser::ContextMenuState,
    viewport_rect: Rect,
    actions: &mut Vec<UiAction>,
) {
    let menu_w = 210.0;
    let est_h = 230.0;
    let x = (viewport_rect.min.x + menu.viewport_pos.0)
        .min((viewport_rect.max.x - menu_w - 8.0).max(viewport_rect.min.x + 8.0));
    let y = (viewport_rect.min.y + menu.viewport_pos.1)
        .min((viewport_rect.max.y - est_h - 8.0).max(viewport_rect.min.y + 8.0));

    let area_resp = egui::Area::new(egui::Id::unique("custom_context_menu"))
        .order(egui::Order::Foreground)
        .fixed_pos(Pos2::new(x, y))
        .show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(BG_POPUP)
                .stroke(Stroke::new(1.0, BORDER_OMNIBOX))
                .corner_radius(CornerRadius::same(10))
                .shadow(egui::epaint::Shadow {
                    offset: [0, 8],
                    blur: 20,
                    spread: 0,
                    color: Color32::from_black_alpha(170),
                })
                .inner_margin(Margin::symmetric(6, 6))
                .show(ui, |ui| {
                    ui.set_width(menu_w - 12.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;

                        if let Some(link) = &menu.link_url {
                            if context_menu_item(ui, "Open link in new tab", true) {
                                actions.push(UiAction::NewTabUrl(link.clone()));
                                actions.push(UiAction::DismissContextMenu);
                            }
                            if context_menu_item(ui, "Copy link address", true) {
                                actions.push(UiAction::CopyText(link.clone()));
                                actions.push(UiAction::DismissContextMenu);
                            }
                            menu_divider(ui);
                        }

                        if let Some(sel) = &menu.selection_text {
                            if context_menu_item(ui, "Copy", true) {
                                actions.push(UiAction::CopyText(sel.clone()));
                                actions.push(UiAction::DismissContextMenu);
                            }
                            menu_divider(ui);
                        }

                        let can_back = manager.active_tab().is_some_and(|t| t.can_go_back);
                        let can_fwd = manager.active_tab().is_some_and(|t| t.can_go_forward);
                        let is_muted = manager.active_tab().is_some_and(|t| t.is_muted);
                        if context_menu_item(ui, "Back", can_back) {
                            actions.push(UiAction::Back);
                            actions.push(UiAction::DismissContextMenu);
                        }
                        if context_menu_item(ui, "Forward", can_fwd) {
                            actions.push(UiAction::Forward);
                            actions.push(UiAction::DismissContextMenu);
                        }
                        if context_menu_item(ui, "Reload", true) {
                            actions.push(UiAction::ReloadOrStop);
                            actions.push(UiAction::DismissContextMenu);
                        }
                        if context_menu_item(
                            ui,
                            if is_muted { "Unmute tab" } else { "Mute tab" },
                            true,
                        ) {
                            actions.push(UiAction::ToggleMuteTab(manager.active_index));
                            actions.push(UiAction::DismissContextMenu);
                        }
                        if !menu.page_url.is_empty()
                            && context_menu_item(ui, "Copy page URL", true)
                        {
                            actions.push(UiAction::CopyText(menu.page_url.clone()));
                            actions.push(UiAction::DismissContextMenu);
                        }
                        menu_divider(ui);
                        if context_menu_item(ui, "Inspect", true) {
                            actions.push(UiAction::InspectAt(
                                menu.viewport_pos.0.round() as i32,
                                menu.viewport_pos.1.round() as i32,
                            ));
                            actions.push(UiAction::DismissContextMenu);
                        }
                    });
                });
        });

    if ui.input(|i| i.pointer.any_pressed())
        && let Some(pos) = ui.input(|i| i.pointer.interact_pos())
        && !area_resp.response.rect.contains(pos)
    {
        actions.push(UiAction::DismissContextMenu);
    }
}

fn context_menu_item(ui: &mut egui::Ui, label: &str, enabled: bool) -> bool {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 26.0), sense);
    if enabled && resp.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(6), BG_BUTTON_HOVER);
    }
    let color = if !enabled {
        TEXT_MUTED
    } else if resp.hovered() {
        Color32::WHITE
    } else {
        TEXT_PRIMARY
    };
    ui.painter().text(
        Pos2::new(rect.min.x + 10.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(12.5),
        color,
    );
    enabled && resp.clicked()
}

fn menu_divider(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 6.0), Sense::hover());
    ui.painter().line_segment(
        [
            Pos2::new(rect.min.x + 6.0, rect.center().y),
            Pos2::new(rect.max.x - 6.0, rect.center().y),
        ],
        Stroke::new(1.0, BORDER_SUBTLE),
    );
}

// ---------------------------------------------------------------------------
// 6. Empty / Loading Viewports
// ---------------------------------------------------------------------------

fn paint_loading_rect(painter: &egui::Painter, rect: Rect, time: f32, label: &str) {
    painter.rect_filled(rect, 0.0, BG_VIEWPORT_EMPTY);
    let center = rect.center();
    draw_spinner(
        painter,
        Pos2::new(center.x, center.y - 16.0),
        12.0,
        time,
        ACCENT_BLUE,
    );
    painter.text(
        Pos2::new(center.x, center.y + 14.0),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(13.5),
        TEXT_SECONDARY,
    );
}

fn render_empty_viewport(
    ui: &mut egui::Ui,
    manager: &BrowserManager,
    viewport_rect: Rect,
    time: f32,
) {
    let (_id, rect) = ui.allocate_space(viewport_rect.size().max(Vec2::splat(1.0)));
    if manager.tabs.is_empty() {
        let painter = ui.painter();
        painter.rect_filled(rect, 0.0, BG_VIEWPORT_EMPTY);
        let center = rect.center();
        painter.text(
            Pos2::new(center.x, center.y - 10.0),
            Align2::CENTER_CENTER,
            "No open tabs",
            FontId::proportional(18.0),
            TEXT_PRIMARY,
        );
        painter.text(
            Pos2::new(center.x, center.y + 16.0),
            Align2::CENTER_CENTER,
            "Press Ctrl+T or click + to start browsing",
            FontId::proportional(13.0),
            TEXT_SECONDARY,
        );
    } else {
        paint_loading_rect(ui.painter(), rect, time, "Loading page...");
    }
}

// ---------------------------------------------------------------------------
// Vector Icons & Circular Chrome Buttons
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum IconKind {
    Back,
    Forward,
    Reload,
    Stop,
    Home,
    Plus,
    Close,
    Lock,
    Globe,
    Star,
    StarFilled,
    Shield,
    SplitView,
    Sidebar,
    History,
    Settings,
    Muted,
    DevTools,
    ArrowRight,
    ChevronUp,
    ChevronDown,
}

fn icon_button(ui: &mut egui::Ui, kind: IconKind, enabled: bool, tooltip: &str) -> egui::Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(28.0), sense);
    let center = rect.center();

    if enabled {
        if resp.is_pointer_button_down_on() {
            ui.painter().circle_filled(center, 14.0, BG_BUTTON_ACTIVE);
        } else if resp.hovered() {
            ui.painter().circle_filled(center, 14.0, BG_BUTTON_HOVER);
        }
    }

    let color = if !enabled {
        TEXT_MUTED
    } else if resp.hovered() {
        TEXT_PRIMARY
    } else {
        TEXT_SECONDARY
    };

    draw_icon(ui.painter(), kind, center, 6.0, color);
    resp.on_hover_text(tooltip)
}

fn toggle_icon_button(
    ui: &mut egui::Ui,
    kind: IconKind,
    active: bool,
    tooltip: &str,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
    let center = rect.center();
    if active {
        ui.painter()
            .circle_filled(center, 13.5, Color32::from_rgb(30, 48, 78));
    } else if resp.is_pointer_button_down_on() {
        ui.painter().circle_filled(center, 13.5, BG_BUTTON_ACTIVE);
    } else if resp.hovered() {
        ui.painter().circle_filled(center, 13.5, BG_BUTTON_HOVER);
    }
    let color = if active {
        ACCENT_BLUE
    } else if resp.hovered() {
        TEXT_PRIMARY
    } else {
        TEXT_SECONDARY
    };
    draw_icon(ui.painter(), kind, center, 5.8, color);
    resp.on_hover_text(tooltip)
}

fn small_circle_icon(ui: &mut egui::Ui, kind: IconKind, tooltip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
    if resp.hovered() {
        ui.painter()
            .circle_filled(rect.center(), 10.5, BG_BUTTON_HOVER);
    }
    let color = if resp.hovered() {
        TEXT_PRIMARY
    } else {
        TEXT_SECONDARY
    };
    draw_icon(ui.painter(), kind, rect.center(), 4.5, color);
    resp.on_hover_text(tooltip)
}

fn draw_icon(painter: &egui::Painter, kind: IconKind, c: Pos2, r: f32, color: Color32) {
    let stroke = Stroke::new(1.6, color);
    let thin = Stroke::new(1.35, color);

    match kind {
        IconKind::Back => {
            painter.line_segment([Pos2::new(c.x - r, c.y), Pos2::new(c.x + r, c.y)], stroke);
            painter.line_segment(
                [Pos2::new(c.x - r, c.y), Pos2::new(c.x - r * 0.15, c.y - r * 0.75)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(c.x - r, c.y), Pos2::new(c.x - r * 0.15, c.y + r * 0.75)],
                stroke,
            );
        }
        IconKind::Forward | IconKind::ArrowRight => {
            painter.line_segment([Pos2::new(c.x - r, c.y), Pos2::new(c.x + r, c.y)], stroke);
            painter.line_segment(
                [Pos2::new(c.x + r, c.y), Pos2::new(c.x + r * 0.15, c.y - r * 0.75)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(c.x + r, c.y), Pos2::new(c.x + r * 0.15, c.y + r * 0.75)],
                stroke,
            );
        }
        IconKind::Reload => {
            let steps = 16;
            let start_angle = -0.35_f32;
            let sweep = TAU * 0.78;
            let pts: Vec<Pos2> = (0..=steps)
                .map(|i| {
                    let a = start_angle + sweep * (i as f32 / steps as f32);
                    Pos2::new(c.x + a.cos() * r, c.y + a.sin() * r)
                })
                .collect();
            painter.add(egui::Shape::line(pts, stroke));
            let tip = Pos2::new(c.x + start_angle.cos() * r, c.y + start_angle.sin() * r);
            painter.line_segment([tip, Pos2::new(tip.x - 3.6, tip.y - 0.6)], stroke);
            painter.line_segment([tip, Pos2::new(tip.x - 0.4, tip.y - 3.8)], stroke);
        }
        IconKind::Stop | IconKind::Close => {
            let s = Stroke::new(1.5, color);
            painter.line_segment(
                [Pos2::new(c.x - r, c.y - r), Pos2::new(c.x + r, c.y + r)],
                s,
            );
            painter.line_segment(
                [Pos2::new(c.x + r, c.y - r), Pos2::new(c.x - r, c.y + r)],
                s,
            );
        }
        IconKind::Home => {
            let top = Pos2::new(c.x, c.y - r * 0.95);
            let left = Pos2::new(c.x - r, c.y - r * 0.05);
            let right = Pos2::new(c.x + r, c.y - r * 0.05);
            painter.line_segment([left, top], stroke);
            painter.line_segment([top, right], stroke);
            let bl = Pos2::new(c.x - r * 0.72, c.y + r * 0.9);
            let br = Pos2::new(c.x + r * 0.72, c.y + r * 0.9);
            painter.line_segment([Pos2::new(bl.x, c.y - r * 0.15), bl], thin);
            painter.line_segment([Pos2::new(br.x, c.y - r * 0.15), br], thin);
            painter.line_segment([bl, br], thin);
        }
        IconKind::Plus => {
            painter.line_segment([Pos2::new(c.x - r, c.y), Pos2::new(c.x + r, c.y)], stroke);
            painter.line_segment([Pos2::new(c.x, c.y - r), Pos2::new(c.x, c.y + r)], stroke);
        }
        IconKind::Lock => {
            let shackle_r = r * 0.48;
            let shackle_c = Pos2::new(c.x, c.y - r * 0.25);
            let pts: Vec<Pos2> = (0..=8)
                .map(|i| {
                    let a = std::f32::consts::PI + std::f32::consts::PI * (i as f32 / 8.0);
                    Pos2::new(
                        shackle_c.x + a.cos() * shackle_r,
                        shackle_c.y + a.sin() * shackle_r,
                    )
                })
                .collect();
            painter.add(egui::Shape::line(pts, thin));
            let body = Rect::from_min_max(
                Pos2::new(c.x - r * 0.72, c.y - r * 0.18),
                Pos2::new(c.x + r * 0.72, c.y + r * 0.85),
            );
            painter.rect_stroke(body, CornerRadius::same(2), thin, StrokeKind::Inside);
        }
        IconKind::Globe => {
            painter.circle_stroke(c, r * 0.88, thin);
            painter.line_segment(
                [Pos2::new(c.x - r * 0.85, c.y), Pos2::new(c.x + r * 0.85, c.y)],
                thin,
            );
            painter.line_segment(
                [Pos2::new(c.x, c.y - r * 0.85), Pos2::new(c.x, c.y + r * 0.85)],
                thin,
            );
        }
        IconKind::Star | IconKind::StarFilled => {
            let outer = r * 1.05;
            let inner = r * 0.44;
            let mut pts = Vec::with_capacity(10);
            for i in 0..10 {
                let a = -std::f32::consts::FRAC_PI_2 + (i as f32) * (TAU / 10.0);
                let rad = if i % 2 == 0 { outer } else { inner };
                pts.push(Pos2::new(c.x + a.cos() * rad, c.y + a.sin() * rad));
            }
            if matches!(kind, IconKind::StarFilled) {
                for i in 0..10 {
                    let next = (i + 1) % 10;
                    painter.add(egui::Shape::convex_polygon(
                        vec![c, pts[i], pts[next]],
                        color,
                        Stroke::NONE,
                    ));
                }
            } else {
                let mut closed = pts;
                if let Some(&first) = closed.first() {
                    closed.push(first);
                }
                painter.add(egui::Shape::line(closed, Stroke::new(1.25, color)));
            }
        }
        IconKind::Shield => {
            let pts = vec![
                Pos2::new(c.x, c.y - r * 0.95),
                Pos2::new(c.x + r * 0.8, c.y - r * 0.55),
                Pos2::new(c.x + r * 0.72, c.y + r * 0.25),
                Pos2::new(c.x, c.y + r * 0.98),
                Pos2::new(c.x - r * 0.72, c.y + r * 0.25),
                Pos2::new(c.x - r * 0.8, c.y - r * 0.55),
                Pos2::new(c.x, c.y - r * 0.95),
            ];
            painter.add(egui::Shape::line(pts, thin));
        }
        IconKind::SplitView => {
            let box_r = Rect::from_center_size(c, Vec2::new(r * 1.9, r * 1.55));
            painter.rect_stroke(box_r, CornerRadius::same(2), thin, StrokeKind::Inside);
            painter.line_segment(
                [
                    Pos2::new(c.x, box_r.min.y + 1.0),
                    Pos2::new(c.x, box_r.max.y - 1.0),
                ],
                thin,
            );
        }
        IconKind::Sidebar => {
            let box_r = Rect::from_center_size(c, Vec2::new(r * 2.1, r * 1.7));
            painter.rect_stroke(box_r, CornerRadius::same(2), thin, StrokeKind::Inside);
            painter.line_segment(
                [
                    Pos2::new(box_r.min.x + r * 0.7, box_r.min.y + 1.0),
                    Pos2::new(box_r.min.x + r * 0.7, box_r.max.y - 1.0),
                ],
                thin,
            );
        }
        IconKind::History => {
            painter.circle_stroke(c, r * 0.9, thin);
            painter.line_segment([c, Pos2::new(c.x, c.y - r * 0.5)], thin);
            painter.line_segment([c, Pos2::new(c.x + r * 0.42, c.y + r * 0.22)], thin);
        }
        IconKind::Settings => {
            painter.circle_stroke(c, r * 0.45, thin);
            for i in 0..6 {
                let a = (i as f32) * (TAU / 6.0);
                let p0 = Pos2::new(c.x + a.cos() * r * 0.65, c.y + a.sin() * r * 0.65);
                let p1 = Pos2::new(c.x + a.cos() * r * 0.98, c.y + a.sin() * r * 0.98);
                painter.line_segment([p0, p1], thin);
            }
        }
        IconKind::Muted => {
            // Compact speaker + diagonal slash
            painter.line_segment(
                [Pos2::new(c.x - r * 0.7, c.y - r * 0.35), Pos2::new(c.x - r * 0.2, c.y - r * 0.35)],
                thin,
            );
            painter.line_segment(
                [Pos2::new(c.x - r * 0.2, c.y - r * 0.35), Pos2::new(c.x + r * 0.3, c.y - r * 0.8)],
                thin,
            );
            painter.line_segment(
                [Pos2::new(c.x + r * 0.3, c.y - r * 0.8), Pos2::new(c.x + r * 0.3, c.y + r * 0.8)],
                thin,
            );
            painter.line_segment(
                [Pos2::new(c.x - r * 0.85, c.y - r * 0.85), Pos2::new(c.x + r * 0.85, c.y + r * 0.85)],
                Stroke::new(1.5, color),
            );
        }
        IconKind::DevTools => {
            let h = r * 0.65;
            painter.line_segment(
                [Pos2::new(c.x - r * 0.42, c.y - h), Pos2::new(c.x - r * 1.0, c.y)],
                thin,
            );
            painter.line_segment(
                [Pos2::new(c.x - r * 1.0, c.y), Pos2::new(c.x - r * 0.42, c.y + h)],
                thin,
            );
            painter.line_segment(
                [Pos2::new(c.x + r * 0.42, c.y - h), Pos2::new(c.x + r * 1.0, c.y)],
                thin,
            );
            painter.line_segment(
                [Pos2::new(c.x + r * 1.0, c.y), Pos2::new(c.x + r * 0.42, c.y + h)],
                thin,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x + r * 0.18, c.y - h * 1.15),
                    Pos2::new(c.x - r * 0.18, c.y + h * 1.15),
                ],
                thin,
            );
        }
        IconKind::ChevronUp => {
            painter.line_segment(
                [Pos2::new(c.x - r, c.y + r * 0.35), Pos2::new(c.x, c.y - r * 0.55)],
                thin,
            );
            painter.line_segment(
                [Pos2::new(c.x, c.y - r * 0.55), Pos2::new(c.x + r, c.y + r * 0.35)],
                thin,
            );
        }
        IconKind::ChevronDown => {
            painter.line_segment(
                [Pos2::new(c.x - r, c.y - r * 0.35), Pos2::new(c.x, c.y + r * 0.55)],
                thin,
            );
            painter.line_segment(
                [Pos2::new(c.x, c.y + r * 0.55), Pos2::new(c.x + r, c.y - r * 0.35)],
                thin,
            );
        }
    }
}

fn draw_spinner(painter: &egui::Painter, center: Pos2, radius: f32, time: f32, color: Color32) {
    let start = time * 5.2;
    let sweep = TAU * 0.65;
    let steps = 14;
    let pts: Vec<Pos2> = (0..=steps)
        .map(|i| {
            let a = start + sweep * (i as f32 / steps as f32);
            Pos2::new(center.x + a.cos() * radius, center.y + a.sin() * radius)
        })
        .collect();
    painter.add(egui::Shape::line(pts, Stroke::new(1.75, color)));
}

fn draw_site_badge(painter: &egui::Painter, center: Pos2, url: &str, is_active: bool) {
    let accent = domain_accent_color(url);
    let bg = if is_active {
        accent
    } else {
        Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 150)
    };
    painter.circle_filled(center, 7.0, bg);
    let initial = domain_initial(url);
    painter.text(
        Pos2::new(center.x, center.y + 0.3),
        Align2::CENTER_CENTER,
        initial,
        FontId::proportional(9.5),
        Color32::from_rgb(15, 17, 23),
    );
}

fn domain_initial(url: &str) -> String {
    let host = url
        .split_once("://")
        .map(|(_, r)| r)
        .unwrap_or(url)
        .split('/')
        .next()
        .unwrap_or("");
    let clean = host.strip_prefix("www.").unwrap_or(host);
    clean
        .chars()
        .find(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase().to_string())
        .unwrap_or_else(|| String::from("N"))
}

fn domain_accent_color(url: &str) -> Color32 {
    const PALETTE: [Color32; 7] = [
        Color32::from_rgb(96, 165, 250),
        Color32::from_rgb(52, 211, 153),
        Color32::from_rgb(167, 139, 250),
        Color32::from_rgb(251, 146, 60),
        Color32::from_rgb(244, 114, 182),
        Color32::from_rgb(45, 212, 191),
        Color32::from_rgb(250, 204, 21),
    ];
    let host = url
        .split_once("://")
        .map(|(_, r)| r)
        .unwrap_or(url)
        .split('/')
        .next()
        .unwrap_or(url);
    let mut hash: usize = 5381;
    for b in host.bytes() {
        hash = hash.wrapping_mul(33).wrapping_add(b as usize);
    }
    PALETTE[hash % PALETTE.len()]
}

fn truncate_title(title: &str, max_chars: usize) -> String {
    let mut chars = title.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}...")
    } else {
        collected
    }
}

// ---------------------------------------------------------------------------
// Command Palette (`Ctrl+K`) & Toast Notification
// ---------------------------------------------------------------------------

struct PaletteEntry {
    badge: String,
    badge_color: Color32,
    title: String,
    subtitle: String,
    shortcut: String,
    action: UiAction,
}

fn render_command_palette(
    ui: &mut egui::Ui,
    manager: &mut BrowserManager,
    viewport_rect: Rect,
    actions: &mut Vec<UiAction>,
) {
    let palette_w = 540.0_f32.min(viewport_rect.width() - 32.0).max(280.0);
    let anchor = Pos2::new(
        viewport_rect.center().x - palette_w * 0.5,
        viewport_rect.min.y + 44.0,
    );

    let q = manager.command_palette_query.trim().to_ascii_lowercase();
    let matches_q = |haystack: &str| q.is_empty() || haystack.to_ascii_lowercase().contains(&q);

    let mut entries: Vec<PaletteEntry> = Vec::new();

    // 1. Open Tabs (across all workspaces)
    for (idx, tab) in manager.tabs.iter().enumerate() {
        let ws_name = WORKSPACES
            .get(tab.workspace_id)
            .map(|(n, _)| *n)
            .unwrap_or("Tab");
        let hay = format!("{} {} {}", tab.title, tab.url, ws_name);
        if matches_q(&hay) {
            let rgb = WORKSPACES
                .get(tab.workspace_id)
                .map(|(_, c)| *c)
                .unwrap_or([86, 152, 255]);
            entries.push(PaletteEntry {
                badge: ws_name.to_string(),
                badge_color: Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
                title: tab.title.clone(),
                subtitle: tab.url.clone(),
                shortcut: if idx == manager.active_index {
                    "Active".to_string()
                } else {
                    "Tab".to_string()
                },
                action: UiAction::SwitchTab(idx),
            });
        }
    }

    // 2. Built-in NeoWeb Commands
    let commands: Vec<(&str, &str, &str, UiAction)> = vec![
        ("New Tab", "Open a fresh NeoWeb tab", "Ctrl+T", UiAction::NewTab),
        ("Toggle Split View", "Browse two tabs side-by-side", "Ctrl+\\", UiAction::ToggleSplitView),
        ("Toggle Vertical Sidebar", "Switch between top tabs and Arc sidebar", "Ctrl+B", UiAction::ToggleVerticalTabs),
        (
            if manager.settings.dark_reader_enabled { "Disable Dark Reader" } else { "Enable Dark Reader" },
            "Force dark theme on bright websites",
            "Ctrl+Shift+D",
            UiAction::ToggleDarkReader,
        ),
        (
            if manager.active_tab().is_some_and(|t| t.pinned) { "Unpin Current Tab" } else { "Pin Current Tab" },
            "Pin active tab as a compact icon",
            "Right-click",
            UiAction::TogglePinTab(manager.active_index),
        ),
        ("Capture Screenshot", "Save active viewport PNG to Pictures/NeoWeb", "Ctrl+Shift+S", UiAction::CaptureScreenshot),
        ("Toggle Ad & Tracker Shield", "Block ads and trackers", "", UiAction::ToggleAdblock),
        ("Switch to Personal Workspace", "Open Personal tabs", "Ctrl+Alt+1", UiAction::SwitchWorkspace(0)),
        ("Switch to Work Workspace", "Open Work tabs", "Ctrl+Alt+2", UiAction::SwitchWorkspace(1)),
        ("Switch to Dev Workspace", "Open Dev tabs", "Ctrl+Alt+3", UiAction::SwitchWorkspace(2)),
        ("Toggle History", "Search visited pages", "Ctrl+H", UiAction::ToggleHistory),
        ("Toggle Settings", "Open NeoWeb Settings drawer", "Ctrl+,", UiAction::ToggleSettings),
        ("Check for Updates", "Check neoweb.neow.pro for newer version", "", UiAction::CheckForUpdates),
        ("Open DevTools", "Inspect current page", "F12", UiAction::OpenDevTools),
    ];

    for (title, sub, sc, act) in commands {
        if matches_q(&format!("{title} {sub}")) {
            entries.push(PaletteEntry {
                badge: "Cmd".to_string(),
                badge_color: ACCENT_BLUE,
                title: title.to_string(),
                subtitle: sub.to_string(),
                shortcut: sc.to_string(),
                action: act,
            });
        }
    }

    // 3. Bookmarks (when searching)
    if !q.is_empty() {
        for bm in &manager.bookmarks {
            if matches_q(&format!("{} {}", bm.title, bm.url)) {
                entries.push(PaletteEntry {
                    badge: "Bookmark".to_string(),
                    badge_color: STAR_GOLD,
                    title: bm.title.clone(),
                    subtitle: bm.url.clone(),
                    shortcut: String::new(),
                    action: UiAction::Navigate(bm.url.clone()),
                });
            }
        }
        // 4. Recent History
        for h in manager.history.iter().rev().take(30) {
            if matches_q(&format!("{} {}", h.title, h.url)) {
                entries.push(PaletteEntry {
                    badge: "History".to_string(),
                    badge_color: TEXT_SECONDARY,
                    title: h.title.clone(),
                    subtitle: h.url.clone(),
                    shortcut: String::new(),
                    action: UiAction::Navigate(h.url.clone()),
                });
            }
        }
    }

    entries.truncate(10);
    if entries.is_empty() {
        manager.command_palette_selected = 0;
    } else if manager.command_palette_selected >= entries.len() {
        manager.command_palette_selected = entries.len() - 1;
    }

    // Keyboard navigation inside Command Palette
    let (up, down, enter) = ui.input(|i| {
        (
            i.key_pressed(egui::Key::ArrowUp),
            i.key_pressed(egui::Key::ArrowDown),
            i.key_pressed(egui::Key::Enter),
        )
    });
    if up && !entries.is_empty() {
        manager.command_palette_selected = if manager.command_palette_selected == 0 {
            entries.len() - 1
        } else {
            manager.command_palette_selected - 1
        };
    }
    if down && !entries.is_empty() {
        manager.command_palette_selected = (manager.command_palette_selected + 1) % entries.len();
    }
    if enter && let Some(entry) = entries.get(manager.command_palette_selected) {
        actions.push(entry.action.clone());
        manager.close_command_palette();
        actions.push(UiAction::FocusViewport);
        return;
    }

    egui::Area::new(egui::Id::unique("command_palette_area"))
        .order(egui::Order::Foreground)
        .fixed_pos(anchor)
        .show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(BG_POPUP)
                .stroke(Stroke::new(1.0, ACCENT_BLUE_DIM))
                .corner_radius(CornerRadius::same(14))
                .shadow(egui::epaint::Shadow {
                    offset: [0, 12],
                    blur: 32,
                    spread: 0,
                    color: Color32::from_black_alpha(200),
                })
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.set_width(palette_w - 24.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;

                        // Search input
                        egui::Frame::new()
                            .fill(BG_OMNIBOX)
                            .stroke(Stroke::new(1.0, BORDER_OMNIBOX))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::symmetric(10, 7))
                            .show(ui, |ui| {
                                let edit = egui::TextEdit::singleline(&mut manager.command_palette_query)
                                    .id(palette_input_id())
                                    .frame(egui::Frame::NONE)
                                    .desired_width(ui.available_width())
                                    .font(FontId::proportional(14.0))
                                    .hint_text("Search tabs, bookmarks, history, or run a command...");
                                let resp = ui.add(edit);
                                if manager.focus_palette_requested {
                                    resp.request_focus();
                                    manager.focus_palette_requested = false;
                                }
                                manager.palette_focused = resp.has_focus();
                            });

                        if entries.is_empty() {
                            ui.add_space(6.0);
                            ui.label(
                                egui::RichText::new("No matching tabs or commands.")
                                    .size(12.5)
                                    .color(TEXT_MUTED),
                            );
                        } else {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            for (i, entry) in entries.iter().enumerate() {
                                let selected = i == manager.command_palette_selected;
                                let (r, resp) = ui.allocate_exact_size(
                                    Vec2::new(ui.available_width(), 36.0),
                                    Sense::click(),
                                );
                                if resp.hovered() {
                                    manager.command_palette_selected = i;
                                }
                                if selected || resp.hovered() {
                                    ui.painter().rect_filled(
                                        r,
                                        CornerRadius::same(8),
                                        BG_BUTTON_HOVER,
                                    );
                                }
                                // Category badge pill
                                let badge_r = Rect::from_min_size(
                                    Pos2::new(r.min.x + 8.0, r.center().y - 9.0),
                                    Vec2::new(62.0, 18.0),
                                );
                                ui.painter().rect_filled(
                                    badge_r,
                                    CornerRadius::same(5),
                                    entry.badge_color.gamma_multiply(0.22),
                                );
                                ui.painter().text(
                                    badge_r.center(),
                                    Align2::CENTER_CENTER,
                                    &entry.badge,
                                    FontId::proportional(10.0),
                                    entry.badge_color,
                                );
                                // Title + subtitle
                                ui.painter().text(
                                    Pos2::new(badge_r.max.x + 10.0, r.min.y + 11.5),
                                    Align2::LEFT_CENTER,
                                    truncate_title(&entry.title, 44),
                                    FontId::proportional(12.5),
                                    TEXT_PRIMARY,
                                );
                                ui.painter().text(
                                    Pos2::new(badge_r.max.x + 10.0, r.min.y + 25.5),
                                    Align2::LEFT_CENTER,
                                    truncate_title(&entry.subtitle, 54),
                                    FontId::proportional(10.5),
                                    TEXT_MUTED,
                                );
                                if !entry.shortcut.is_empty() {
                                    ui.painter().text(
                                        Pos2::new(r.max.x - 10.0, r.center().y),
                                        Align2::RIGHT_CENTER,
                                        &entry.shortcut,
                                        FontId::proportional(10.5),
                                        TEXT_SECONDARY,
                                    );
                                }
                                if resp.clicked() {
                                    actions.push(entry.action.clone());
                                    manager.close_command_palette();
                                    actions.push(UiAction::FocusViewport);
                                }
                            }
                        }
                    });
                });
        });
}

fn render_status_bubble(ui: &mut egui::Ui, status: &str, content_rect: Rect) {
    let display = truncate_title(status, 68);
    let anchor = Pos2::new(
        content_rect.min.x + 8.0,
        (content_rect.max.y - 26.0).max(content_rect.min.y + 4.0),
    );
    egui::Area::new(egui::Id::unique("neoweb_status_bubble"))
        .order(egui::Order::Foreground)
        .interactable(false)
        .fixed_pos(anchor)
        .show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(Color32::from_rgba_unmultiplied(18, 21, 30, 238))
                .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(8, 3))
                .show(ui, |ui| {
                    ui.label(
                        egui::RichText::new(display)
                            .size(11.0)
                            .color(TEXT_SECONDARY),
                    );
                });
        });
}

fn render_toast(
    ui: &mut egui::Ui,
    message: &str,
    reveal_path: Option<&str>,
    viewport_rect: Rect,
    actions: &mut Vec<UiAction>,
) {
    let toast_w = if reveal_path.is_some() { 340.0 } else { 250.0 };
    let anchor = Pos2::new(
        (viewport_rect.max.x - toast_w - 18.0).max(viewport_rect.min.x + 10.0),
        (viewport_rect.max.y - 56.0).max(viewport_rect.min.y + 10.0),
    );

    egui::Area::new(egui::Id::unique("neoweb_toast"))
        .order(egui::Order::Foreground)
        .fixed_pos(anchor)
        .show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(BG_POPUP)
                .stroke(Stroke::new(1.0, ACCENT_BLUE_DIM))
                .corner_radius(CornerRadius::same(10))
                .shadow(egui::epaint::Shadow {
                    offset: [0, 6],
                    blur: 18,
                    spread: 0,
                    color: Color32::from_black_alpha(180),
                })
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(message)
                                .size(12.0)
                                .color(TEXT_PRIMARY),
                        );
                        if let Some(path) = reveal_path {
                            ui.add_space(6.0);
                            if ui
                                .add(
                                    egui::Button::new(
                                        egui::RichText::new("Open")
                                            .size(11.5)
                                            .strong()
                                            .color(ACCENT_BLUE),
                                    )
                                    .frame(false),
                                )
                                .clicked()
                            {
                                actions.push(UiAction::RevealDownload(path.to_string()));
                                actions.push(UiAction::DismissToast);
                            }
                        }
                    });
                });
        });
}
