use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Mutex, mpsc};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::browser::{Bookmark, BrowserEvent, TabId};

/// Built-in dark New Tab start page URL sentinel.
pub const NEWTAB_SENTINEL: &str = "about:newtab";

/// Persisted browser session state saved to `session.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedSession {
    pub tabs: Vec<String>,
    pub active_index: usize,
    #[serde(default = "default_true")]
    pub adblock_enabled: bool,
    #[serde(default)]
    pub tab_pinned: Vec<bool>,
    #[serde(default)]
    pub tab_workspaces: Vec<usize>,
    #[serde(default)]
    pub active_workspace: usize,
}

/// Supported search engines for the omnibox and New Tab page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SearchEngine {
    #[default]
    DuckDuckGo,
    Google,
    Brave,
}

impl SearchEngine {
    pub const ALL: [SearchEngine; 3] = [
        SearchEngine::DuckDuckGo,
        SearchEngine::Google,
        SearchEngine::Brave,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SearchEngine::DuckDuckGo => "DuckDuckGo",
            SearchEngine::Google => "Google",
            SearchEngine::Brave => "Brave Search",
        }
    }

    pub fn search_url(self, encoded_query: &str) -> String {
        match self {
            SearchEngine::DuckDuckGo => format!("https://duckduckgo.com/?q={encoded_query}"),
            SearchEngine::Google => format!("https://www.google.com/search?q={encoded_query}"),
            SearchEngine::Brave => format!("https://search.brave.com/search?q={encoded_query}"),
        }
    }

    fn base_prefix(self) -> &'static str {
        match self {
            SearchEngine::DuckDuckGo => "https://duckduckgo.com/?q=",
            SearchEngine::Google => "https://www.google.com/search?q=",
            SearchEngine::Brave => "https://search.brave.com/search?q=",
        }
    }
}

/// User-configurable browser settings persisted to `settings.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    #[serde(default)]
    pub search_engine: SearchEngine,
    #[serde(default = "default_true")]
    pub show_bookmarks_bar: bool,
    #[serde(default)]
    pub vertical_tabs: bool,
    #[serde(default = "default_true")]
    pub adblock_enabled: bool,
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
    #[serde(default)]
    pub dark_reader_enabled: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            search_engine: SearchEngine::DuckDuckGo,
            show_bookmarks_bar: true,
            vertical_tabs: false,
            adblock_enabled: true,
            auto_check_updates: true,
            dark_reader_enabled: false,
        }
    }
}

/// A visited URL recorded in browsing history (`history.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub url: String,
    pub title: String,
    pub visits: u32,
    pub last_visited: u64,
}

fn default_true() -> bool {
    true
}

/// Returns a persistent user profile directory (`%LOCALAPPDATA%\NeoWeb\UserData\neoweb_data`)
/// so bookmarks, history, settings, and open tabs survive auto-updates.
pub fn app_data_dir() -> PathBuf {
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
        let dir = PathBuf::from(local_app_data)
            .join("NeoWeb")
            .join("UserData")
            .join("neoweb_data");
        if std::fs::create_dir_all(&dir).is_ok() {
            return dir;
        }
    }
    let base = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|p| p.to_path_buf()))
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join("neoweb_data");
    if std::fs::create_dir_all(&dir).is_ok() {
        return dir;
    }
    let fallback = std::env::temp_dir().join("neoweb_browser_data");
    let _ = std::fs::create_dir_all(&fallback);
    fallback
}

/// Returns the user's Downloads directory (falling back to `app_data_dir()/downloads`).
pub fn downloads_dir() -> PathBuf {
    if let Some(profile) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        let dl = PathBuf::from(profile).join("Downloads");
        if dl.is_dir() || std::fs::create_dir_all(&dl).is_ok() {
            return dl;
        }
    }
    let fallback = app_data_dir().join("downloads");
    let _ = std::fs::create_dir_all(&fallback);
    fallback
}

pub fn default_bookmarks() -> Vec<Bookmark> {
    vec![
        Bookmark {
            title: String::from("Wikipedia"),
            url: String::from("https://www.wikipedia.org/"),
        },
        Bookmark {
            title: String::from("GitHub"),
            url: String::from("https://github.com/"),
        },
        Bookmark {
            title: String::from("Hacker News"),
            url: String::from("https://news.ycombinator.com/"),
        },
        Bookmark {
            title: String::from("DuckDuckGo"),
            url: String::from("https://duckduckgo.com/"),
        },
        Bookmark {
            title: String::from("Example"),
            url: String::from("https://example.com/"),
        },
    ]
}

pub fn load_bookmarks() -> Vec<Bookmark> {
    let path = app_data_dir().join("bookmarks.json");
    if let Ok(text) = std::fs::read_to_string(&path)
        && let Ok(list) = serde_json::from_str::<Vec<Bookmark>>(&text)
        && !list.is_empty()
    {
        return list;
    }
    default_bookmarks()
}

pub fn save_bookmarks(bookmarks: &[Bookmark]) {
    let path = app_data_dir().join("bookmarks.json");
    if let Ok(json) = serde_json::to_string_pretty(bookmarks) {
        let _ = std::fs::write(path, json);
    }
}

pub fn load_settings() -> AppSettings {
    let path = app_data_dir().join("settings.json");
    if let Ok(text) = std::fs::read_to_string(&path)
        && let Ok(s) = serde_json::from_str::<AppSettings>(&text)
    {
        return s;
    }
    AppSettings::default()
}

pub fn save_settings(settings: &AppSettings) {
    let path = app_data_dir().join("settings.json");
    if let Ok(json) = serde_json::to_string_pretty(settings) {
        let _ = std::fs::write(path, json);
    }
}

pub fn load_history() -> Vec<HistoryEntry> {
    let path = app_data_dir().join("history.json");
    if let Ok(text) = std::fs::read_to_string(&path)
        && let Ok(list) = serde_json::from_str::<Vec<HistoryEntry>>(&text)
    {
        return list;
    }
    Vec::new()
}

pub fn save_history(history: &[HistoryEntry]) {
    let path = app_data_dir().join("history.json");
    if let Ok(json) = serde_json::to_string_pretty(history) {
        let _ = std::fs::write(path, json);
    }
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn load_session() -> Option<SavedSession> {
    let path = app_data_dir().join("session.json");
    let text = std::fs::read_to_string(&path).ok()?;
    let session = serde_json::from_str::<SavedSession>(&text).ok()?;
    if session.tabs.is_empty() {
        return None;
    }
    Some(session)
}

pub fn save_session(
    tabs: &[String],
    active_index: usize,
    adblock_enabled: bool,
    tab_pinned: &[bool],
    tab_workspaces: &[usize],
    active_workspace: usize,
) {
    let path = app_data_dir().join("session.json");
    let session = SavedSession {
        tabs: tabs.to_vec(),
        active_index,
        adblock_enabled,
        tab_pinned: tab_pinned.to_vec(),
        tab_workspaces: tab_workspaces.to_vec(),
        active_workspace,
    };
    if let Ok(json) = serde_json::to_string_pretty(&session) {
        let _ = std::fs::write(path, json);
    }
}

/// Returns the NeoWeb screenshots directory (`%USERPROFILE%\Pictures\NeoWeb`).
pub fn screenshots_dir() -> PathBuf {
    if let Some(profile) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        let dir = PathBuf::from(profile).join("Pictures").join("NeoWeb");
        if dir.is_dir() || std::fs::create_dir_all(&dir).is_ok() {
            return dir;
        }
    }
    let fallback = app_data_dir().join("screenshots");
    let _ = std::fs::create_dir_all(&fallback);
    fallback
}

// ---------------------------------------------------------------------------
// Built-in Ad & Tracker Blocker
// ---------------------------------------------------------------------------

const BLOCKED_DOMAINS: &[&str] = &[
    "doubleclick.net",
    "googlesyndication.com",
    "googleadservices.com",
    "google-analytics.com",
    "googletagmanager.com",
    "googletagservices.com",
    "adservice.google.com",
    "pagead2.googlesyndication.com",
    "ads.yahoo.com",
    "amazon-adsystem.com",
    "adnxs.com",
    "adsrvr.org",
    "adform.net",
    "criteo.com",
    "criteo.net",
    "outbrain.com",
    "taboola.com",
    "scorecardresearch.com",
    "quantserve.com",
    "rubiconproject.com",
    "pubmatic.com",
    "openx.net",
    "casalemedia.com",
    "moatads.com",
    "hotjar.com",
    "mixpanel.com",
    "segment.io",
    "amplitude.com",
    "clarity.ms",
    "connect.facebook.net",
    "pixel.facebook.com",
    "ads-twitter.com",
    "analytics.tiktok.com",
    "bat.bing.com",
    "popads.net",
    "propellerads.com",
    "zedo.com",
    "revcontent.com",
    "mgid.com",
];

/// Returns `true` if `url` belongs to a known ad or tracker domain.
pub fn is_blocked_ad_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let Some((_, rest)) = lower.split_once("://") else {
        return false;
    };
    let host_port = rest.split('/').next().unwrap_or("");
    let host = host_port.split(':').next().unwrap_or(host_port);
    if host.is_empty() {
        return false;
    }

    BLOCKED_DOMAINS
        .iter()
        .any(|&domain| host == domain || host.ends_with(&format!(".{domain}")))
}

// ---------------------------------------------------------------------------
// Custom Dark NeoWeb New Tab Start Page
// ---------------------------------------------------------------------------

pub fn newtab_file_url(engine: SearchEngine) -> String {
    let path = app_data_dir().join("newtab.html");
    let html = NEWTAB_HTML
        .replace("__SEARCH_NAME__", engine.label())
        .replace("__SEARCH_BASE__", engine.base_prefix());
    let _ = std::fs::write(&path, html);
    let normalized = path.to_string_lossy().replace('\\', "/");
    if normalized.starts_with('/') {
        format!("file://{normalized}")
    } else {
        format!("file:///{normalized}")
    }
}

pub fn is_newtab_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower == NEWTAB_SENTINEL || lower.ends_with("/newtab.html")
}

const NEWTAB_HTML: &str = r##"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<title>NeoWeb — New Tab</title>
<style>
  :root {
    --bg: #0f1118;
    --surface: #181c26;
    --surface-hover: #212636;
    --border: #282e40;
    --accent: #5698ff;
    --cyan: #22d3ee;
    --violet: #8b5cf6;
    --text: #ecf0f8;
    --muted: #8b95ab;
  }
  * { box-sizing: border-box; margin: 0; padding: 0; }
  body {
    min-height: 100vh;
    background:
      radial-gradient(ellipse 65% 45% at 50% 0%, rgba(86, 152, 255, 0.14) 0%, transparent 70%),
      radial-gradient(ellipse 40% 30% at 75% 15%, rgba(139, 92, 246, 0.08) 0%, transparent 70%),
      var(--bg);
    color: var(--text);
    font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    padding: 32px 24px 64px;
  }
  .brand {
    display: flex;
    align-items: center;
    gap: 12px;
    margin-bottom: 18px;
  }
  .brand-name {
    font-size: 28px;
    font-weight: 700;
    letter-spacing: -0.6px;
    background: linear-gradient(135deg, #ecf0f8 20%, #60a5fa 65%, #22d3ee 100%);
    -webkit-background-clip: text;
    -webkit-text-fill-color: transparent;
  }
  .clock-row {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 4px;
    margin-bottom: 26px;
  }
  .clock {
    font-size: 38px;
    font-weight: 300;
    letter-spacing: -1px;
    font-variant-numeric: tabular-nums;
    color: var(--text);
    line-height: 1.1;
  }
  .date {
    font-size: 13px;
    color: var(--muted);
  }
  .search-wrap {
    width: 100%;
    max-width: 580px;
    margin-bottom: 32px;
  }
  .search-box {
    display: flex;
    align-items: center;
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: 26px;
    padding: 5px 7px 5px 20px;
    box-shadow: 0 8px 24px rgba(0, 0, 0, 0.28);
    transition: border-color 0.15s, box-shadow 0.15s;
  }
  .search-box:focus-within {
    border-color: var(--accent);
    box-shadow: 0 0 0 2px rgba(86, 152, 255, 0.14), 0 10px 28px rgba(0, 0, 0, 0.38);
  }
  .search-box input {
    flex: 1;
    min-width: 0;
    background: transparent;
    border: none;
    outline: none;
    color: var(--text);
    font-size: 14.5px;
    padding: 8px 0;
  }
  .search-box input::placeholder { color: var(--muted); }
  .search-box button {
    background: linear-gradient(135deg, #4c8dff, #38bdf8);
    color: #0b101b;
    border: none;
    border-radius: 20px;
    padding: 8px 18px;
    font-size: 13px;
    font-weight: 600;
    cursor: pointer;
    transition: opacity 0.15s;
  }
  .search-box button:hover { opacity: 0.9; }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(170px, 1fr));
    gap: 12px;
    width: 100%;
    max-width: 580px;
  }
  .card {
    display: flex;
    align-items: center;
    gap: 12px;
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: 14px;
    padding: 14px 16px;
    text-decoration: none;
    color: var(--text);
    transition: transform 0.14s, background 0.14s, border-color 0.14s;
  }
  .card:hover {
    background: var(--surface-hover);
    border-color: #3a4259;
    transform: translateY(-2px);
  }
  .badge {
    width: 34px;
    height: 34px;
    border-radius: 10px;
    display: flex;
    align-items: center;
    justify-content: center;
    font-weight: 700;
    font-size: 15px;
    color: #0e1118;
    flex-shrink: 0;
  }
  .card-meta { display: flex; flex-direction: column; overflow: hidden; }
  .card-title { font-size: 13.5px; font-weight: 600; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .card-host { font-size: 11.5px; color: var(--muted); }
  .hints {
    margin-top: 38px;
    font-size: 12px;
    color: var(--muted);
    display: flex;
    gap: 16px;
    flex-wrap: wrap;
    justify-content: center;
  }
  kbd {
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: 5px;
    padding: 2px 6px;
    font-size: 11px;
    color: var(--text);
  }
</style>
</head>
<body>
  <div class="brand">
    <svg width="38" height="38" viewBox="0 0 64 64" fill="none">
      <defs>
        <linearGradient id="g" x1="8" y1="8" x2="56" y2="56" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stop-color="#22d3ee"/>
          <stop offset="50%" stop-color="#4c8dff"/>
          <stop offset="100%" stop-color="#8b5cf6"/>
        </linearGradient>
      </defs>
      <rect width="64" height="64" rx="16" fill="#141824" stroke="#283046" stroke-width="2"/>
      <path d="M18 46V18L46 46V18" stroke="url(#g)" stroke-width="6" stroke-linecap="round" stroke-linejoin="round"/>
      <circle cx="48" cy="16" r="4" fill="#22d3ee"/>
    </svg>
    <span class="brand-name">NeoWeb</span>
  </div>
  <div class="clock-row">
    <span class="clock" id="clock"></span>
    <span class="date" id="date"></span>
  </div>
  <form class="search-wrap" id="searchForm">
    <div class="search-box">
      <input id="q" type="text" placeholder="Search with __SEARCH_NAME__ or enter a URL..." />
      <button type="submit">Search</button>
    </div>
  </form>
  <div class="grid">
    <a class="card" href="https://www.wikipedia.org/">
      <div class="badge" style="background:#60a5fa">W</div>
      <div class="card-meta"><span class="card-title">Wikipedia</span><span class="card-host">wikipedia.org</span></div>
    </a>
    <a class="card" href="https://github.com/">
      <div class="badge" style="background:#a78bfa">G</div>
      <div class="card-meta"><span class="card-title">GitHub</span><span class="card-host">github.com</span></div>
    </a>
    <a class="card" href="https://news.ycombinator.com/">
      <div class="badge" style="background:#fb923c">Y</div>
      <div class="card-meta"><span class="card-title">Hacker News</span><span class="card-host">ycombinator.com</span></div>
    </a>
    <a class="card" href="https://www.youtube.com/">
      <div class="badge" style="background:#f87171">▶</div>
      <div class="card-meta"><span class="card-title">YouTube</span><span class="card-host">youtube.com</span></div>
    </a>
    <a class="card" href="https://duckduckgo.com/">
      <div class="badge" style="background:#34d399">D</div>
      <div class="card-meta"><span class="card-title">DuckDuckGo</span><span class="card-host">duckduckgo.com</span></div>
    </a>
    <a class="card" href="https://example.com/">
      <div class="badge" style="background:#facc15">E</div>
      <div class="card-meta"><span class="card-title">Example</span><span class="card-host">example.com</span></div>
    </a>
  </div>
  <div class="hints">
    <span><kbd>Ctrl+K</kbd> Palette</span>
    <span><kbd>Ctrl+\</kbd> Split View</span>
    <span><kbd>Ctrl+B</kbd> Sidebar</span>
    <span><kbd>Ctrl+Shift+D</kbd> Dark Reader</span>
    <span><kbd>Ctrl+Shift+S</kbd> Screenshot</span>
    <span><kbd>Ctrl+,</kbd> Settings</span>
  </div>
<script>
  function tick() {
    const now = new Date();
    document.getElementById('clock').textContent = now.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
    document.getElementById('date').textContent = now.toLocaleDateString([], { weekday: 'long', month: 'long', day: 'numeric' });
  }
  tick();
  setInterval(tick, 15000);
  document.getElementById('searchForm').addEventListener('submit', function(e) {
    e.preventDefault();
    const val = document.getElementById('q').value.trim();
    if (!val) return;
    if (/^https?:\/\//i.test(val)) {
      window.location.href = val;
    } else if (!/\s/.test(val) && val.includes('.')) {
      window.location.href = 'https://' + val;
    } else {
      window.location.href = '__SEARCH_BASE__' + encodeURIComponent(val);
    }
  });
</script>
</body>
</html>
"##;

// ---------------------------------------------------------------------------
// Background Favicon Fetcher & Decoder (PNG / ICO / JPEG / WebP -> 32x32 RGBA)
// ---------------------------------------------------------------------------

static IN_FLIGHT_FAVICONS: std::sync::OnceLock<Mutex<HashSet<(TabId, String)>>> =
    std::sync::OnceLock::new();

pub fn spawn_favicon_fetch(tab_id: TabId, url: String, tx: mpsc::Sender<BrowserEvent>) {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return;
    }
    let set = IN_FLIGHT_FAVICONS.get_or_init(|| Mutex::new(HashSet::new()));
    if let Ok(mut guard) = set.lock()
        && !guard.insert((tab_id, url.clone()))
    {
        return;
    }

    std::thread::spawn(move || {
        let result = fetch_and_decode_favicon(&url);
        if let Ok(mut guard) = IN_FLIGHT_FAVICONS
            .get_or_init(|| Mutex::new(HashSet::new()))
            .lock()
        {
            guard.remove(&(tab_id, url.clone()));
        }
        if let Some((rgba, width, height)) = result {
            let _ = tx.send(BrowserEvent::FaviconLoaded {
                tab_id,
                rgba,
                width,
                height,
            });
        }
    });
}

fn fetch_and_decode_favicon(url: &str) -> Option<(Vec<u8>, u32, u32)> {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(5)))
        .build();
    let agent = ureq::Agent::new_with_config(config);
    let mut response = agent.get(url).call().ok()?;
    let bytes = response.body_mut().read_to_vec().ok()?;
    if bytes.is_empty() || bytes.len() > 2 * 1024 * 1024 {
        return None;
    }
    let img = image::load_from_memory(&bytes).ok()?;
    let resized = img
        .resize_exact(32, 32, image::imageops::FilterType::Triangle)
        .to_rgba8();
    let (w, h) = resized.dimensions();
    Some((resized.into_raw(), w, h))
}
