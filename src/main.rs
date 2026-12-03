#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod browser;
mod handlers;
mod input;
mod renderer;
mod storage;
mod updater;

use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use cef::{CefString, ImplBrowserHost, Settings};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{CursorIcon, Fullscreen, Icon, ResizeDirection, Window, WindowAttributes, WindowId};

use crate::browser::BrowserManager;
use crate::input::{InputBridge, ShortcutAction};
use crate::renderer::{Renderer, UiAction};
use crate::storage::NEWTAB_SENTINEL;

const NEOWEB_ICON_PNG: &[u8] = include_bytes!("../assets/neoweb_64.png");

struct BrowserApp {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    manager: BrowserManager,
    input: InputBridge,
    viewport_rect: egui::Rect,
    split_viewport_rect: Option<egui::Rect>,
    pointer_in_viewport: bool,
    last_cursor_pos: Option<winit::dpi::PhysicalPosition<f64>>,
    needs_redraw: bool,
    egui_repaint_at: Option<Instant>,
}

impl BrowserApp {
    fn new() -> Self {
        Self {
            window: None,
            renderer: None,
            manager: BrowserManager::new(),
            input: InputBridge::new(),
            viewport_rect: egui::Rect::NOTHING,
            split_viewport_rect: None,
            pointer_in_viewport: false,
            last_cursor_pos: None,
            needs_redraw: true,
            egui_repaint_at: None,
        }
    }

    fn apply_shortcut(&mut self, action: ShortcutAction) {
        let scale = self
            .window
            .as_ref()
            .map(|w| w.scale_factor() as f32)
            .unwrap_or(1.0);
        let vp_w = self.viewport_rect.width().max(100.0).round() as u32;
        let vp_h = self.viewport_rect.height().max(100.0).round() as u32;

        match action {
            ShortcutAction::NewTab => {
                self.manager.create_tab(NEWTAB_SENTINEL, (vp_w, vp_h), scale);
                if let Some(renderer) = &self.renderer {
                    renderer.unfocus_url_bar();
                }
                self.manager.url_bar_focused = false;
                self.manager.find_bar_focused = false;
                self.manager.viewport_focused = true;
            }
            ShortcutAction::ReopenClosedTab => {
                self.manager.reopen_closed_tab((vp_w, vp_h), scale);
                if let Some(renderer) = &self.renderer {
                    renderer.unfocus_url_bar();
                }
                self.manager.url_bar_focused = false;
                self.manager.find_bar_focused = false;
                self.manager.viewport_focused = true;
            }
            ShortcutAction::CloseTab => {
                if !self.manager.tabs.is_empty()
                    && let Some(closed_id) = self.manager.close_tab(self.manager.active_index)
                    && let Some(renderer) = &mut self.renderer
                {
                    renderer.remove_tab_texture(closed_id);
                }
            }
            ShortcutAction::NextTab => {
                self.manager.next_tab();
                if let Some(renderer) = &self.renderer {
                    renderer.unfocus_url_bar();
                }
                self.manager.url_bar_focused = false;
                self.manager.viewport_focused = true;
            }
            ShortcutAction::PrevTab => {
                self.manager.prev_tab();
                if let Some(renderer) = &self.renderer {
                    renderer.unfocus_url_bar();
                }
                self.manager.url_bar_focused = false;
                self.manager.viewport_focused = true;
            }
            ShortcutAction::SwitchToTab(idx) => {
                self.manager.switch_workspace_tab(idx);
                if let Some(renderer) = &self.renderer {
                    renderer.unfocus_url_bar();
                }
                self.manager.url_bar_focused = false;
                self.manager.viewport_focused = true;
            }
            ShortcutAction::FocusUrlBar => {
                self.manager.focus_url_bar_requested = true;
                self.manager.viewport_focused = false;
                if let Some(host) = self.manager.active_host() {
                    host.set_focus(0);
                }
            }
            ShortcutAction::FindInPage => {
                self.manager.open_find();
            }
            ShortcutAction::ToggleHistory => {
                self.manager.history_open = !self.manager.history_open;
                if self.manager.history_open {
                    self.manager.settings_open = false;
                    self.manager.viewport_focused = false;
                }
            }
            ShortcutAction::ToggleSettings => {
                self.manager.settings_open = !self.manager.settings_open;
                if self.manager.settings_open {
                    self.manager.history_open = false;
                    self.manager.viewport_focused = false;
                }
            }
            ShortcutAction::ToggleSidebar => {
                self.manager.toggle_vertical_tabs();
            }
            ShortcutAction::ToggleSplitView => {
                self.manager.toggle_split_view((vp_w, vp_h), scale);
            }
            ShortcutAction::ToggleMute => {
                self.manager.toggle_mute_active();
            }
            ShortcutAction::ToggleCommandPalette => {
                if self.manager.command_palette_open {
                    self.manager.close_command_palette();
                    self.manager.viewport_focused = true;
                } else {
                    self.manager.open_command_palette();
                }
            }
            ShortcutAction::ToggleDarkReader => {
                self.manager.toggle_dark_reader();
            }
            ShortcutAction::CaptureScreenshot => {
                self.manager.capture_screenshot();
            }
            ShortcutAction::SwitchWorkspace(ws) => {
                self.manager.switch_workspace(ws, (vp_w, vp_h), scale);
                self.manager.viewport_focused = true;
            }
            ShortcutAction::DismissOverlay => {
                if self.manager.command_palette_open {
                    self.manager.close_command_palette();
                    self.manager.viewport_focused = true;
                } else if self.manager.context_menu.is_some() {
                    self.manager.context_menu = None;
                } else if self.manager.find_open {
                    self.manager.close_find();
                    self.manager.viewport_focused = true;
                } else if self.manager.history_open {
                    self.manager.history_open = false;
                    self.manager.viewport_focused = true;
                } else if self.manager.settings_open {
                    self.manager.settings_open = false;
                    self.manager.viewport_focused = true;
                } else if self.manager.is_fullscreen {
                    self.manager.is_fullscreen = false;
                    if let Some(window) = &self.window {
                        window.set_fullscreen(None);
                    }
                }
            }
            ShortcutAction::Reload => {
                self.manager.reload();
            }
            ShortcutAction::ZoomIn => {
                self.manager.zoom_in();
            }
            ShortcutAction::ZoomOut => {
                self.manager.zoom_out();
            }
            ShortcutAction::ZoomReset => {
                self.manager.zoom_reset();
            }
            ShortcutAction::OpenDevTools => {
                self.manager.open_devtools();
            }
        }
        self.needs_redraw = true;
    }

    fn apply_ui_actions(&mut self, event_loop: &ActiveEventLoop, actions: Vec<UiAction>) {
        let scale = self
            .window
            .as_ref()
            .map(|w| w.scale_factor() as f32)
            .unwrap_or(1.0);
        let vp_w = self.viewport_rect.width().max(100.0).round() as u32;
        let vp_h = self.viewport_rect.height().max(100.0).round() as u32;

        for action in actions {
            match action {
                UiAction::NewTab => {
                    self.manager.create_tab(NEWTAB_SENTINEL, (vp_w, vp_h), scale);
                    self.manager.viewport_focused = true;
                }
                UiAction::NewTabUrl(url) => {
                    self.manager.create_tab(&url, (vp_w, vp_h), scale);
                    self.manager.viewport_focused = true;
                }
                UiAction::CloseTab(idx) => {
                    if let Some(closed_id) = self.manager.close_tab(idx)
                        && let Some(renderer) = &mut self.renderer
                    {
                        renderer.remove_tab_texture(closed_id);
                    }
                }
                UiAction::SwitchTab(idx) => {
                    self.manager.switch_tab(idx);
                    if let Some(renderer) = &self.renderer {
                        renderer.unfocus_url_bar();
                    }
                    self.manager.url_bar_focused = false;
                    self.manager.find_bar_focused = false;
                    self.manager.viewport_focused = true;
                }
                UiAction::MoveTab(from, to) => {
                    self.manager.move_tab(from, to);
                }
                UiAction::ToggleMuteTab(idx) => {
                    self.manager.toggle_mute_tab(idx);
                }
                UiAction::Back => self.manager.go_back(),
                UiAction::Forward => self.manager.go_forward(),
                UiAction::ReloadOrStop => self.manager.reload_or_stop(),
                UiAction::Home => self.manager.navigate_active(NEWTAB_SENTINEL),
                UiAction::ToggleBookmark => self.manager.toggle_bookmark_active(),
                UiAction::ToggleAdblock => self.manager.toggle_adblock(),
                UiAction::ToggleSplitView => {
                    self.manager.toggle_split_view((vp_w, vp_h), scale);
                }
                UiAction::ToggleVerticalTabs => {
                    self.manager.toggle_vertical_tabs();
                }
                UiAction::ToggleBookmarksBar => {
                    self.manager.toggle_bookmarks_bar();
                }
                UiAction::SetSearchEngine(engine) => {
                    self.manager.set_search_engine(engine);
                }
                UiAction::ToggleHistory => {
                    self.manager.history_open = !self.manager.history_open;
                    if self.manager.history_open {
                        self.manager.settings_open = false;
                    }
                }
                UiAction::ClearHistory => {
                    self.manager.clear_history();
                }
                UiAction::ToggleSettings => {
                    self.manager.settings_open = !self.manager.settings_open;
                    if self.manager.settings_open {
                        self.manager.history_open = false;
                    }
                }
                UiAction::CheckForUpdates => {
                    self.manager.updater.check_for_updates(None);
                }
                UiAction::DownloadUpdate => {
                    self.manager.updater.download_update();
                }
                UiAction::InstallUpdate => {
                    if self.manager.updater.launch_installer() {
                        event_loop.exit();
                    }
                }
                UiAction::ToggleAutoCheckUpdates => {
                    self.manager.toggle_auto_check_updates();
                }
                UiAction::SwitchWorkspace(ws) => {
                    self.manager.switch_workspace(ws, (vp_w, vp_h), scale);
                    self.manager.viewport_focused = true;
                }
                UiAction::TogglePinTab(idx) => {
                    self.manager.toggle_pin_tab(idx);
                }
                UiAction::ToggleDarkReader => {
                    self.manager.toggle_dark_reader();
                }
                UiAction::ToggleCommandPalette => {
                    if self.manager.command_palette_open {
                        self.manager.close_command_palette();
                        self.manager.viewport_focused = true;
                    } else {
                        self.manager.open_command_palette();
                    }
                }
                UiAction::CaptureScreenshot => {
                    self.manager.capture_screenshot();
                }
                UiAction::DismissToast => {
                    self.manager.toast = None;
                }
                UiAction::ZoomReset => self.manager.zoom_reset(),
                UiAction::Navigate(url) => self.manager.navigate_active(&url),
                UiAction::FindQueryChanged => self.manager.run_find(true, false),
                UiAction::FindNext => self.manager.run_find(true, true),
                UiAction::FindPrev => self.manager.run_find(false, true),
                UiAction::CloseFind => {
                    self.manager.close_find();
                    self.manager.viewport_focused = true;
                }
                UiAction::DismissDownload(id) => self.manager.dismiss_download(id),
                UiAction::RevealDownload(path) => reveal_file_in_explorer(&path),
                UiAction::CopyText(text) => {
                    if let Some(renderer) = &mut self.renderer {
                        renderer.set_clipboard_text(text);
                    }
                }
                UiAction::InspectAt(x, y) => self.manager.open_devtools_at(Some((x, y))),
                UiAction::DismissContextMenu => self.manager.context_menu = None,
                UiAction::OpenDevTools => self.manager.open_devtools(),
                UiAction::FocusViewport => {
                    if let Some(renderer) = &self.renderer {
                        renderer.unfocus_url_bar();
                    }
                    self.manager.url_bar_focused = false;
                    self.manager.find_bar_focused = false;
                    self.manager.viewport_focused = true;
                    if let Some(host) = self.manager.active_host() {
                        host.set_focus(1);
                    }
                }
                UiAction::DragWindow => {
                    if let Some(window) = &self.window {
                        let _ = window.drag_window();
                    }
                }
                UiAction::MinimizeWindow => {
                    if let Some(window) = &self.window {
                        window.set_minimized(true);
                    }
                }
                UiAction::ToggleMaximizeWindow => {
                    if let Some(window) = &self.window {
                        window.set_maximized(!window.is_maximized());
                    }
                }
                UiAction::CloseWindow => {
                    self.manager.close_all();
                    event_loop.exit();
                }
            }
        }
    }
}

impl ApplicationHandler for BrowserApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let mut attrs = WindowAttributes::default()
            .with_title("NeoWeb")
            .with_inner_size(LogicalSize::new(1280.0, 800.0))
            .with_decorations(false);
        if let Some(icon) = load_neoweb_icon() {
            attrs = attrs.with_window_icon(Some(icon));
        }
        let window = Arc::new(
            event_loop
                .create_window(attrs)
                .expect("Failed to create window"),
        );
        install_win32_wndproc_guard(&window);

        let scale = window.scale_factor() as f32;
        let renderer = Renderer::new(Arc::clone(&window));

        self.window = Some(window);
        self.renderer = Some(renderer);
        self.manager.restore_or_open_initial((1280, 688), scale);
        self.needs_redraw = true;
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        if matches!(event, WindowEvent::CloseRequested) {
            self.manager.close_all();
            event_loop.exit();
            return;
        }

        if let WindowEvent::ModifiersChanged(mods) = &event {
            self.input.on_modifiers_changed(mods.state());
        }

        if let WindowEvent::KeyboardInput {
            event: key_event,
            is_synthetic: false,
            ..
        } = &event
            && let Some(shortcut) = self.input.check_shortcut(key_event)
        {
            // Only intercept Escape when an overlay is open; otherwise let the page handle Esc.
            let should_intercept = match shortcut {
                ShortcutAction::DismissOverlay => {
                    self.manager.command_palette_open
                        || self.manager.find_open
                        || self.manager.context_menu.is_some()
                        || self.manager.history_open
                        || self.manager.settings_open
                        || self.manager.is_fullscreen
                }
                _ => true,
            };
            if should_intercept {
                self.apply_shortcut(shortcut);
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
                return;
            }
        }

        let is_text_or_key_event = matches!(
            event,
            WindowEvent::KeyboardInput { .. } | WindowEvent::Ime(_)
        );
        let egui_text_focused = self.manager.url_bar_focused
            || self.manager.find_bar_focused
            || self.manager.command_palette_open
            || self.manager.palette_focused
            || self.manager.history_open
            || self.manager.settings_open;
        let forward_to_egui =
            !is_text_or_key_event || !self.manager.viewport_focused || egui_text_focused;

        let mut egui_repaint = false;
        let mut egui_consumed = false;
        if forward_to_egui
            && let (Some(window), Some(renderer)) = (&self.window, &mut self.renderer)
        {
            let response = renderer.handle_window_event(window, &event);
            egui_repaint = response.repaint;
            egui_consumed = response.consumed;
        }

        let scale_factor = self
            .window
            .as_ref()
            .map(|w| w.scale_factor() as f32)
            .unwrap_or(1.0);

        match &event {
            WindowEvent::Resized(new_size) => {
                if let Some(renderer) = &mut self.renderer {
                    renderer.resize(*new_size);
                }
                self.needs_redraw = true;
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                self.needs_redraw = true;
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.last_cursor_pos = Some(*position);
                if let Some(window) = &self.window
                    && let Some(dir) = hit_test_resize_border(window, *position)
                {
                    window.set_cursor(resize_direction_cursor(dir));
                }
                let lx = (position.x as f32) / scale_factor.max(0.5);
                let ly = (position.y as f32) / scale_factor.max(0.5);
                if let Some(split_rect) = self.split_viewport_rect
                    && split_rect.contains(egui::pos2(lx, ly))
                {
                    let split_host = self.manager.split_host();
                    self.input.handle_cursor_moved(
                        *position,
                        scale_factor,
                        split_rect,
                        split_host.as_ref(),
                    );
                } else {
                    let host = self.manager.active_host();
                    self.input.handle_cursor_moved(
                        *position,
                        scale_factor,
                        self.viewport_rect,
                        host.as_ref(),
                    );
                }
            }
            WindowEvent::CursorLeft { .. } => {
                self.last_cursor_pos = None;
                let host = self.manager.active_host();
                self.input
                    .handle_cursor_left(self.viewport_rect, host.as_ref());
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if *state == winit::event::ElementState::Pressed
                    && *button == winit::event::MouseButton::Left
                    && let (Some(window), Some(pos)) = (&self.window, self.last_cursor_pos)
                    && let Some(dir) = hit_test_resize_border(window, pos)
                {
                    let _ = window.drag_resize_window(dir);
                    return;
                }
                if egui_consumed
                    && (self.manager.command_palette_open
                        || self.manager.find_open
                        || self.manager.context_menu.is_some()
                        || self.manager.history_open
                        || self.manager.settings_open
                        || self.manager.url_bar_focused)
                {
                    self.needs_redraw = true;
                    return;
                }
                // Clicking inside the split pane activates it so it receives focus & input
                if *state == winit::event::ElementState::Pressed
                    && let (Some(split_rect), Some(pos)) =
                        (self.split_viewport_rect, self.last_cursor_pos)
                {
                    let lx = (pos.x as f32) / scale_factor.max(0.5);
                    let ly = (pos.y as f32) / scale_factor.max(0.5);
                    if split_rect.contains(egui::pos2(lx, ly)) {
                        self.manager.activate_split_pane();
                        self.needs_redraw = true;
                        return;
                    }
                }
                let host = self.manager.active_host();
                let in_viewport = self.input.handle_mouse_input(
                    *state,
                    *button,
                    self.viewport_rect,
                    host.as_ref(),
                );
                diag_log(&format!(
                    "MouseInput state={state:?} button={button:?} in_viewport={in_viewport}"
                ));
                if *state == winit::event::ElementState::Pressed {
                    if in_viewport {
                        if let Some(renderer) = &self.renderer {
                            renderer.unfocus_url_bar();
                        }
                        self.manager.url_bar_focused = false;
                        self.manager.find_bar_focused = false;
                        self.manager.history_open = false;
                        self.manager.settings_open = false;
                        self.manager.context_menu = None;
                        if self.manager.command_palette_open {
                            self.manager.close_command_palette();
                        }
                        self.manager.viewport_focused = true;
                        self.needs_redraw = true;
                    } else {
                        self.manager.viewport_focused = false;
                        if let Some(host) = host.as_ref() {
                            host.set_focus(0);
                        }
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if let (Some(split_rect), Some(pos)) =
                    (self.split_viewport_rect, self.last_cursor_pos)
                    && split_rect.contains(egui::pos2(
                        (pos.x as f32) / scale_factor.max(0.5),
                        (pos.y as f32) / scale_factor.max(0.5),
                    ))
                {
                    let split_host = self.manager.split_host();
                    self.input.handle_mouse_wheel(
                        *delta,
                        scale_factor,
                        split_rect,
                        split_host.as_ref(),
                    );
                } else {
                    let host = self.manager.active_host();
                    self.input.handle_mouse_wheel(
                        *delta,
                        scale_factor,
                        self.viewport_rect,
                        host.as_ref(),
                    );
                }
            }
            WindowEvent::KeyboardInput {
                event: key_event,
                is_synthetic: false,
                ..
            } => {
                diag_log(&format!(
                    "Key state={:?} key={:?} text={:?} url_focused={} vp_focused={}",
                    key_event.state,
                    key_event.logical_key,
                    key_event.text,
                    self.manager.url_bar_focused,
                    self.manager.viewport_focused
                ));
                if self.manager.viewport_focused
                    && !self.manager.url_bar_focused
                    && !self.manager.find_bar_focused
                    && !self.manager.palette_focused
                    && let Some(host) = self.manager.active_host()
                {
                    self.input.handle_key_event(key_event, &host);
                }
            }
            WindowEvent::Ime(ime) => {
                diag_log(&format!(
                    "Ime {ime:?} url_focused={} vp_focused={}",
                    self.manager.url_bar_focused, self.manager.viewport_focused
                ));
            }
            WindowEvent::RedrawRequested => {
                if let (Some(window), Some(renderer)) = (&self.window, &mut self.renderer) {
                    let frame_out = renderer.render(window.as_ref(), &mut self.manager);
                    self.viewport_rect = frame_out.viewport_rect;
                    self.split_viewport_rect = frame_out.split_viewport_rect;
                    self.pointer_in_viewport = frame_out.pointer_in_viewport;
                    if self.viewport_rect.is_positive() {
                        let pw = self.viewport_rect.width().round().max(1.0) as u32;
                        let ph = self.viewport_rect.height().round().max(1.0) as u32;
                        let split_sz = self.split_viewport_rect.and_then(|r| {
                            r.is_positive()
                                .then(|| (r.width().round().max(1.0) as u32, r.height().round().max(1.0) as u32))
                        });
                        self.manager.update_pane_sizes((pw, ph), split_sz, scale_factor);
                    }
                    if !frame_out.actions.is_empty() {
                        diag_log(&format!("UiActions: {:?}", frame_out.actions));
                        self.apply_ui_actions(event_loop, frame_out.actions);
                        self.needs_redraw = true;
                    }
                    if frame_out.repaint_after.is_zero() {
                        self.needs_redraw = true;
                        self.egui_repaint_at = None;
                    } else if frame_out.repaint_after < Duration::from_secs(3600) {
                        self.egui_repaint_at = Some(Instant::now() + frame_out.repaint_after);
                    } else {
                        self.egui_repaint_at = None;
                    }
                }
            }
            _ => {}
        }

        if egui_repaint {
            self.needs_redraw = true;
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        if self.egui_repaint_at.is_some_and(|deadline| now >= deadline) {
            self.egui_repaint_at = None;
            self.needs_redraw = true;
        }

        let mut next_wake = now + Duration::from_millis(8);
        if let Some(deadline) = self.egui_repaint_at
            && deadline < next_wake
        {
            next_wake = deadline;
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(next_wake));

        if let Some(window) = &self.window
            && clear_pending_wm_paint(window)
        {
            self.needs_redraw = true;
        }

        let pump_start = Instant::now();
        {
            let _guard = CefPumpGuard::enter();
            cef::do_message_loop_work();
        }
        let pump_elapsed = pump_start.elapsed();
        if pump_elapsed > Duration::from_millis(50) {
            diag_log(&format!("Slow cef::do_message_loop_work: {pump_elapsed:?}"));
        }
        if take_paint_during_cef_pump() {
            self.needs_redraw = true;
        }

        let prev_tabs = self.manager.tabs.len();
        let prev_url = self.manager.active_tab().map(|t| t.url.clone());
        let prev_title = self.manager.active_tab().map(|t| t.title.clone());
        let poll = self.manager.poll_events();
        let cur_url = self.manager.active_tab().map(|t| t.url.clone());
        let cur_title = self.manager.active_tab().map(|t| t.title.clone());
        if self.manager.tabs.len() != prev_tabs || cur_url != prev_url || cur_title != prev_title {
            diag_log(&format!(
                "State tabs={} active={} title={:?} url={:?}",
                self.manager.tabs.len(),
                self.manager.active_index,
                cur_title,
                cur_url
            ));
        }

        if let Some(fullscreen) = poll.fullscreen_changed
            && let Some(window) = &self.window
        {
            if fullscreen {
                window.set_fullscreen(Some(Fullscreen::Borderless(None)));
            } else {
                window.set_fullscreen(None);
            }
        }

        if let Some(renderer) = &mut self.renderer {
            for tab_id in poll.closed_tab_ids {
                renderer.remove_tab_texture(tab_id);
            }
        }

        if poll.cursor_changed
            && self.pointer_in_viewport
            && let Some(window) = &self.window
        {
            window.set_cursor(self.manager.active_cursor());
        }

        if poll.needs_redraw || self.needs_redraw {
            self.needs_redraw = false;
            if let Some(window) = &self.window {
                window.request_redraw();
            }
        }
    }
}

fn load_neoweb_icon() -> Option<Icon> {
    let img = image::load_from_memory(NEOWEB_ICON_PNG).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    Icon::from_rgba(img.into_raw(), w, h).ok()
}

fn reveal_file_in_explorer(path: &str) {
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer.exe")
            .arg(format!("/select,{path}"))
            .spawn();
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = path;
    }
}

fn hit_test_resize_border(
    window: &Window,
    pos: winit::dpi::PhysicalPosition<f64>,
) -> Option<ResizeDirection> {
    if window.is_maximized() {
        return None;
    }
    let size = window.inner_size();
    let w = size.width as f64;
    let h = size.height as f64;
    let border = 6.0 * window.scale_factor();

    let left = pos.x < border;
    let right = pos.x >= w - border;
    let top = pos.y < border;
    let bottom = pos.y >= h - border;

    match (left, right, top, bottom) {
        (true, _, true, _) => Some(ResizeDirection::NorthWest),
        (_, true, true, _) => Some(ResizeDirection::NorthEast),
        (true, _, _, true) => Some(ResizeDirection::SouthWest),
        (_, true, _, true) => Some(ResizeDirection::SouthEast),
        (true, _, _, _) => Some(ResizeDirection::West),
        (_, true, _, _) => Some(ResizeDirection::East),
        (_, _, true, _) => Some(ResizeDirection::North),
        (_, _, _, true) => Some(ResizeDirection::South),
        _ => None,
    }
}

fn resize_direction_cursor(dir: ResizeDirection) -> CursorIcon {
    match dir {
        ResizeDirection::North | ResizeDirection::South => CursorIcon::NsResize,
        ResizeDirection::East | ResizeDirection::West => CursorIcon::EwResize,
        ResizeDirection::NorthWest | ResizeDirection::SouthEast => CursorIcon::NwseResize,
        ResizeDirection::NorthEast | ResizeDirection::SouthWest => CursorIcon::NeswResize,
    }
}

#[cfg(target_os = "windows")]
mod win32_guard {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use winit::window::Window;

    #[repr(C)]
    struct WinMsg {
        hwnd: *mut c_void,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        pt_x: i32,
        pt_y: i32,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn PeekMessageW(
            lp_msg: *mut WinMsg,
            hwnd: *mut c_void,
            msg_filter_min: u32,
            msg_filter_max: u32,
            remove_msg: u32,
        ) -> i32;
        fn RedrawWindow(
            hwnd: *mut c_void,
            lprc_update: *const c_void,
            hrgn_update: *mut c_void,
            flags: u32,
        ) -> i32;
        fn SetWindowLongPtrW(hwnd: *mut c_void, index: i32, new_long: isize) -> isize;
        fn CallWindowProcW(
            prev_wnd_func: isize,
            hwnd: *mut c_void,
            msg: u32,
            wparam: usize,
            lparam: isize,
        ) -> isize;
        fn DefWindowProcW(
            hwnd: *mut c_void,
            msg: u32,
            wparam: usize,
            lparam: isize,
        ) -> isize;
    }

    const GWLP_WNDPROC: i32 = -4;
    const WM_PAINT: u32 = 0x000F;
    const WM_MOUSELEAVE: u32 = 0x02A3;
    const PM_NOREMOVE: u32 = 0x0000;
    const RDW_VALIDATE: u32 = 0x0008;
    const RDW_NOINTERNALPAINT: u32 = 0x0010;

    static ORIG_WNDPROC: AtomicIsize = AtomicIsize::new(0);
    static IN_CEF_PUMP: AtomicBool = AtomicBool::new(false);
    static PAINT_DURING_CEF_PUMP: AtomicBool = AtomicBool::new(false);
    static IGNORE_MOUSELEAVE: AtomicBool = AtomicBool::new(false);

    unsafe extern "system" fn browser_wndproc(
        hwnd: *mut c_void,
        msg: u32,
        wparam: usize,
        lparam: isize,
    ) -> isize {
        if msg == WM_PAINT && IN_CEF_PUMP.load(Ordering::Acquire) {
            PAINT_DURING_CEF_PUMP.store(true, Ordering::Release);
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }
        if msg == WM_MOUSELEAVE && IGNORE_MOUSELEAVE.load(Ordering::Relaxed) {
            return 0;
        }
        let orig = ORIG_WNDPROC.load(Ordering::Acquire);
        if orig != 0 {
            unsafe { CallWindowProcW(orig, hwnd, msg, wparam, lparam) }
        } else {
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
    }

    pub fn install(window: &Window) {
        IGNORE_MOUSELEAVE.store(
            std::env::var_os("BROWSER_IGNORE_MOUSELEAVE").is_some(),
            Ordering::Relaxed,
        );
        let Ok(handle) = window.window_handle() else {
            return;
        };
        let RawWindowHandle::Win32(win32) = handle.as_raw() else {
            return;
        };
        let hwnd = win32.hwnd.get() as *mut c_void;
        let prev = unsafe {
            SetWindowLongPtrW(
                hwnd,
                GWLP_WNDPROC,
                browser_wndproc as *const () as usize as isize,
            )
        };
        if prev != 0 {
            ORIG_WNDPROC.store(prev, Ordering::Release);
        }
    }

    pub struct CefPumpGuard;

    impl CefPumpGuard {
        pub fn enter() -> Self {
            IN_CEF_PUMP.store(true, Ordering::Release);
            Self
        }
    }

    impl Drop for CefPumpGuard {
        fn drop(&mut self) {
            IN_CEF_PUMP.store(false, Ordering::Release);
        }
    }

    pub fn take_paint_during_cef_pump() -> bool {
        PAINT_DURING_CEF_PUMP.swap(false, Ordering::AcqRel)
    }

    /// Clears any queued `WM_PAINT` / `RDW_INTERNALPAINT` on Windows before calling
    /// `cef::do_message_loop_work()` inside `about_to_wait`, preserving redraw intent.
    pub fn clear_pending_wm_paint(window: &Window) -> bool {
        let Ok(handle) = window.window_handle() else {
            return false;
        };
        let RawWindowHandle::Win32(win32) = handle.as_raw() else {
            return false;
        };
        let hwnd = win32.hwnd.get() as *mut c_void;
        let mut msg = WinMsg {
            hwnd: std::ptr::null_mut(),
            message: 0,
            wparam: 0,
            lparam: 0,
            time: 0,
            pt_x: 0,
            pt_y: 0,
        };
        unsafe {
            let had_paint = PeekMessageW(&mut msg, hwnd, WM_PAINT, WM_PAINT, PM_NOREMOVE) != 0;
            if had_paint {
                RedrawWindow(
                    hwnd,
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    RDW_VALIDATE | RDW_NOINTERNALPAINT,
                );
            }
            had_paint
        }
    }
}

#[cfg(target_os = "windows")]
use win32_guard::{
    CefPumpGuard, clear_pending_wm_paint, install as install_win32_wndproc_guard,
    take_paint_during_cef_pump,
};

#[cfg(not(target_os = "windows"))]
struct CefPumpGuard;
#[cfg(not(target_os = "windows"))]
impl CefPumpGuard {
    fn enter() -> Self {
        Self
    }
}
#[cfg(not(target_os = "windows"))]
fn install_win32_wndproc_guard(_window: &Window) {}
#[cfg(not(target_os = "windows"))]
fn take_paint_during_cef_pump() -> bool {
    false
}
#[cfg(not(target_os = "windows"))]
fn clear_pending_wm_paint(_window: &Window) -> bool {
    false
}

fn diag_log(msg: &str) {
    static LOG_PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
    let Some(path) = LOG_PATH
        .get_or_init(|| std::env::var_os("BROWSER_DIAG_LOG").map(PathBuf::from))
        .as_ref()
    else {
        return;
    };
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "{msg}");
    }
}

fn resolve_cache_dir() -> String {
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
        let cache_dir = PathBuf::from(local_app_data)
            .join("NeoWeb")
            .join("UserData")
            .join("cef_cache");
        if std::fs::create_dir_all(&cache_dir).is_ok() {
            return cache_dir.to_string_lossy().into_owned();
        }
    }
    let base = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|p| p.to_path_buf()))
        .unwrap_or_else(std::env::temp_dir);
    let cache_dir = base.join("cef_cache");
    if std::fs::create_dir_all(&cache_dir).is_ok() {
        return cache_dir.to_string_lossy().into_owned();
    }
    let fallback = std::env::temp_dir().join("cef_rust_browser_cache");
    let _ = std::fs::create_dir_all(&fallback);
    fallback.to_string_lossy().into_owned()
}

fn main() {
    // CEF API version handshake must precede any CEF API call.
    let _ = cef::api_hash(cef::sys::CEF_API_VERSION_LAST, 0);

    // CEF multi-process sub-process entry: must run before any GUI/rendering initialization.
    let args = cef::args::Args::new();
    let exit_code = cef::execute_process(Some(args.as_main_args()), None, std::ptr::null_mut());
    if exit_code >= 0 {
        std::process::exit(exit_code);
    }

    let cache_dir = resolve_cache_dir();
    let settings = Settings {
        no_sandbox: 1,
        windowless_rendering_enabled: 1,
        external_message_pump: 1,
        persist_session_cookies: 1,
        root_cache_path: CefString::from(cache_dir.as_str()),
        ..Default::default()
    };

    let initialized = cef::initialize(
        Some(args.as_main_args()),
        Some(&settings),
        None,
        std::ptr::null_mut(),
    );
    assert_ne!(initialized, 0, "Failed to initialize CEF");

    let event_loop = EventLoop::new().expect("Failed to create winit EventLoop");
    {
        let mut app = BrowserApp::new();
        event_loop
            .run_app(&mut app)
            .expect("Event loop terminated with error");
        app.manager.close_all();
    }

    // Pump remaining close callbacks and release all CEF objects before shutdown.
    for _ in 0..10 {
        cef::do_message_loop_work();
    }
    cef::shutdown();
}
