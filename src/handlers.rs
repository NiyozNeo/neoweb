use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use cef::{
    BeforeDownloadCallback, Browser, BrowserSettings, Callback, CefString, CefStringList, Client,
    ContextMenuHandler, ContextMenuParams, CursorHandle, CursorInfo, CursorType, DictionaryValue,
    DisplayHandler, DownloadHandler, DownloadItem, DownloadItemCallback, FindHandler, Frame,
    ImplBeforeDownloadCallback, ImplClient, ImplContextMenuHandler, ImplContextMenuParams,
    ImplDisplayHandler, ImplDownloadHandler, ImplDownloadItem, ImplFindHandler, ImplFrame,
    ImplLifeSpanHandler, ImplLoadHandler, ImplRenderHandler, ImplRequest, ImplRequestHandler,
    ImplResourceRequestHandler, ImplRunContextMenuCallback, LifeSpanHandler, LoadHandler,
    MenuModel, PaintElementType, PopupFeatures, Rect, RenderHandler, Request, RequestHandler,
    ResourceRequestHandler, ReturnValue, RunContextMenuCallback, ScreenInfo, WindowInfo,
    WindowOpenDisposition, WrapClient, WrapContextMenuHandler, WrapDisplayHandler,
    WrapDownloadHandler, WrapFindHandler, WrapLifeSpanHandler, WrapLoadHandler, WrapRenderHandler,
    WrapRequestHandler, WrapResourceRequestHandler, rc::Rc, wrap_client, wrap_context_menu_handler,
    wrap_display_handler, wrap_download_handler, wrap_find_handler, wrap_life_span_handler,
    wrap_load_handler, wrap_render_handler, wrap_request_handler, wrap_resource_request_handler,
};
use winit::window::CursorIcon;

use crate::browser::{
    BrowserEvent, ContextMenuState, DownloadEntry, OsrFrameBuffer, TabId, ViewportMetrics,
};
use crate::storage;

wrap_client! {
    pub struct TabClient {
        life_span: LifeSpanHandler,
        display: DisplayHandler,
        load: LoadHandler,
        render: RenderHandler,
        find: FindHandler,
        download: DownloadHandler,
        context_menu: ContextMenuHandler,
        request: RequestHandler,
    }

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(self.life_span.clone())
        }

        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(self.display.clone())
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(self.load.clone())
        }

        fn render_handler(&self) -> Option<RenderHandler> {
            Some(self.render.clone())
        }

        fn find_handler(&self) -> Option<FindHandler> {
            Some(self.find.clone())
        }

        fn download_handler(&self) -> Option<DownloadHandler> {
            Some(self.download.clone())
        }

        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(self.context_menu.clone())
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(self.request.clone())
        }
    }
}

impl TabClient {
    /// Constructs a `cef::Client` wiring up LifeSpan, Display, Load, Render, Find, Download,
    /// ContextMenu, and Request (ad-blocker) handlers.
    pub fn create(
        tab_id: TabId,
        event_tx: mpsc::Sender<BrowserEvent>,
        viewport: Arc<Mutex<ViewportMetrics>>,
        frame_buffer: Arc<Mutex<OsrFrameBuffer>>,
        adblock_enabled: Arc<AtomicBool>,
        blocked_ads_count: Arc<AtomicU64>,
    ) -> Client {
        let life_span = TabLifeSpanHandler::new(tab_id, event_tx.clone());
        let display = TabDisplayHandler::new(tab_id, event_tx.clone());
        let load = TabLoadHandler::new(tab_id, event_tx.clone());
        let render = TabRenderHandler::new(tab_id, event_tx.clone(), viewport, frame_buffer);
        let find = TabFindHandler::new(tab_id, event_tx.clone());
        let download = TabDownloadHandler::new(event_tx.clone());
        let context_menu = TabContextMenuHandler::new(tab_id, event_tx.clone());
        let resource_req = TabResourceRequestHandler::new(
            adblock_enabled,
            blocked_ads_count,
            event_tx,
        );
        let request = TabRequestHandler::new(resource_req);

        Self::new(
            life_span,
            display,
            load,
            render,
            find,
            download,
            context_menu,
            request,
        )
    }
}

wrap_life_span_handler! {
    pub struct TabLifeSpanHandler {
        tab_id: TabId,
        event_tx: mpsc::Sender<BrowserEvent>,
    }

    impl LifeSpanHandler {
        fn on_after_created(&self, browser: Option<&mut Browser>) {
            if let Some(browser) = browser {
                let _ = self.event_tx.send(BrowserEvent::BrowserCreated {
                    tab_id: self.tab_id,
                    browser: browser.clone(),
                });
            }
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            let _ = self.event_tx.send(BrowserEvent::BeforeClose {
                tab_id: self.tab_id,
            });
        }

        fn on_before_popup(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup_id: ::std::os::raw::c_int,
            target_url: Option<&CefString>,
            _target_frame_name: Option<&CefString>,
            _target_disposition: WindowOpenDisposition,
            _user_gesture: ::std::os::raw::c_int,
            _popup_features: Option<&PopupFeatures>,
            _window_info: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut ::std::os::raw::c_int>,
        ) -> ::std::os::raw::c_int {
            if let Some(url) = target_url {
                let url_str = url.to_string();
                if !url_str.is_empty() {
                    let _ = self.event_tx.send(BrowserEvent::OpenPopup {
                        target_url: url_str,
                    });
                }
            }
            // Cancel native popup creation; our BrowserManager opens it as a tab instead.
            1
        }
    }
}

wrap_display_handler! {
    pub struct TabDisplayHandler {
        tab_id: TabId,
        event_tx: mpsc::Sender<BrowserEvent>,
    }

    impl DisplayHandler {
        fn on_title_change(&self, _browser: Option<&mut Browser>, title: Option<&CefString>) {
            if let Some(title) = title {
                let _ = self.event_tx.send(BrowserEvent::TitleChanged {
                    tab_id: self.tab_id,
                    title: title.to_string(),
                });
            }
        }

        fn on_address_change(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            url: Option<&CefString>,
        ) {
            let is_main = frame.as_ref().is_some_and(|f| f.is_main() != 0);
            if is_main && let Some(url) = url {
                let _ = self.event_tx.send(BrowserEvent::AddressChanged {
                    tab_id: self.tab_id,
                    url: url.to_string(),
                });
            }
        }

        fn on_favicon_urlchange(
            &self,
            _browser: Option<&mut Browser>,
            icon_urls: Option<&mut CefStringList>,
        ) {
            if let Some(list) = icon_urls
                && let Some(first_url) = first_string_from_list(list)
                && !first_url.is_empty()
            {
                let _ = self.event_tx.send(BrowserEvent::FaviconUrlChanged {
                    tab_id: self.tab_id,
                    url: first_url,
                });
            }
        }

        fn on_fullscreen_mode_change(
            &self,
            _browser: Option<&mut Browser>,
            fullscreen: ::std::os::raw::c_int,
        ) {
            let _ = self.event_tx.send(BrowserEvent::FullscreenChanged {
                tab_id: self.tab_id,
                fullscreen: fullscreen != 0,
            });
        }

        fn on_cursor_change(
            &self,
            _browser: Option<&mut Browser>,
            _cursor: CursorHandle,
            type_: CursorType,
            _custom_cursor_info: Option<&CursorInfo>,
        ) -> ::std::os::raw::c_int {
            let cursor = map_cef_cursor(type_);
            let _ = self.event_tx.send(BrowserEvent::CursorChanged {
                tab_id: self.tab_id,
                cursor,
            });
            1
        }

        fn on_status_message(&self, _browser: Option<&mut Browser>, value: Option<&CefString>) {
            let text = value.map(|s| s.to_string()).unwrap_or_default();
            let _ = self.event_tx.send(BrowserEvent::StatusMessage {
                tab_id: self.tab_id,
                text,
            });
        }
    }
}

wrap_load_handler! {
    pub struct TabLoadHandler {
        tab_id: TabId,
        event_tx: mpsc::Sender<BrowserEvent>,
    }

    impl LoadHandler {
        fn on_loading_state_change(
            &self,
            _browser: Option<&mut Browser>,
            is_loading: ::std::os::raw::c_int,
            can_go_back: ::std::os::raw::c_int,
            can_go_forward: ::std::os::raw::c_int,
        ) {
            let _ = self.event_tx.send(BrowserEvent::LoadingStateChanged {
                tab_id: self.tab_id,
                is_loading: is_loading != 0,
                can_go_back: can_go_back != 0,
                can_go_forward: can_go_forward != 0,
            });
        }

        fn on_load_error(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            error_code: cef::Errorcode,
            error_text: Option<&CefString>,
            failed_url: Option<&CefString>,
        ) {
            // Ignore ERR_ABORTED (-3) which fires normally during redirects or user stop.
            if error_code == cef::Errorcode::ABORTED {
                return;
            }
            let Some(frame) = frame else {
                return;
            };
            if frame.is_main() == 0 {
                return;
            }
            let url = failed_url.map(|s| s.to_string()).unwrap_or_default();
            if url.starts_with("data:") {
                return;
            }
            let err_str = error_text
                .map(|s| s.to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("{error_code:?}"));
            let safe_url = url
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('"', "&quot;");
            let safe_err = err_str
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            let js_url = url.replace('\\', "\\\\").replace('\'', "\\'");
            let html = format!(
                r##"<!doctype html><html><head><meta charset="utf-8"><title>Page Unavailable — NeoWeb</title><style>body{{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;background:#0e1016;color:#ecf0f8;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif}}.card{{max-width:480px;padding:32px;border-radius:16px;background:#161924;border:1px solid #262b39;box-shadow:0 16px 40px rgba(0,0,0,.45)}}h1{{margin:0 0 10px;font-size:20px}}p{{margin:0 0 14px;color:#9ca5b8;font-size:14px;line-height:1.5;word-break:break-word}}.code{{font-family:Consolas,monospace;font-size:12px;color:#f87171;background:#241418;padding:6px 10px;border-radius:8px;display:inline-block;margin-bottom:20px}}button{{background:#386cc4;color:#fff;border:0;padding:10px 18px;border-radius:9px;font-size:13px;font-weight:600;cursor:pointer}}button:hover{{background:#5698ff}}</style></head><body><div class="card"><h1>This site can’t be reached</h1><p>NeoWeb couldn’t load <strong>{safe_url}</strong>. Check your internet connection or the address and try again.</p><div class="code">{safe_err}</div><br><button onclick="location.href='{js_url}'">Try Again</button></div></body></html>"##
            );
            let encoded: String = html
                .bytes()
                .map(|b| match b {
                    b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                        (b as char).to_string()
                    }
                    _ => format!("%{b:02X}"),
                })
                .collect();
            let data_url = CefString::from(format!("data:text/html;charset=utf-8,{encoded}").as_str());
            frame.load_url(Some(&data_url));
        }
    }
}

wrap_render_handler! {
    pub struct TabRenderHandler {
        tab_id: TabId,
        event_tx: mpsc::Sender<BrowserEvent>,
        viewport: Arc<Mutex<ViewportMetrics>>,
        frame_buffer: Arc<Mutex<OsrFrameBuffer>>,
    }

    impl RenderHandler {
        fn view_rect(&self, _browser: Option<&mut Browser>, rect: Option<&mut Rect>) {
            let Some(rect) = rect else {
                return;
            };
            let metrics = self
                .viewport
                .lock()
                .map(|m| *m)
                .unwrap_or_default();

            rect.x = 0;
            rect.y = 0;
            rect.width = metrics.width.max(1) as i32;
            rect.height = metrics.height.max(1) as i32;
        }

        fn screen_info(
            &self,
            _browser: Option<&mut Browser>,
            screen_info: Option<&mut ScreenInfo>,
        ) -> ::std::os::raw::c_int {
            let Some(info) = screen_info else {
                return 0;
            };
            let metrics = self
                .viewport
                .lock()
                .map(|m| *m)
                .unwrap_or_default();

            let rect = Rect {
                x: 0,
                y: 0,
                width: metrics.width.max(1) as i32,
                height: metrics.height.max(1) as i32,
            };

            info.device_scale_factor = metrics.scale_factor.max(0.5);
            info.depth = 32;
            info.depth_per_component = 8;
            info.is_monochrome = 0;
            info.rect = rect.clone();
            info.available_rect = rect;
            1
        }

        fn on_paint(
            &self,
            _browser: Option<&mut Browser>,
            type_: PaintElementType,
            _dirty_rects: Option<&[Rect]>,
            buffer: *const u8,
            width: ::std::os::raw::c_int,
            height: ::std::os::raw::c_int,
        ) {
            if type_ != PaintElementType::VIEW || buffer.is_null() || width <= 0 || height <= 0 {
                return;
            }

            let w = width as u32;
            let h = height as u32;
            let Some(byte_len) = (w as usize)
                .checked_mul(h as usize)
                .and_then(|px| px.checked_mul(4))
            else {
                return;
            };

            // SAFETY: CEF guarantees `buffer` points to `width * height * 4` valid BGRA bytes
            // for the duration of `on_paint`.
            let slice = unsafe { std::slice::from_raw_parts(buffer, byte_len) };

            if let Ok(mut fb) = self.frame_buffer.lock() {
                fb.update_cpu_bgra(slice, w, h);
                let _ = self.event_tx.send(BrowserEvent::FrameUpdated {
                    tab_id: self.tab_id,
                });
            }
        }
    }
}

wrap_find_handler! {
    pub struct TabFindHandler {
        tab_id: TabId,
        event_tx: mpsc::Sender<BrowserEvent>,
    }

    impl FindHandler {
        fn on_find_result(
            &self,
            _browser: Option<&mut Browser>,
            _identifier: ::std::os::raw::c_int,
            count: ::std::os::raw::c_int,
            _selection_rect: Option<&Rect>,
            active_match_ordinal: ::std::os::raw::c_int,
            _final_update: ::std::os::raw::c_int,
        ) {
            let _ = self.event_tx.send(BrowserEvent::FindResult {
                tab_id: self.tab_id,
                count,
                active_ordinal: active_match_ordinal,
            });
        }
    }
}

wrap_download_handler! {
    pub struct TabDownloadHandler {
        event_tx: mpsc::Sender<BrowserEvent>,
    }

    impl DownloadHandler {
        fn on_before_download(
            &self,
            _browser: Option<&mut Browser>,
            download_item: Option<&mut DownloadItem>,
            suggested_name: Option<&CefString>,
            callback: Option<&mut BeforeDownloadCallback>,
        ) -> ::std::os::raw::c_int {
            let filename = suggested_name
                .map(|s| s.to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| String::from("download"));
            let dest_path = storage::downloads_dir().join(&filename);
            let dest_str = dest_path.to_string_lossy().into_owned();

            if let Some(cb) = callback {
                let cef_path = CefString::from(dest_str.as_str());
                cb.cont(Some(&cef_path), 0);
            }

            if let Some(item) = download_item {
                let _ = self.event_tx.send(BrowserEvent::DownloadUpdated(DownloadEntry {
                    id: item.id(),
                    filename,
                    full_path: dest_str,
                    received_bytes: item.received_bytes(),
                    total_bytes: item.total_bytes(),
                    percent: item.percent_complete(),
                    is_complete: false,
                    is_canceled: false,
                }));
            }
            1
        }

        fn on_download_updated(
            &self,
            _browser: Option<&mut Browser>,
            download_item: Option<&mut DownloadItem>,
            _callback: Option<&mut DownloadItemCallback>,
        ) {
            let Some(item) = download_item else {
                return;
            };
            let full_path = CefString::from(&item.full_path()).to_string();
            let filename = std::path::Path::new(&full_path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    let suggested = CefString::from(&item.suggested_file_name()).to_string();
                    if suggested.is_empty() {
                        String::from("download")
                    } else {
                        suggested
                    }
                });

            let _ = self.event_tx.send(BrowserEvent::DownloadUpdated(DownloadEntry {
                id: item.id(),
                filename,
                full_path,
                received_bytes: item.received_bytes(),
                total_bytes: item.total_bytes(),
                percent: item.percent_complete(),
                is_complete: item.is_complete() != 0,
                is_canceled: item.is_canceled() != 0,
            }));
        }
    }
}

wrap_context_menu_handler! {
    pub struct TabContextMenuHandler {
        tab_id: TabId,
        event_tx: mpsc::Sender<BrowserEvent>,
    }

    impl ContextMenuHandler {
        fn run_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            params: Option<&mut ContextMenuParams>,
            _model: Option<&mut MenuModel>,
            callback: Option<&mut RunContextMenuCallback>,
        ) -> ::std::os::raw::c_int {
            if let Some(p) = params {
                let link = CefString::from(&p.link_url()).to_string();
                let sel = CefString::from(&p.selection_text()).to_string();
                let page = CefString::from(&p.page_url()).to_string();
                let menu = ContextMenuState {
                    viewport_pos: (p.xcoord() as f32, p.ycoord() as f32),
                    link_url: if link.is_empty() { None } else { Some(link) },
                    selection_text: if sel.is_empty() { None } else { Some(sel) },
                    page_url: page,
                };
                let _ = self.event_tx.send(BrowserEvent::ShowContextMenu {
                    tab_id: self.tab_id,
                    menu,
                });
            }
            if let Some(cb) = callback {
                cb.cancel();
            }
            // Return 1 so CEF suppresses its native OS menu and lets our custom egui menu render.
            1
        }
    }
}

wrap_resource_request_handler! {
    pub struct TabResourceRequestHandler {
        adblock_enabled: Arc<AtomicBool>,
        blocked_ads_count: Arc<AtomicU64>,
        event_tx: mpsc::Sender<BrowserEvent>,
    }

    impl ResourceRequestHandler {
        fn on_before_resource_load(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _callback: Option<&mut Callback>,
        ) -> ReturnValue {
            if self.adblock_enabled.load(Ordering::Relaxed)
                && let Some(req) = request
            {
                let url = CefString::from(&req.url()).to_string();
                if storage::is_blocked_ad_url(&url) {
                    self.blocked_ads_count.fetch_add(1, Ordering::Relaxed);
                    let _ = self.event_tx.send(BrowserEvent::AdBlocked);
                    return ReturnValue::CANCEL;
                }
            }
            ReturnValue::CONTINUE
        }
    }
}

wrap_request_handler! {
    pub struct TabRequestHandler {
        resource_handler: ResourceRequestHandler,
    }

    impl RequestHandler {
        fn resource_request_handler(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
            _is_navigation: ::std::os::raw::c_int,
            _is_download: ::std::os::raw::c_int,
            _request_initiator: Option<&CefString>,
            _disable_default_handling: Option<&mut ::std::os::raw::c_int>,
        ) -> Option<ResourceRequestHandler> {
            Some(self.resource_handler.clone())
        }
    }
}

/// Extracts the first URL string from a `CefStringList` without consuming the list.
fn first_string_from_list(list: &CefStringList) -> Option<String> {
    let raw: *const cef::sys::_cef_string_list_t = list.into();
    if raw.is_null() {
        return None;
    }
    unsafe {
        let len = cef::sys::cef_string_list_size(raw as *mut _);
        if len == 0 {
            return None;
        }
        let mut out: cef::sys::cef_string_t = std::mem::zeroed();
        if cef::sys::cef_string_list_value(raw as *mut _, 0, &mut out) != 0 {
            let s = CefString::from(&out as *const _).to_string();
            cef::sys::cef_string_utf16_clear(&mut out);
            return Some(s);
        }
    }
    None
}

/// Maps a CEF cursor type to the closest `winit::window::CursorIcon`.
fn map_cef_cursor(cursor: CursorType) -> CursorIcon {
    match cursor {
        CursorType::POINTER => CursorIcon::Default,
        CursorType::CROSS => CursorIcon::Crosshair,
        CursorType::HAND => CursorIcon::Pointer,
        CursorType::IBEAM => CursorIcon::Text,
        CursorType::WAIT => CursorIcon::Wait,
        CursorType::HELP => CursorIcon::Help,
        CursorType::EASTRESIZE => CursorIcon::EResize,
        CursorType::NORTHRESIZE => CursorIcon::NResize,
        CursorType::NORTHEASTRESIZE => CursorIcon::NeResize,
        CursorType::NORTHWESTRESIZE => CursorIcon::NwResize,
        CursorType::SOUTHRESIZE => CursorIcon::SResize,
        CursorType::SOUTHEASTRESIZE => CursorIcon::SeResize,
        CursorType::SOUTHWESTRESIZE => CursorIcon::SwResize,
        CursorType::WESTRESIZE => CursorIcon::WResize,
        CursorType::NORTHSOUTHRESIZE => CursorIcon::NsResize,
        CursorType::EASTWESTRESIZE => CursorIcon::EwResize,
        CursorType::NORTHEASTSOUTHWESTRESIZE => CursorIcon::NeswResize,
        CursorType::NORTHWESTSOUTHEASTRESIZE => CursorIcon::NwseResize,
        CursorType::COLUMNRESIZE => CursorIcon::ColResize,
        CursorType::ROWRESIZE => CursorIcon::RowResize,
        CursorType::MOVE => CursorIcon::Move,
        CursorType::VERTICALTEXT => CursorIcon::VerticalText,
        CursorType::CELL => CursorIcon::Cell,
        CursorType::CONTEXTMENU => CursorIcon::ContextMenu,
        CursorType::ALIAS => CursorIcon::Alias,
        CursorType::PROGRESS => CursorIcon::Progress,
        CursorType::NODROP => CursorIcon::NoDrop,
        CursorType::COPY => CursorIcon::Copy,
        CursorType::NOTALLOWED => CursorIcon::NotAllowed,
        CursorType::ZOOMIN => CursorIcon::ZoomIn,
        CursorType::ZOOMOUT => CursorIcon::ZoomOut,
        CursorType::GRAB => CursorIcon::Grab,
        CursorType::GRABBING => CursorIcon::Grabbing,
        _ => CursorIcon::Default,
    }
}
