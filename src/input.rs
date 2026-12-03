use std::time::{Duration, Instant};

use cef::sys::cef_event_flags_t;
use cef::{BrowserHost, ImplBrowserHost, KeyEvent, KeyEventType, MouseButtonType, MouseEvent};
use winit::dpi::PhysicalPosition;
use winit::event::{ElementState, KeyEvent as WinitKeyEvent, MouseButton, MouseScrollDelta};
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};

/// Global browser keyboard shortcuts handled before passing keys to the web viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutAction {
    NewTab,
    ReopenClosedTab,
    CloseTab,
    NextTab,
    PrevTab,
    SwitchToTab(usize),
    FocusUrlBar,
    FindInPage,
    ToggleHistory,
    ToggleSettings,
    ToggleSidebar,
    ToggleSplitView,
    ToggleMute,
    ToggleCommandPalette,
    ToggleDarkReader,
    CaptureScreenshot,
    SwitchWorkspace(usize),
    DismissOverlay,
    Reload,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    OpenDevTools,
}

/// Translates `winit` pointer, scroll, and keyboard events inside the viewport rect into CEF calls.
pub struct InputBridge {
    cursor_pos_logical: Option<(f32, f32)>,
    cursor_in_viewport: bool,
    modifiers: ModifiersState,
    mouse_buttons_mask: u32,
    last_click_time: Option<Instant>,
    last_click_pos: (i32, i32),
    last_click_button: Option<MouseButton>,
    click_count: i32,
}

impl InputBridge {
    pub fn new() -> Self {
        Self {
            cursor_pos_logical: None,
            cursor_in_viewport: false,
            modifiers: ModifiersState::empty(),
            mouse_buttons_mask: 0,
            last_click_time: None,
            last_click_pos: (0, 0),
            last_click_button: None,
            click_count: 1,
        }
    }

    pub fn on_modifiers_changed(&mut self, modifiers: ModifiersState) {
        self.modifiers = modifiers;
    }

    pub fn cef_modifiers(&self) -> u32 {
        let mut flags = self.mouse_buttons_mask;
        if self.modifiers.shift_key() {
            flags |= cef_event_flags_t::CEF_EVENTFLAG_SHIFT_DOWN.0 as u32;
        }
        if self.modifiers.control_key() {
            flags |= cef_event_flags_t::CEF_EVENTFLAG_CONTROL_DOWN.0 as u32;
        }
        if self.modifiers.alt_key() {
            flags |= cef_event_flags_t::CEF_EVENTFLAG_ALT_DOWN.0 as u32;
        }
        flags
    }

    pub fn handle_cursor_moved(
        &mut self,
        position: PhysicalPosition<f64>,
        scale_factor: f32,
        viewport_rect: egui::Rect,
        host: Option<&BrowserHost>,
    ) {
        let scale = scale_factor.max(0.5);
        let lx = (position.x as f32) / scale;
        let ly = (position.y as f32) / scale;
        self.cursor_pos_logical = Some((lx, ly));

        let inside = viewport_rect.is_positive() && viewport_rect.contains(egui::pos2(lx, ly));
        if inside {
            self.cursor_in_viewport = true;
            if let Some(host) = host {
                let event = MouseEvent {
                    x: (lx - viewport_rect.min.x).round() as i32,
                    y: (ly - viewport_rect.min.y).round() as i32,
                    modifiers: self.cef_modifiers(),
                };
                host.send_mouse_move_event(Some(&event), 0);
            }
        } else if self.cursor_in_viewport {
            self.cursor_in_viewport = false;
            if let Some(host) = host {
                let event = MouseEvent {
                    x: (lx - viewport_rect.min.x).round() as i32,
                    y: (ly - viewport_rect.min.y).round() as i32,
                    modifiers: self.cef_modifiers(),
                };
                host.send_mouse_move_event(Some(&event), 1);
            }
        }
    }

    pub fn handle_cursor_left(&mut self, viewport_rect: egui::Rect, host: Option<&BrowserHost>) {
        if self.cursor_in_viewport {
            self.cursor_in_viewport = false;
            if let Some(host) = host {
                let (lx, ly) = self.cursor_pos_logical.unwrap_or((0.0, 0.0));
                let event = MouseEvent {
                    x: (lx - viewport_rect.min.x).round() as i32,
                    y: (ly - viewport_rect.min.y).round() as i32,
                    modifiers: self.cef_modifiers(),
                };
                host.send_mouse_move_event(Some(&event), 1);
            }
        }
        self.cursor_pos_logical = None;
    }

    /// Forwards a mouse click to CEF if the pointer is inside `viewport_rect`.
    /// Returns `true` when the event occurred inside the viewport.
    pub fn handle_mouse_input(
        &mut self,
        state: ElementState,
        button: MouseButton,
        viewport_rect: egui::Rect,
        host: Option<&BrowserHost>,
    ) -> bool {
        let Some((lx, ly)) = self.cursor_pos_logical else {
            return false;
        };
        let inside = viewport_rect.is_positive() && viewport_rect.contains(egui::pos2(lx, ly));

        let button_flag = match button {
            MouseButton::Left => cef_event_flags_t::CEF_EVENTFLAG_LEFT_MOUSE_BUTTON.0 as u32,
            MouseButton::Middle => cef_event_flags_t::CEF_EVENTFLAG_MIDDLE_MOUSE_BUTTON.0 as u32,
            MouseButton::Right => cef_event_flags_t::CEF_EVENTFLAG_RIGHT_MOUSE_BUTTON.0 as u32,
            _ => 0,
        };

        if state == ElementState::Pressed {
            self.mouse_buttons_mask |= button_flag;
        } else {
            self.mouse_buttons_mask &= !button_flag;
        }

        if !inside {
            return false;
        }

        let Some(cef_button) = map_mouse_button(button) else {
            return true;
        };

        let vx = (lx - viewport_rect.min.x).round() as i32;
        let vy = (ly - viewport_rect.min.y).round() as i32;

        if state == ElementState::Pressed {
            let now = Instant::now();
            let is_multi = self.last_click_button == Some(button)
                && self
                    .last_click_time
                    .is_some_and(|t| now.duration_since(t) <= Duration::from_millis(500))
                && (vx - self.last_click_pos.0).abs() <= 4
                && (vy - self.last_click_pos.1).abs() <= 4;

            if is_multi {
                self.click_count = (self.click_count % 3) + 1;
            } else {
                self.click_count = 1;
            }
            self.last_click_time = Some(now);
            self.last_click_pos = (vx, vy);
            self.last_click_button = Some(button);
        }

        if let Some(host) = host {
            if state == ElementState::Pressed {
                host.set_focus(1);
            }
            let event = MouseEvent {
                x: vx,
                y: vy,
                modifiers: self.cef_modifiers(),
            };
            let mouse_up = if state == ElementState::Released { 1 } else { 0 };
            host.send_mouse_click_event(Some(&event), cef_button, mouse_up, self.click_count);
        }

        true
    }

    pub fn handle_mouse_wheel(
        &self,
        delta: MouseScrollDelta,
        scale_factor: f32,
        viewport_rect: egui::Rect,
        host: Option<&BrowserHost>,
    ) {
        let Some((lx, ly)) = self.cursor_pos_logical else {
            return;
        };
        if !viewport_rect.is_positive() || !viewport_rect.contains(egui::pos2(lx, ly)) {
            return;
        }

        let Some(host) = host else {
            return;
        };

        let scale = scale_factor.max(0.5);
        let (dx, dy) = match delta {
            MouseScrollDelta::LineDelta(x, y) => ((x * 120.0).round() as i32, (y * 120.0).round() as i32),
            MouseScrollDelta::PixelDelta(pos) => (
                (pos.x as f32 / scale).round() as i32,
                (pos.y as f32 / scale).round() as i32,
            ),
        };

        let event = MouseEvent {
            x: (lx - viewport_rect.min.x).round() as i32,
            y: (ly - viewport_rect.min.y).round() as i32,
            modifiers: self.cef_modifiers(),
        };
        host.send_mouse_wheel_event(Some(&event), dx, dy);
    }

    /// Detects global keyboard shortcuts (`Ctrl+T`, `Ctrl+Shift+T`, `Ctrl+W`, `Ctrl+Tab`,
    /// `Ctrl+1..9`, `Ctrl+L`, `Ctrl+F`, `Ctrl+R`, `Ctrl+=`/`-`/`0`, `Esc`, `F12`).
    pub fn check_shortcut(&self, event: &WinitKeyEvent) -> Option<ShortcutAction> {
        if event.state != ElementState::Pressed || event.repeat {
            return None;
        }

        if event.logical_key == Key::Named(NamedKey::F12) {
            return Some(ShortcutAction::OpenDevTools);
        }

        if event.logical_key == Key::Named(NamedKey::Escape) {
            return Some(ShortcutAction::DismissOverlay);
        }

        if self.modifiers.control_key() && self.modifiers.alt_key() && !self.modifiers.shift_key() {
            if let Key::Character(s) = &event.logical_key {
                match s.as_str() {
                    "1" => return Some(ShortcutAction::SwitchWorkspace(0)),
                    "2" => return Some(ShortcutAction::SwitchWorkspace(1)),
                    "3" => return Some(ShortcutAction::SwitchWorkspace(2)),
                    _ => {}
                }
            }
        }

        if self.modifiers.control_key() && !self.modifiers.alt_key() {
            let shift = self.modifiers.shift_key();
            if event.logical_key == Key::Named(NamedKey::Tab) {
                return Some(if shift {
                    ShortcutAction::PrevTab
                } else {
                    ShortcutAction::NextTab
                });
            }

            match &event.logical_key {
                Key::Character(s) => match s.to_ascii_lowercase().as_str() {
                    "t" => {
                        return Some(if shift {
                            ShortcutAction::ReopenClosedTab
                        } else {
                            ShortcutAction::NewTab
                        });
                    }
                    "k" => return Some(ShortcutAction::ToggleCommandPalette),
                    "d" if shift => return Some(ShortcutAction::ToggleDarkReader),
                    "s" if shift => return Some(ShortcutAction::CaptureScreenshot),
                    "w" => return Some(ShortcutAction::CloseTab),
                    "l" => return Some(ShortcutAction::FocusUrlBar),
                    "f" => return Some(ShortcutAction::FindInPage),
                    "h" => return Some(ShortcutAction::ToggleHistory),
                    "," => return Some(ShortcutAction::ToggleSettings),
                    "b" => return Some(ShortcutAction::ToggleSidebar),
                    "\\" => return Some(ShortcutAction::ToggleSplitView),
                    "m" => return Some(ShortcutAction::ToggleMute),
                    "r" => return Some(ShortcutAction::Reload),
                    "=" | "+" => return Some(ShortcutAction::ZoomIn),
                    "-" | "_" => return Some(ShortcutAction::ZoomOut),
                    "0" => return Some(ShortcutAction::ZoomReset),
                    "1" => return Some(ShortcutAction::SwitchToTab(0)),
                    "2" => return Some(ShortcutAction::SwitchToTab(1)),
                    "3" => return Some(ShortcutAction::SwitchToTab(2)),
                    "4" => return Some(ShortcutAction::SwitchToTab(3)),
                    "5" => return Some(ShortcutAction::SwitchToTab(4)),
                    "6" => return Some(ShortcutAction::SwitchToTab(5)),
                    "7" => return Some(ShortcutAction::SwitchToTab(6)),
                    "8" => return Some(ShortcutAction::SwitchToTab(7)),
                    "9" => return Some(ShortcutAction::SwitchToTab(8)),
                    _ => {}
                },
                _ => match event.physical_key {
                    PhysicalKey::Code(KeyCode::KeyT) => {
                        return Some(if shift {
                            ShortcutAction::ReopenClosedTab
                        } else {
                            ShortcutAction::NewTab
                        });
                    }
                    PhysicalKey::Code(KeyCode::KeyW) => return Some(ShortcutAction::CloseTab),
                    PhysicalKey::Code(KeyCode::KeyL) => return Some(ShortcutAction::FocusUrlBar),
                    PhysicalKey::Code(KeyCode::KeyF) => return Some(ShortcutAction::FindInPage),
                    PhysicalKey::Code(KeyCode::KeyR) => return Some(ShortcutAction::Reload),
                    PhysicalKey::Code(KeyCode::Equal | KeyCode::NumpadAdd) => {
                        return Some(ShortcutAction::ZoomIn);
                    }
                    PhysicalKey::Code(KeyCode::Minus | KeyCode::NumpadSubtract) => {
                        return Some(ShortcutAction::ZoomOut);
                    }
                    PhysicalKey::Code(KeyCode::Digit0 | KeyCode::Numpad0) => {
                        return Some(ShortcutAction::ZoomReset);
                    }
                    _ => {}
                },
            }
        }

        None
    }

    /// Forwards key down, char, and key up events to CEF when the web viewport has focus.
    pub fn handle_key_event(&self, event: &WinitKeyEvent, host: &BrowserHost) {
        let mut modifiers = self.cef_modifiers();
        if event.repeat {
            modifiers |= cef_event_flags_t::CEF_EVENTFLAG_IS_REPEAT.0 as u32;
        }

        let vk = winit_key_to_vk(&event.logical_key, event.physical_key);
        let key_type = match event.state {
            ElementState::Pressed => KeyEventType::RAWKEYDOWN,
            ElementState::Released => KeyEventType::KEYUP,
        };

        let cef_event = KeyEvent {
            type_: key_type,
            modifiers,
            windows_key_code: vk,
            native_key_code: vk,
            is_system_key: 0,
            character: 0,
            unmodified_character: 0,
            focus_on_editable_field: 0,
            ..Default::default()
        };
        host.send_key_event(Some(&cef_event));

        if event.state == ElementState::Pressed
            && !self.modifiers.control_key()
            && !self.modifiers.alt_key()
            && let Some(text) = event.text.as_deref()
        {
            for code_unit in text.encode_utf16() {
                if code_unit >= 0x20 || code_unit == 0x0D {
                    let char_event = KeyEvent {
                        type_: KeyEventType::CHAR,
                        modifiers,
                        windows_key_code: code_unit as i32,
                        native_key_code: code_unit as i32,
                        is_system_key: 0,
                        character: code_unit,
                        unmodified_character: code_unit,
                        focus_on_editable_field: 0,
                        ..Default::default()
                    };
                    host.send_key_event(Some(&char_event));
                }
            }
        }
    }
}

fn map_mouse_button(button: MouseButton) -> Option<MouseButtonType> {
    match button {
        MouseButton::Left => Some(MouseButtonType::LEFT),
        MouseButton::Middle => Some(MouseButtonType::MIDDLE),
        MouseButton::Right => Some(MouseButtonType::RIGHT),
        _ => None,
    }
}

/// Maps `winit` keys to Windows Virtual-Key (VK) codes expected by Chromium/CEF.
fn winit_key_to_vk(logical: &Key, physical: PhysicalKey) -> i32 {
    match logical {
        Key::Named(named) => match named {
            NamedKey::Backspace => 0x08,
            NamedKey::Tab => 0x09,
            NamedKey::Enter => 0x0D,
            NamedKey::Shift => 0x10,
            NamedKey::Control => 0x11,
            NamedKey::Alt => 0x12,
            NamedKey::Pause => 0x13,
            NamedKey::CapsLock => 0x14,
            NamedKey::Escape => 0x1B,
            NamedKey::Space => 0x20,
            NamedKey::PageUp => 0x21,
            NamedKey::PageDown => 0x22,
            NamedKey::End => 0x23,
            NamedKey::Home => 0x24,
            NamedKey::ArrowLeft => 0x25,
            NamedKey::ArrowUp => 0x26,
            NamedKey::ArrowRight => 0x27,
            NamedKey::ArrowDown => 0x28,
            NamedKey::Insert => 0x2D,
            NamedKey::Delete => 0x2E,
            NamedKey::F1 => 0x70,
            NamedKey::F2 => 0x71,
            NamedKey::F3 => 0x72,
            NamedKey::F4 => 0x73,
            NamedKey::F5 => 0x74,
            NamedKey::F6 => 0x75,
            NamedKey::F7 => 0x76,
            NamedKey::F8 => 0x77,
            NamedKey::F9 => 0x78,
            NamedKey::F10 => 0x79,
            NamedKey::F11 => 0x7A,
            NamedKey::F12 => 0x7B,
            _ => physical_to_vk(physical),
        },
        _ => physical_to_vk(physical),
    }
}

fn physical_to_vk(physical: PhysicalKey) -> i32 {
    let PhysicalKey::Code(code) = physical else {
        return 0;
    };
    match code {
        KeyCode::KeyA => 0x41,
        KeyCode::KeyB => 0x42,
        KeyCode::KeyC => 0x43,
        KeyCode::KeyD => 0x44,
        KeyCode::KeyE => 0x45,
        KeyCode::KeyF => 0x46,
        KeyCode::KeyG => 0x47,
        KeyCode::KeyH => 0x48,
        KeyCode::KeyI => 0x49,
        KeyCode::KeyJ => 0x4A,
        KeyCode::KeyK => 0x4B,
        KeyCode::KeyL => 0x4C,
        KeyCode::KeyM => 0x4D,
        KeyCode::KeyN => 0x4E,
        KeyCode::KeyO => 0x4F,
        KeyCode::KeyP => 0x50,
        KeyCode::KeyQ => 0x51,
        KeyCode::KeyR => 0x52,
        KeyCode::KeyS => 0x53,
        KeyCode::KeyT => 0x54,
        KeyCode::KeyU => 0x55,
        KeyCode::KeyV => 0x56,
        KeyCode::KeyW => 0x57,
        KeyCode::KeyX => 0x58,
        KeyCode::KeyY => 0x59,
        KeyCode::KeyZ => 0x5A,
        KeyCode::Digit0 => 0x30,
        KeyCode::Digit1 => 0x31,
        KeyCode::Digit2 => 0x32,
        KeyCode::Digit3 => 0x33,
        KeyCode::Digit4 => 0x34,
        KeyCode::Digit5 => 0x35,
        KeyCode::Digit6 => 0x36,
        KeyCode::Digit7 => 0x37,
        KeyCode::Digit8 => 0x38,
        KeyCode::Digit9 => 0x39,
        KeyCode::Numpad0 => 0x60,
        KeyCode::Numpad1 => 0x61,
        KeyCode::Numpad2 => 0x62,
        KeyCode::Numpad3 => 0x63,
        KeyCode::Numpad4 => 0x64,
        KeyCode::Numpad5 => 0x65,
        KeyCode::Numpad6 => 0x66,
        KeyCode::Numpad7 => 0x67,
        KeyCode::Numpad8 => 0x68,
        KeyCode::Numpad9 => 0x69,
        KeyCode::NumpadMultiply => 0x6A,
        KeyCode::NumpadAdd => 0x6B,
        KeyCode::NumpadSubtract => 0x6D,
        KeyCode::NumpadDecimal => 0x6E,
        KeyCode::NumpadDivide => 0x6F,
        KeyCode::Semicolon => 0xBA,
        KeyCode::Equal => 0xBB,
        KeyCode::Comma => 0xBC,
        KeyCode::Minus => 0xBD,
        KeyCode::Period => 0xBE,
        KeyCode::Slash => 0xBF,
        KeyCode::Backquote => 0xC0,
        KeyCode::BracketLeft => 0xDB,
        KeyCode::Backslash => 0xDC,
        KeyCode::BracketRight => 0xDD,
        KeyCode::Quote => 0xDE,
        KeyCode::Enter | KeyCode::NumpadEnter => 0x0D,
        KeyCode::Space => 0x20,
        KeyCode::Tab => 0x09,
        KeyCode::Backspace => 0x08,
        KeyCode::Escape => 0x1B,
        KeyCode::Delete => 0x2E,
        KeyCode::Insert => 0x2D,
        KeyCode::Home => 0x24,
        KeyCode::End => 0x23,
        KeyCode::PageUp => 0x21,
        KeyCode::PageDown => 0x22,
        KeyCode::ArrowLeft => 0x25,
        KeyCode::ArrowUp => 0x26,
        KeyCode::ArrowRight => 0x27,
        KeyCode::ArrowDown => 0x28,
        KeyCode::ShiftLeft | KeyCode::ShiftRight => 0x10,
        KeyCode::ControlLeft | KeyCode::ControlRight => 0x11,
        KeyCode::AltLeft | KeyCode::AltRight => 0x12,
        _ => 0,
    }
}
