use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use cef::{
    Browser, BrowserSettings, CefString, ImplBrowser, ImplBrowserHost, ImplFrame,
    PaintElementType, WindowInfo, browser_host_create_browser,
};
use serde::{Deserialize, Serialize};
use winit::window::CursorIcon;

use crate::handlers::TabClient;
use crate::storage::{self, AppSettings, HistoryEntry, SearchEngine};
use crate::updater::AutoUpdater;

/// Built-in NeoWeb Workspaces: `(label, [r, g, b])`.
pub const WORKSPACES: [(&str, [u8; 3]); 3] = [
    ("Personal", [86, 152, 255]),
    ("Work", [168, 85, 247]),
    ("Dev", [52, 211, 153]),
];

/// Unique identifier for a browser tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TabId(pub u64);

/// Logical viewport dimensions and monitor DPI scale factor shared with CEF's `RenderHandler`.
#[derive(Debug, Clone, Copy)]
pub struct ViewportMetrics {
    pub width: u32,
    pub height: u32,
    pub scale_factor: f32,
}

impl Default for ViewportMetrics {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 720,
            scale_factor: 1.0,
        }
    }
}

/// Frame payload produced by CEF off-screen rendering.
pub enum OsrFrameData {
    CpuBgra {
        pixels: Vec<u8>,
        width: u32,
        height: u32,
    },
}

/// Thread-safe per-tab frame buffer updated from CEF's `on_paint` callback.
#[derive(Default)]
pub struct OsrFrameBuffer {
    pub frame: Option<OsrFrameData>,
    pub dirty: bool,
    pub generation: u64,
}

impl OsrFrameBuffer {
    /// Copies a full-view BGRA pixel buffer from CEF and marks the frame dirty for GPU upload.
    pub fn update_cpu_bgra(&mut self, data: &[u8], width: u32, height: u32) {
        let expected_len = (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4);
        if expected_len == 0 || data.len() < expected_len {
            return;
        }

        match &mut self.frame {
            Some(OsrFrameData::CpuBgra {
                pixels,
                width: existing_w,
                height: existing_h,
            }) => {
                pixels.resize(expected_len, 0);
                pixels.copy_from_slice(&data[..expected_len]);
                *existing_w = width;
                *existing_h = height;
            }
            None => {
                self.frame = Some(OsrFrameData::CpuBgra {
                    pixels: data[..expected_len].to_vec(),
                    width,
                    height,
                });
            }
        }

        self.dirty = true;
        self.generation = self.generation.wrapping_add(1);
    }
}

/// State of an active or completed file download.
#[derive(Debug, Clone)]
pub struct DownloadEntry {
    pub id: u32,
    pub filename: String,
    pub full_path: String,
    pub received_bytes: i64,
    #[allow(dead_code)]
    pub total_bytes: i64,
    pub percent: i32,
    pub is_complete: bool,
    pub is_canceled: bool,
}

/// Custom right-click context menu state emitted from CEF's `ContextMenuHandler`.
#[derive(Debug, Clone)]
pub struct ContextMenuState {
    pub viewport_pos: (f32, f32),
    pub link_url: Option<String>,
    pub selection_text: Option<String>,
    pub page_url: String,
}

/// An autocomplete suggestion shown beneath the omnibox.
#[derive(Debug, Clone)]
pub struct AutocompleteItem {
    pub title: String,
    pub url: String,
    pub is_bookmark: bool,
}

/// Events emitted from CEF handler callbacks to the main event loop.
pub enum BrowserEvent {
    BrowserCreated {
        tab_id: TabId,
        browser: Browser,
    },
    BeforeClose {
        tab_id: TabId,
    },
    OpenPopup {
        target_url: String,
    },
    TitleChanged {
        tab_id: TabId,
        title: String,
    },
    AddressChanged {
        tab_id: TabId,
        url: String,
    },
    LoadingStateChanged {
        tab_id: TabId,
        is_loading: bool,
        can_go_back: bool,
        can_go_forward: bool,
    },
    CursorChanged {
        tab_id: TabId,
        cursor: CursorIcon,
    },
    FrameUpdated {
        tab_id: TabId,
    },
    FaviconUrlChanged {
        tab_id: TabId,
        url: String,
    },
    FaviconLoaded {
        tab_id: TabId,
        rgba: Vec<u8>,
        width: u32,
        height: u32,
    },
    FullscreenChanged {
        tab_id: TabId,
        fullscreen: bool,
    },
    FindResult {
        tab_id: TabId,
        count: i32,
        active_ordinal: i32,
    },
    DownloadUpdated(DownloadEntry),
    ShowContextMenu {
        tab_id: TabId,
        menu: ContextMenuState,
    },
    StatusMessage {
        tab_id: TabId,
        text: String,
    },
    AdBlocked,
}

/// State associated with a single browser tab.
pub struct Tab {
    pub id: TabId,
    pub title: String,
    pub url: String,
    pub is_loading: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub is_muted: bool,
    pub pinned: bool,
    pub workspace_id: usize,
    pub zoom_level: f64,
    pub favicon_url: Option<String>,
    pub favicon_rgba: Option<(Vec<u8>, u32, u32)>,
    pub favicon_dirty: bool,
    pub find_count: i32,
    pub find_active_ordinal: i32,
    pub browser: Option<Browser>,
    pub viewport: Arc<Mutex<ViewportMetrics>>,
    pub frame_buffer: Arc<Mutex<OsrFrameBuffer>>,
    pub cursor: CursorIcon,
}

/// A saved quick-access bookmark shown in the bookmarks bar.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Bookmark {
    pub title: String,
    pub url: String,
}

/// Summary of state changes processed during a single `BrowserManager::poll_events` call.
#[derive(Default)]
pub struct PollResult {
    pub needs_redraw: bool,
    pub cursor_changed: bool,
    pub closed_tab_ids: Vec<TabId>,
    pub fullscreen_changed: Option<bool>,
}

/// Manages open browser tabs, split view, history, settings, downloads, find, zoom, and CEF events.
pub struct BrowserManager {
    pub tabs: Vec<Tab>,
    pub active_index: usize,
    pub active_workspace: usize,
    pub split_tab_id: Option<TabId>,
    pub split_ratio: f32,
    next_tab_id: u64,
    event_tx: mpsc::Sender<BrowserEvent>,
    event_rx: mpsc::Receiver<BrowserEvent>,
    pub url_input: String,
    pub url_bar_focused: bool,
    pub focus_url_bar_requested: bool,
    pub viewport_focused: bool,
    pub bookmarks: Vec<Bookmark>,
    pub history: Vec<HistoryEntry>,
    pub settings: AppSettings,
    pub recently_closed: Vec<String>,
    pub find_open: bool,
    pub find_query: String,
    pub focus_find_requested: bool,
    pub find_bar_focused: bool,
    pub command_palette_open: bool,
    pub command_palette_query: String,
    pub command_palette_selected: usize,
    pub focus_palette_requested: bool,
    pub palette_focused: bool,
    pub toast: Option<(String, Option<String>, Instant)>,
    pub status_message: String,
    pub history_open: bool,
    pub history_filter: String,
    pub settings_open: bool,
    pub is_fullscreen: bool,
    pub downloads: Vec<DownloadEntry>,
    pub context_menu: Option<ContextMenuState>,
    pub adblock_enabled: Arc<AtomicBool>,
    pub blocked_ads_count: Arc<AtomicU64>,
    pub updater: AutoUpdater,
    last_viewport_size: (u32, u32),
    last_split_size: (u32, u32),
    last_scale_factor: f32,
    session_dirty: bool,
    history_dirty: bool,
}

impl BrowserManager {
    pub fn new() -> Self {
        let (event_tx, event_rx) = mpsc::channel();
        let bookmarks = storage::load_bookmarks();
        let history = storage::load_history();
        let settings = storage::load_settings();
        let adblock_on = settings.adblock_enabled;
        let updater = AutoUpdater::new();
        if settings.auto_check_updates {
            updater.check_for_updates(Some(Duration::from_secs(3)));
        }

        Self {
            tabs: Vec::new(),
            active_index: 0,
            active_workspace: 0,
            split_tab_id: None,
            split_ratio: 0.5,
            next_tab_id: 1,
            event_tx,
            event_rx,
            url_input: String::new(),
            url_bar_focused: false,
            focus_url_bar_requested: false,
            viewport_focused: true,
            bookmarks,
            history,
            settings,
            recently_closed: Vec::new(),
            find_open: false,
            find_query: String::new(),
            focus_find_requested: false,
            find_bar_focused: false,
            command_palette_open: false,
            command_palette_query: String::new(),
            command_palette_selected: 0,
            focus_palette_requested: false,
            palette_focused: false,
            toast: None,
            status_message: String::new(),
            history_open: false,
            history_filter: String::new(),
            settings_open: false,
            is_fullscreen: false,
            downloads: Vec::new(),
            context_menu: None,
            adblock_enabled: Arc::new(AtomicBool::new(adblock_on)),
            blocked_ads_count: Arc::new(AtomicU64::new(0)),
            updater,
            last_viewport_size: (1280, 720),
            last_split_size: (640, 720),
            last_scale_factor: 1.0,
            session_dirty: false,
            history_dirty: false,
        }
    }

    /// Restores the saved session if available, otherwise opens the built-in NeoWeb New Tab page.
    pub fn restore_or_open_initial(&mut self, viewport_size: (u32, u32), scale_factor: f32) {
        if let Some(session) = storage::load_session() {
            self.adblock_enabled
                .store(session.adblock_enabled, Ordering::Relaxed);
            self.settings.adblock_enabled = session.adblock_enabled;
            self.active_workspace = session.active_workspace.min(WORKSPACES.len() - 1);
            let target_active = session
                .active_index
                .min(session.tabs.len().saturating_sub(1));
            for (i, url) in session.tabs.iter().enumerate() {
                let ws = session
                    .tab_workspaces
                    .get(i)
                    .copied()
                    .unwrap_or(0)
                    .min(WORKSPACES.len() - 1);
                let prev_ws = self.active_workspace;
                self.active_workspace = ws;
                self.create_tab(url, viewport_size, scale_factor);
                self.active_workspace = prev_ws;
                if let Some(tab) = self.tabs.last_mut() {
                    tab.pinned = session.tab_pinned.get(i).copied().unwrap_or(false);
                }
            }
            if !self.tabs.is_empty() {
                self.switch_tab(target_active);
            }
            self.session_dirty = false;
        } else {
            self.create_tab(storage::NEWTAB_SENTINEL, viewport_size, scale_factor);
        }
    }

    pub fn persist_session(&mut self) {
        let urls: Vec<String> = self
            .tabs
            .iter()
            .map(|t| {
                if storage::is_newtab_url(&t.url) {
                    storage::NEWTAB_SENTINEL.to_owned()
                } else {
                    t.url.clone()
                }
            })
            .collect();
        let pinned: Vec<bool> = self.tabs.iter().map(|t| t.pinned).collect();
        let workspaces: Vec<usize> = self.tabs.iter().map(|t| t.workspace_id).collect();
        storage::save_session(
            &urls,
            self.active_index,
            self.adblock_enabled.load(Ordering::Relaxed),
            &pinned,
            &workspaces,
            self.active_workspace,
        );
        self.session_dirty = false;
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active_index)
    }

    pub fn split_tab(&self) -> Option<&Tab> {
        let split_id = self.split_tab_id?;
        let active_id = self.active_tab().map(|t| t.id);
        if active_id == Some(split_id) {
            return None;
        }
        self.tabs.iter().find(|t| t.id == split_id)
    }

    pub fn split_tab_index(&self) -> Option<usize> {
        let split_id = self.split_tab_id?;
        let idx = self.tabs.iter().position(|t| t.id == split_id)?;
        if idx == self.active_index {
            None
        } else {
            Some(idx)
        }
    }

    pub fn active_browser(&self) -> Option<&Browser> {
        self.active_tab().and_then(|tab| tab.browser.as_ref())
    }

    pub fn active_host(&self) -> Option<cef::BrowserHost> {
        self.active_browser().and_then(ImplBrowser::host)
    }

    pub fn split_host(&self) -> Option<cef::BrowserHost> {
        self.split_tab()
            .and_then(|tab| tab.browser.as_ref())
            .and_then(ImplBrowser::host)
    }

    pub fn active_cursor(&self) -> CursorIcon {
        self.active_tab()
            .map(|tab| tab.cursor)
            .unwrap_or(CursorIcon::Default)
    }

    pub fn is_adblock_enabled(&self) -> bool {
        self.adblock_enabled.load(Ordering::Relaxed)
    }

    pub fn blocked_ads(&self) -> u64 {
        self.blocked_ads_count.load(Ordering::Relaxed)
    }

    pub fn toggle_adblock(&mut self) {
        let next = !self.is_adblock_enabled();
        self.adblock_enabled.store(next, Ordering::Relaxed);
        self.settings.adblock_enabled = next;
        storage::save_settings(&self.settings);
        self.session_dirty = true;
    }

    pub fn set_search_engine(&mut self, engine: SearchEngine) {
        self.settings.search_engine = engine;
        storage::save_settings(&self.settings);
    }

    pub fn toggle_bookmarks_bar(&mut self) {
        self.settings.show_bookmarks_bar = !self.settings.show_bookmarks_bar;
        storage::save_settings(&self.settings);
    }

    pub fn toggle_vertical_tabs(&mut self) {
        self.settings.vertical_tabs = !self.settings.vertical_tabs;
        storage::save_settings(&self.settings);
    }

    pub fn clear_history(&mut self) {
        self.history.clear();
        storage::save_history(&self.history);
        self.history_dirty = false;
    }

    fn record_history(&mut self, url: &str, title: &str) {
        if url.is_empty()
            || storage::is_newtab_url(url)
            || url.starts_with("about:")
            || url.starts_with("file://")
        {
            return;
        }
        let now = storage::now_unix_secs();
        if let Some(existing) = self.history.iter_mut().find(|h| h.url == url) {
            existing.visits = existing.visits.saturating_add(1);
            existing.last_visited = now;
            if !title.is_empty() && title != "New Tab" {
                existing.title = title.to_owned();
            }
        } else {
            let label = if title.is_empty() || title == "New Tab" {
                host_label_from_url(url)
            } else {
                title.to_owned()
            };
            self.history.push(HistoryEntry {
                url: url.to_owned(),
                title: label,
                visits: 1,
                last_visited: now,
            });
            if self.history.len() > 500 {
                self.history.sort_by_key(|h| std::cmp::Reverse(h.last_visited));
                self.history.truncate(500);
            }
        }
        self.history_dirty = true;
    }

    /// Returns up to 6 autocomplete suggestions matching `query` across bookmarks and history.
    pub fn autocomplete_suggestions(&self, query: &str) -> Vec<AutocompleteItem> {
        let q = query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return Vec::new();
        }

        let mut results = Vec::new();
        let mut seen = std::collections::HashSet::new();

        for bm in &self.bookmarks {
            if (bm.title.to_ascii_lowercase().contains(&q)
                || bm.url.to_ascii_lowercase().contains(&q))
                && seen.insert(bm.url.clone())
            {
                results.push(AutocompleteItem {
                    title: bm.title.clone(),
                    url: bm.url.clone(),
                    is_bookmark: true,
                });
                if results.len() >= 6 {
                    return results;
                }
            }
        }

        let mut hist_matches: Vec<&HistoryEntry> = self
            .history
            .iter()
            .filter(|h| {
                h.title.to_ascii_lowercase().contains(&q)
                    || h.url.to_ascii_lowercase().contains(&q)
            })
            .collect();
        hist_matches.sort_by(|a, b| {
            b.visits
                .cmp(&a.visits)
                .then(b.last_visited.cmp(&a.last_visited))
        });

        for h in hist_matches {
            if seen.insert(h.url.clone()) {
                results.push(AutocompleteItem {
                    title: h.title.clone(),
                    url: h.url.clone(),
                    is_bookmark: false,
                });
                if results.len() >= 6 {
                    break;
                }
            }
        }

        results
    }

    pub fn is_active_bookmarked(&self) -> bool {
        let Some(tab) = self.active_tab() else {
            return false;
        };
        if storage::is_newtab_url(&tab.url) {
            return false;
        }
        let current = tab.url.trim_end_matches('/');
        self.bookmarks
            .iter()
            .any(|b| b.url.trim_end_matches('/') == current)
    }

    pub fn toggle_bookmark_active(&mut self) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        if storage::is_newtab_url(&tab.url) {
            return;
        }
        let url = tab.url.clone();
        let title = if tab.title.is_empty() || tab.title == "New Tab" {
            host_label_from_url(&url)
        } else {
            tab.title.clone()
        };
        let current = url.trim_end_matches('/');
        if let Some(pos) = self
            .bookmarks
            .iter()
            .position(|b| b.url.trim_end_matches('/') == current)
        {
            self.bookmarks.remove(pos);
        } else {
            self.bookmarks.push(Bookmark { title, url });
        }
        storage::save_bookmarks(&self.bookmarks);
    }

    /// Toggles side-by-side Split View (`Ctrl+\`).
    pub fn toggle_split_view(&mut self, viewport_size: (u32, u32), scale_factor: f32) {
        if self.split_tab_id.is_some() {
            // Closing split view: hide the secondary tab
            if let Some(host) = self.split_host() {
                host.was_hidden(1);
            }
            self.split_tab_id = None;
            return;
        }

        let Some(active_id) = self.active_tab().map(|t| t.id) else {
            return;
        };

        // Pick another existing tab if available, otherwise open a fresh New Tab as the split pane.
        let secondary_id = if let Some(other) = self.tabs.iter().find(|t| t.id != active_id) {
            other.id
        } else {
            let half_w = (viewport_size.0 / 2).max(100);
            let prev_active = self.active_index;
            let new_id = self.create_tab(storage::NEWTAB_SENTINEL, (half_w, viewport_size.1), scale_factor);
            // Keep original tab on the left as active, new tab on the right as split pane
            self.active_index = prev_active;
            if let Some(tab) = self.tabs.get(self.active_index) {
                self.url_input = if storage::is_newtab_url(&tab.url) {
                    String::new()
                } else {
                    tab.url.clone()
                };
            }
            new_id
        };

        self.split_tab_id = Some(secondary_id);
        self.sync_visible_tabs();
    }

    /// Focuses the split pane by swapping it to become the active tab while keeping Split View open.
    pub fn activate_split_pane(&mut self) {
        let Some(split_idx) = self.split_tab_index() else {
            return;
        };
        let Some(old_active_id) = self.active_tab().map(|t| t.id) else {
            return;
        };
        self.active_index = split_idx;
        self.split_tab_id = Some(old_active_id);
        if let Some(tab) = self.tabs.get(self.active_index)
            && !self.url_bar_focused
        {
            self.url_input = if storage::is_newtab_url(&tab.url) {
                String::new()
            } else {
                tab.url.clone()
            };
        }
        self.sync_visible_tabs();
    }

    fn sync_visible_tabs(&self) {
        let active_id = self.active_tab().map(|t| t.id);
        let split_id = self.split_tab_id;
        for tab in &self.tabs {
            let visible = Some(tab.id) == active_id || Some(tab.id) == split_id;
            if let Some(browser) = &tab.browser
                && let Some(host) = browser.host()
            {
                if visible {
                    host.was_hidden(0);
                    host.notify_screen_info_changed();
                    host.was_resized();
                    host.invalidate(PaintElementType::VIEW);
                } else {
                    host.was_hidden(1);
                }
            }
        }
    }

    /// Creates a new off-screen rendered browser tab and makes it active.
    pub fn create_tab(
        &mut self,
        raw_url: &str,
        viewport_size: (u32, u32),
        scale_factor: f32,
    ) -> TabId {
        let split_id = self.split_tab_id;
        if let Some(active) = self.active_tab()
            && Some(active.id) != split_id
            && let Some(host) = active.browser.as_ref().and_then(ImplBrowser::host)
        {
            host.was_hidden(1);
        }

        let tab_id = TabId(self.next_tab_id);
        self.next_tab_id += 1;

        let is_newtab = storage::is_newtab_url(raw_url);
        let load_url = if is_newtab {
            storage::newtab_file_url(self.settings.search_engine)
        } else {
            normalize_url(raw_url, self.settings.search_engine)
        };
        let display_url = if is_newtab {
            String::new()
        } else {
            load_url.clone()
        };

        let width = viewport_size.0.max(1);
        let height = viewport_size.1.max(1);
        let scale = scale_factor.max(0.5);

        self.last_viewport_size = (width, height);
        self.last_scale_factor = scale;

        let viewport = Arc::new(Mutex::new(ViewportMetrics {
            width,
            height,
            scale_factor: scale,
        }));
        let frame_buffer = Arc::new(Mutex::new(OsrFrameBuffer::default()));

        let tab = Tab {
            id: tab_id,
            title: String::from("New Tab"),
            url: load_url.clone(),
            is_loading: true,
            can_go_back: false,
            can_go_forward: false,
            is_muted: false,
            pinned: false,
            workspace_id: self.active_workspace,
            zoom_level: 0.0,
            favicon_url: None,
            favicon_rgba: None,
            favicon_dirty: false,
            find_count: 0,
            find_active_ordinal: 0,
            browser: None,
            viewport: Arc::clone(&viewport),
            frame_buffer: Arc::clone(&frame_buffer),
            cursor: CursorIcon::Default,
        };

        self.tabs.push(tab);
        self.active_index = self.tabs.len() - 1;
        self.url_input = display_url;
        self.context_menu = None;
        self.session_dirty = true;

        let window_info = WindowInfo::default().set_as_windowless(Default::default());
        let browser_settings = BrowserSettings {
            windowless_frame_rate: 60,
            ..Default::default()
        };
        let mut client = TabClient::create(
            tab_id,
            self.event_tx.clone(),
            viewport,
            frame_buffer,
            Arc::clone(&self.adblock_enabled),
            Arc::clone(&self.blocked_ads_count),
        );
        let cef_url = CefString::from(load_url.as_str());

        let created = browser_host_create_browser(
            Some(&window_info),
            Some(&mut client),
            Some(&cef_url),
            Some(&browser_settings),
            None,
            None,
        );
        if created == 0 {
            eprintln!("Failed to initiate CEF browser creation for tab {:?}", tab_id);
        }

        tab_id
    }

    /// Closes the tab at `index`. Returns the closed `TabId` if a tab was removed.
    pub fn close_tab(&mut self, index: usize) -> Option<TabId> {
        if index >= self.tabs.len() {
            return None;
        }

        let mut tab = self.tabs.remove(index);
        if self.split_tab_id == Some(tab.id) {
            self.split_tab_id = None;
        }
        if !tab.url.is_empty() && !storage::is_newtab_url(&tab.url) {
            self.recently_closed.push(tab.url.clone());
            if self.recently_closed.len() > 25 {
                self.recently_closed.remove(0);
            }
        }
        if let Some(browser) = tab.browser.take()
            && let Some(host) = browser.host()
        {
            host.close_browser(1);
        }

        if self.tabs.is_empty() {
            self.active_index = 0;
            self.url_input.clear();
            self.split_tab_id = None;
        } else {
            // Prefer staying in the closed tab's workspace if another tab exists there.
            let closed_ws = tab.workspace_id;
            if let Some(same_ws_idx) = self
                .tabs
                .iter()
                .enumerate()
                .filter(|(_, t)| t.workspace_id == closed_ws)
                .map(|(i, _)| i)
                .min_by_key(|&i| i.abs_diff(index.min(self.tabs.len() - 1)))
            {
                self.active_index = same_ws_idx;
            } else if self.active_index >= self.tabs.len() {
                self.active_index = self.tabs.len() - 1;
            } else if index < self.active_index {
                self.active_index = self.active_index.saturating_sub(1);
            }
            if let Some(active) = self.tabs.get(self.active_index) {
                self.active_workspace = active.workspace_id.min(WORKSPACES.len() - 1);
            }
            if self.active_tab().map(|t| t.id) == self.split_tab_id {
                self.split_tab_id = None;
            }
            self.activate_current_tab();
        }
        self.context_menu = None;
        self.session_dirty = true;

        Some(tab.id)
    }

    /// Reopens the most recently closed tab (`Ctrl+Shift+T`).
    pub fn reopen_closed_tab(&mut self, viewport_size: (u32, u32), scale_factor: f32) {
        if let Some(url) = self.recently_closed.pop() {
            self.create_tab(&url, viewport_size, scale_factor);
        }
    }

    /// Switches the active tab to `index`.
    pub fn switch_tab(&mut self, index: usize) {
        if index >= self.tabs.len() || index == self.active_index {
            return;
        }

        if self.tabs.get(index).map(|t| t.id) == self.split_tab_id {
            // Clicking the split tab swaps it into the active slot
            self.activate_split_pane();
            return;
        }

        let split_id = self.split_tab_id;
        if let Some(active) = self.active_tab()
            && Some(active.id) != split_id
            && let Some(host) = active.browser.as_ref().and_then(ImplBrowser::host)
        {
            host.was_hidden(1);
        }

        self.active_index = index;
        if let Some(tab) = self.tabs.get(index) {
            self.active_workspace = tab.workspace_id.min(WORKSPACES.len() - 1);
        }
        self.context_menu = None;
        self.activate_current_tab();
        self.session_dirty = true;
    }

    pub fn next_tab(&mut self) {
        let ws_indices: Vec<usize> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, t)| t.workspace_id == self.active_workspace)
            .map(|(i, _)| i)
            .collect();
        if ws_indices.len() > 1
            && let Some(pos) = ws_indices.iter().position(|&i| i == self.active_index)
        {
            let next = ws_indices[(pos + 1) % ws_indices.len()];
            self.switch_tab(next);
        }
    }

    pub fn prev_tab(&mut self) {
        let ws_indices: Vec<usize> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, t)| t.workspace_id == self.active_workspace)
            .map(|(i, _)| i)
            .collect();
        if ws_indices.len() > 1
            && let Some(pos) = ws_indices.iter().position(|&i| i == self.active_index)
        {
            let prev = if pos == 0 {
                ws_indices[ws_indices.len() - 1]
            } else {
                ws_indices[pos - 1]
            };
            self.switch_tab(prev);
        }
    }

    /// Switches to the Nth tab inside the active workspace (`Ctrl+1..9`; `8` = last tab).
    pub fn switch_workspace_tab(&mut self, slot: usize) {
        let ws_indices: Vec<usize> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, t)| t.workspace_id == self.active_workspace)
            .map(|(i, _)| i)
            .collect();
        if ws_indices.is_empty() {
            return;
        }
        let target = if slot == 8 {
            ws_indices[ws_indices.len() - 1]
        } else if let Some(&idx) = ws_indices.get(slot) {
            idx
        } else {
            return;
        };
        self.switch_tab(target);
    }

    /// Reorders tabs via drag-and-drop, keeping `active_index` pointing to the same tab.
    pub fn move_tab(&mut self, from: usize, to: usize) {
        if from >= self.tabs.len() || to >= self.tabs.len() || from == to {
            return;
        }
        let active_id = self.active_tab().map(|t| t.id);
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        if let Some(id) = active_id
            && let Some(new_idx) = self.tabs.iter().position(|t| t.id == id)
        {
            self.active_index = new_idx;
        }
        self.session_dirty = true;
    }

    pub fn toggle_mute_tab(&mut self, index: usize) {
        if let Some(tab) = self.tabs.get_mut(index) {
            tab.is_muted = !tab.is_muted;
            let mute = if tab.is_muted { 1 } else { 0 };
            if let Some(browser) = &tab.browser
                && let Some(host) = browser.host()
            {
                host.set_audio_muted(mute);
            }
        }
    }

    pub fn toggle_mute_active(&mut self) {
        self.toggle_mute_tab(self.active_index);
    }

    fn activate_current_tab(&mut self) {
        if let Some(tab) = self.tabs.get(self.active_index) {
            if !self.url_bar_focused {
                self.url_input = if storage::is_newtab_url(&tab.url) {
                    String::new()
                } else {
                    tab.url.clone()
                };
            }
            if let Ok(mut vp) = tab.viewport.lock() {
                vp.width = self.last_viewport_size.0.max(1);
                vp.height = self.last_viewport_size.1.max(1);
                vp.scale_factor = self.last_scale_factor.max(0.5);
            }
        }
        self.sync_visible_tabs();
    }

    /// Navigates the active tab to the given URL or search-normalized address.
    pub fn navigate_active(&mut self, raw_url: &str) {
        let is_newtab = storage::is_newtab_url(raw_url);
        let url = if is_newtab {
            storage::newtab_file_url(self.settings.search_engine)
        } else {
            normalize_url(raw_url, self.settings.search_engine)
        };
        self.url_input = if is_newtab {
            String::new()
        } else {
            url.clone()
        };
        self.context_menu = None;
        self.history_open = false;
        self.settings_open = false;

        if let Some(tab) = self.tabs.get_mut(self.active_index) {
            tab.url = url.clone();
            tab.favicon_url = None;
            tab.favicon_rgba = None;
            tab.favicon_dirty = true;
            if let Some(browser) = &tab.browser
                && let Some(frame) = browser.main_frame()
            {
                let cef_url = CefString::from(url.as_str());
                frame.load_url(Some(&cef_url));
            }
        }
        self.session_dirty = true;
    }

    pub fn go_back(&self) {
        if let Some(browser) = self.active_browser()
            && browser.can_go_back() != 0
        {
            browser.go_back();
        }
    }

    pub fn go_forward(&self) {
        if let Some(browser) = self.active_browser()
            && browser.can_go_forward() != 0
        {
            browser.go_forward();
        }
    }

    pub fn reload_or_stop(&self) {
        if let Some(tab) = self.active_tab()
            && let Some(browser) = &tab.browser
        {
            if tab.is_loading {
                browser.stop_load();
            } else {
                browser.reload();
            }
        }
    }

    pub fn reload(&self) {
        if let Some(browser) = self.active_browser() {
            browser.reload();
        }
    }

    // -----------------------------------------------------------------------
    // Find in Page (`Ctrl+F`)
    // -----------------------------------------------------------------------

    pub fn open_find(&mut self) {
        self.find_open = true;
        self.focus_find_requested = true;
        self.viewport_focused = false;
        if let Some(host) = self.active_host() {
            host.set_focus(0);
        }
    }

    pub fn close_find(&mut self) {
        self.find_open = false;
        self.find_bar_focused = false;
        if let Some(host) = self.active_host() {
            host.stop_finding(1);
        }
        if let Some(tab) = self.tabs.get_mut(self.active_index) {
            tab.find_count = 0;
            tab.find_active_ordinal = 0;
        }
    }

    pub fn run_find(&mut self, forward: bool, find_next: bool) {
        if self.find_query.is_empty() {
            if let Some(host) = self.active_host() {
                host.stop_finding(1);
            }
            if let Some(tab) = self.tabs.get_mut(self.active_index) {
                tab.find_count = 0;
                tab.find_active_ordinal = 0;
            }
            return;
        }
        if let Some(host) = self.active_host() {
            let query = CefString::from(self.find_query.as_str());
            host.find(
                Some(&query),
                if forward { 1 } else { 0 },
                0,
                if find_next { 1 } else { 0 },
            );
        }
    }

    // -----------------------------------------------------------------------
    // Page Zoom (`Ctrl+` / `Ctrl-` / `Ctrl+0`)
    // -----------------------------------------------------------------------

    pub fn zoom_in(&mut self) {
        self.adjust_zoom(0.5);
    }

    pub fn zoom_out(&mut self) {
        self.adjust_zoom(-0.5);
    }

    pub fn zoom_reset(&mut self) {
        if let Some(tab) = self.tabs.get_mut(self.active_index) {
            tab.zoom_level = 0.0;
            if let Some(browser) = &tab.browser
                && let Some(host) = browser.host()
            {
                host.set_zoom_level(0.0);
            }
        }
    }

    fn adjust_zoom(&mut self, delta: f64) {
        if let Some(tab) = self.tabs.get_mut(self.active_index) {
            tab.zoom_level = (tab.zoom_level + delta).clamp(-3.0, 5.0);
            let level = tab.zoom_level;
            if let Some(browser) = &tab.browser
                && let Some(host) = browser.host()
            {
                host.set_zoom_level(level);
            }
        }
    }

    pub fn active_zoom_percent(&self) -> i32 {
        let level = self.active_tab().map(|t| t.zoom_level).unwrap_or(0.0);
        (1.2_f64.powf(level) * 100.0).round() as i32
    }

    pub fn dismiss_download(&mut self, id: u32) {
        self.downloads.retain(|d| d.id != id);
    }

    /// Opens Chromium DevTools for the active tab in a separate native popup window.
    pub fn open_devtools(&self) {
        self.open_devtools_at(None);
    }

    pub fn open_devtools_at(&self, inspect_point: Option<(i32, i32)>) {
        if let Some(host) = self.active_host() {
            #[cfg(target_os = "windows")]
            let window_info = WindowInfo::default().set_as_popup(Default::default(), "DevTools");
            #[cfg(not(target_os = "windows"))]
            let window_info = WindowInfo::default();

            let settings = BrowserSettings::default();
            let pt = inspect_point.map(|(x, y)| cef::Point { x, y });
            host.show_dev_tools(Some(&window_info), None, Some(&settings), pt.as_ref());
        }
    }

    /// Updates logical viewport dimensions for primary and optional split panes, notifying CEF if changed.
    pub fn update_pane_sizes(
        &mut self,
        primary_size: (u32, u32),
        split_size: Option<(u32, u32)>,
        scale_factor: f32,
    ) {
        let pw = primary_size.0.max(1);
        let ph = primary_size.1.max(1);
        let scale_factor = scale_factor.max(0.5);

        let primary_changed = self.last_viewport_size != (pw, ph);
        let scale_changed = (self.last_scale_factor - scale_factor).abs() > 0.001;
        let split_changed = split_size.is_some_and(|(sw, sh)| {
            self.last_split_size != (sw.max(1), sh.max(1))
        });

        if !primary_changed && !split_changed && !scale_changed {
            return;
        }

        self.last_viewport_size = (pw, ph);
        if let Some((sw, sh)) = split_size {
            self.last_split_size = (sw.max(1), sh.max(1));
        }
        self.last_scale_factor = scale_factor;

        let active_id = self.active_tab().map(|t| t.id);
        let split_id = self.split_tab_id;

        for tab in &self.tabs {
            let is_split = Some(tab.id) == split_id && Some(tab.id) != active_id;
            let (tw, th) = if is_split {
                split_size.map(|(w, h)| (w.max(1), h.max(1))).unwrap_or((pw, ph))
            } else {
                (pw, ph)
            };

            if let Ok(mut vp) = tab.viewport.lock() {
                vp.width = tw;
                vp.height = th;
                vp.scale_factor = scale_factor;
            }

            let is_visible = Some(tab.id) == active_id || is_split;
            if is_visible
                && let Some(browser) = &tab.browser
                && let Some(host) = browser.host()
            {
                if scale_changed {
                    host.notify_screen_info_changed();
                }
                if primary_changed || split_changed || scale_changed {
                    host.was_resized();
                }
            }
        }
    }

    /// Drains all pending CEF events and applies them to the corresponding tabs.
    pub fn poll_events(&mut self) -> PollResult {
        let mut result = PollResult::default();
        let mut pending_popups = Vec::new();
        let mut history_updates: Vec<(String, String)> = Vec::new();

        while let Ok(event) = self.event_rx.try_recv() {
            match event {
                BrowserEvent::BrowserCreated { tab_id, browser } => {
                    let is_visible = self.active_tab().is_some_and(|t| t.id == tab_id)
                        || self.split_tab_id == Some(tab_id);
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                        if let Some(host) = browser.host() {
                            if !is_visible {
                                host.was_hidden(1);
                            }
                            if tab.is_muted {
                                host.set_audio_muted(1);
                            }
                            host.notify_screen_info_changed();
                            host.was_resized();
                        }
                        tab.browser = Some(browser);
                        result.needs_redraw = true;
                    }
                }
                BrowserEvent::BeforeClose { tab_id } => {
                    if let Some(pos) = self.tabs.iter().position(|t| t.id == tab_id) {
                        if self.split_tab_id == Some(tab_id) {
                            self.split_tab_id = None;
                        }
                        let mut tab = self.tabs.remove(pos);
                        tab.browser = None;
                        if self.tabs.is_empty() {
                            self.active_index = 0;
                            self.url_input.clear();
                        } else {
                            if self.active_index >= self.tabs.len() {
                                self.active_index = self.tabs.len() - 1;
                            } else if pos < self.active_index {
                                self.active_index = self.active_index.saturating_sub(1);
                            }
                            self.activate_current_tab();
                        }
                        result.closed_tab_ids.push(tab_id);
                        result.needs_redraw = true;
                        result.cursor_changed = true;
                        self.session_dirty = true;
                    }
                }
                BrowserEvent::OpenPopup { target_url } => {
                    pending_popups.push(target_url);
                }
                BrowserEvent::TitleChanged { tab_id, title } => {
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                        let clean_title = if title.is_empty() {
                            tab.url.clone()
                        } else {
                            title
                        };
                        tab.title = clean_title.clone();
                        history_updates.push((tab.url.clone(), clean_title));
                        result.needs_redraw = true;
                    }
                }
                BrowserEvent::AddressChanged { tab_id, url } => {
                    let active_id = self.active_tab().map(|t| t.id);
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                        tab.url = url.clone();
                        history_updates.push((url.clone(), tab.title.clone()));
                        if active_id == Some(tab_id) && !self.url_bar_focused {
                            self.url_input = if storage::is_newtab_url(&url) {
                                String::new()
                            } else {
                                url
                            };
                        }
                        result.needs_redraw = true;
                        self.session_dirty = true;
                    }
                }
                BrowserEvent::LoadingStateChanged {
                    tab_id,
                    is_loading,
                    can_go_back,
                    can_go_forward,
                } => {
                    let mut finished_idx = None;
                    if let Some((idx, tab)) = self
                        .tabs
                        .iter_mut()
                        .enumerate()
                        .find(|(_, t)| t.id == tab_id)
                    {
                        tab.is_loading = is_loading;
                        tab.can_go_back = can_go_back;
                        tab.can_go_forward = can_go_forward;
                        if !is_loading {
                            finished_idx = Some(idx);
                        }
                        result.needs_redraw = true;
                    }
                    if let Some(idx) = finished_idx
                        && self.settings.dark_reader_enabled
                        && let Some(tab) = self.tabs.get(idx)
                    {
                        Self::apply_dark_reader_to_tab(tab, true);
                    }
                }
                BrowserEvent::CursorChanged { tab_id, cursor } => {
                    let active_id = self.active_tab().map(|t| t.id);
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                        tab.cursor = cursor;
                        if active_id == Some(tab_id) {
                            result.cursor_changed = true;
                        }
                    }
                }
                BrowserEvent::FrameUpdated { tab_id } => {
                    if self.active_tab().is_some_and(|t| t.id == tab_id)
                        || self.split_tab_id == Some(tab_id)
                    {
                        result.needs_redraw = true;
                    }
                }
                BrowserEvent::FaviconUrlChanged { tab_id, url } => {
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id)
                        && tab.favicon_url.as_deref() != Some(url.as_str())
                    {
                        tab.favicon_url = Some(url.clone());
                        storage::spawn_favicon_fetch(tab_id, url, self.event_tx.clone());
                    }
                }
                BrowserEvent::FaviconLoaded {
                    tab_id,
                    rgba,
                    width,
                    height,
                } => {
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                        tab.favicon_rgba = Some((rgba, width, height));
                        tab.favicon_dirty = true;
                        result.needs_redraw = true;
                    }
                }
                BrowserEvent::FullscreenChanged { tab_id, fullscreen } => {
                    if self.active_tab().is_some_and(|t| t.id == tab_id) {
                        self.is_fullscreen = fullscreen;
                        result.fullscreen_changed = Some(fullscreen);
                        result.needs_redraw = true;
                    }
                }
                BrowserEvent::FindResult {
                    tab_id,
                    count,
                    active_ordinal,
                } => {
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                        tab.find_count = count;
                        tab.find_active_ordinal = active_ordinal;
                        result.needs_redraw = true;
                    }
                }
                BrowserEvent::DownloadUpdated(entry) => {
                    if let Some(existing) = self.downloads.iter_mut().find(|d| d.id == entry.id) {
                        *existing = entry;
                    } else {
                        self.downloads.push(entry);
                        if self.downloads.len() > 6 {
                            self.downloads.remove(0);
                        }
                    }
                    result.needs_redraw = true;
                }
                BrowserEvent::ShowContextMenu { tab_id, menu } => {
                    if self.active_tab().is_some_and(|t| t.id == tab_id) {
                        self.context_menu = Some(menu);
                        result.needs_redraw = true;
                    }
                }
                BrowserEvent::StatusMessage { tab_id, text } => {
                    let is_visible = self.active_tab().is_some_and(|t| t.id == tab_id)
                        || self.split_tab_id == Some(tab_id);
                    if is_visible && self.status_message != text {
                        self.status_message = text;
                        result.needs_redraw = true;
                    }
                }
                BrowserEvent::AdBlocked => {
                    result.needs_redraw = true;
                }
            }
        }

        for (url, title) in history_updates {
            self.record_history(&url, &title);
        }

        for url in pending_popups {
            self.create_tab(&url, self.last_viewport_size, self.last_scale_factor);
            result.needs_redraw = true;
            result.cursor_changed = true;
        }

        if self.session_dirty {
            self.persist_session();
        }
        if self.history_dirty {
            storage::save_history(&self.history);
            self.history_dirty = false;
        }
        if self.updater.take_dirty() {
            result.needs_redraw = true;
        }
        if let Some((_, _, created_at)) = &self.toast
            && created_at.elapsed() >= Duration::from_secs(5)
        {
            self.toast = None;
            result.needs_redraw = true;
        }

        result
    }

    pub fn toggle_auto_check_updates(&mut self) {
        self.settings.auto_check_updates = !self.settings.auto_check_updates;
        storage::save_settings(&self.settings);
    }

    // -----------------------------------------------------------------------
    // Workspaces, Pinned Tabs, Dark Reader, Command Palette & Screenshots
    // -----------------------------------------------------------------------

    /// Switches to workspace `ws` (`0..WORKSPACES.len()`), activating its first tab
    /// or opening a fresh New Tab if the workspace is empty.
    pub fn switch_workspace(&mut self, ws: usize, viewport_size: (u32, u32), scale_factor: f32) {
        let ws = ws.min(WORKSPACES.len() - 1);
        self.active_workspace = ws;
        if let Some(idx) = self.tabs.iter().position(|t| t.workspace_id == ws) {
            self.switch_tab(idx);
        } else {
            self.create_tab(storage::NEWTAB_SENTINEL, viewport_size, scale_factor);
        }
        self.session_dirty = true;
    }

    /// Pins or unpins the tab at `index`, keeping pinned tabs grouped at the front.
    pub fn toggle_pin_tab(&mut self, index: usize) {
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        tab.pinned = !tab.pinned;
        let pinned_now = tab.pinned;
        let tab_ws = tab.workspace_id;
        let active_id = self.active_tab().map(|t| t.id);

        if pinned_now {
            // Move right after the last pinned tab in the same workspace
            let target = self
                .tabs
                .iter()
                .enumerate()
                .filter(|(i, t)| *i != index && t.pinned && t.workspace_id == tab_ws)
                .map(|(i, _)| i + 1)
                .max()
                .unwrap_or_else(|| {
                    self.tabs
                        .iter()
                        .position(|t| t.workspace_id == tab_ws)
                        .unwrap_or(0)
                })
                .min(self.tabs.len() - 1);
            if index != target {
                let item = self.tabs.remove(index);
                let insert_at = target.min(self.tabs.len());
                self.tabs.insert(insert_at, item);
            }
        }
        if let Some(aid) = active_id
            && let Some(new_idx) = self.tabs.iter().position(|t| t.id == aid)
        {
            self.active_index = new_idx;
        }
        self.session_dirty = true;
    }

    /// Toggles built-in Dark Reader mode across all open tabs and persists the setting.
    pub fn toggle_dark_reader(&mut self) {
        self.settings.dark_reader_enabled = !self.settings.dark_reader_enabled;
        storage::save_settings(&self.settings);
        let enabled = self.settings.dark_reader_enabled;
        for tab in &self.tabs {
            Self::apply_dark_reader_to_tab(tab, enabled);
        }
        self.toast = Some((
            if enabled {
                "Dark Reader enabled".to_string()
            } else {
                "Dark Reader disabled".to_string()
            },
            None,
            Instant::now(),
        ));
    }

    fn apply_dark_reader_to_tab(tab: &Tab, enabled: bool) {
        if storage::is_newtab_url(&tab.url) || tab.url.starts_with("about:") {
            return;
        }
        let Some(browser) = &tab.browser else {
            return;
        };
        let Some(frame) = browser.main_frame() else {
            return;
        };
        let js = if enabled {
            r##"(function(){
                var id='__neoweb_dark_reader__';
                if(document.getElementById(id)) return;
                var s=document.createElement('style');
                s.id=id;
                s.textContent='html{filter:invert(0.92) hue-rotate(180deg) !important;background:#111 !important;} img,video,picture,canvas,svg,iframe,[style*="background-image"]{filter:invert(1) hue-rotate(180deg) !important;}';
                (document.head||document.documentElement).appendChild(s);
            })();"##
        } else {
            r##"(function(){
                var el=document.getElementById('__neoweb_dark_reader__');
                if(el) el.remove();
            })();"##
        };
        let code = CefString::from(js);
        let url = CefString::from("");
        frame.execute_java_script(Some(&code), Some(&url), 0);
    }

    pub fn open_command_palette(&mut self) {
        self.command_palette_open = true;
        self.command_palette_query.clear();
        self.command_palette_selected = 0;
        self.focus_palette_requested = true;
        self.history_open = false;
        self.settings_open = false;
        self.context_menu = None;
        self.viewport_focused = false;
        if let Some(host) = self.active_host() {
            host.set_focus(0);
        }
    }

    pub fn close_command_palette(&mut self) {
        self.command_palette_open = false;
        self.palette_focused = false;
        self.focus_palette_requested = false;
    }

    /// Captures the active tab's rendered viewport to a PNG in `Pictures\NeoWeb`.
    pub fn capture_screenshot(&mut self) {
        let frame = {
            let Some(tab) = self.active_tab() else {
                return;
            };
            let Ok(guard) = tab.frame_buffer.lock() else {
                return;
            };
            match &guard.frame {
                Some(OsrFrameData::CpuBgra {
                    pixels,
                    width,
                    height,
                }) if *width > 0 && *height > 0 && !pixels.is_empty() => {
                    Some((*width, *height, pixels.clone()))
                }
                _ => None,
            }
        };
        let Some((width, height, bgra)) = frame else {
            self.toast = Some((
                "No frame ready to capture yet".to_string(),
                None,
                Instant::now(),
            ));
            return;
        };

        let mut rgba = Vec::with_capacity(bgra.len());
        for px in bgra.chunks_exact(4) {
            rgba.push(px[2]);
            rgba.push(px[1]);
            rgba.push(px[0]);
            rgba.push(255);
        }

        let dir = storage::screenshots_dir();
        let filename = format!("NeoWeb-{}.png", storage::now_unix_secs());
        let path = dir.join(&filename);
        match image::save_buffer(&path, &rgba, width, height, image::ColorType::Rgba8) {
            Ok(()) => {
                self.toast = Some((
                    format!("Screenshot saved: {filename}"),
                    Some(path.to_string_lossy().into_owned()),
                    Instant::now(),
                ));
            }
            Err(err) => {
                self.toast = Some((
                    format!("Screenshot failed: {err}"),
                    None,
                    Instant::now(),
                ));
            }
        }
    }

    /// Persists session & history, closes all browsers, and releases all CEF references before `cef::shutdown()`.
    pub fn close_all(&mut self) {
        if !self.tabs.is_empty() {
            self.persist_session();
        }
        if self.history_dirty {
            storage::save_history(&self.history);
            self.history_dirty = false;
        }
        for mut tab in self.tabs.drain(..) {
            if let Some(browser) = tab.browser.take()
                && let Some(host) = browser.host()
            {
                host.close_browser(1);
            }
        }
        self.active_index = 0;
        self.split_tab_id = None;
        self.url_input.clear();
    }
}

/// Normalizes user-entered URLs, prepending `https://` for domains or searching via `engine`.
pub fn normalize_url(raw: &str, engine: SearchEngine) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::from("about:blank");
    }

    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("about:")
        || lower.starts_with("file://")
        || lower.starts_with("chrome://")
        || lower.starts_with("devtools://")
        || lower.starts_with("data:")
        || lower.starts_with("javascript:")
    {
        return trimmed.to_owned();
    }

    if lower.starts_with("localhost") || lower.starts_with("127.0.0.1") {
        return format!("http://{trimmed}");
    }

    if !trimmed.contains(char::is_whitespace) && trimmed.contains('.') {
        return format!("https://{trimmed}");
    }

    let encoded: String = trimmed
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            b' ' => String::from("+"),
            _ => format!("%{b:02X}"),
        })
        .collect();
    engine.search_url(&encoded)
}

fn host_label_from_url(url: &str) -> String {
    let without_scheme = url
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(url);
    let host = without_scheme.split('/').next().unwrap_or(without_scheme);
    host.strip_prefix("www.").unwrap_or(host).to_owned()
}
