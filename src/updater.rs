use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Deserialize;

/// Current browser version compiled from `Cargo.toml`.
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Bundled CEF runtime version; matching releases use fast in-place binary patches instead of the full 190 MB installer.
pub const CURRENT_CEF_VERSION: &str = "158.0.0";

/// Live release manifest served by `neoweb.neow.pro`.
pub const RELEASES_URL: &str = "https://neoweb.neow.pro/releases.json";
const RELEASES_ORIGIN: &str = "https://neoweb.neow.pro";

#[derive(Debug, Deserialize)]
struct ReleaseManifest {
    latest: String,
    releases: Vec<ReleaseInfo>,
}

/// Metadata for a single downloadable NeoWeb release from `releases.json`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseInfo {
    pub version: String,
    #[serde(default)]
    pub filename: String,
    pub download_url: String,
    #[serde(default)]
    pub size_bytes: u64,
    #[serde(default)]
    pub size_label: String,
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub cef_version: String,
    #[serde(default)]
    pub patch_url: String,
    #[serde(default)]
    pub patch_size_bytes: u64,
    #[serde(default)]
    pub patch_size_label: String,
    #[serde(default)]
    pub patch_sha256: String,
}

impl ReleaseInfo {
    /// Returns `true` when this release can be applied as a small binary patch over the
    /// existing CEF runtime instead of re-downloading the full installer.
    pub fn use_fast_patch(&self) -> bool {
        self.cef_version == CURRENT_CEF_VERSION
            && !self.patch_url.is_empty()
            && !self.patch_sha256.is_empty()
    }

    pub fn effective_download_url(&self) -> String {
        let raw = if self.use_fast_patch() {
            &self.patch_url
        } else {
            &self.download_url
        };
        if raw.starts_with("http://") || raw.starts_with("https://") {
            raw.clone()
        } else {
            format!("{}/{}", RELEASES_ORIGIN, raw.trim_start_matches('/'))
        }
    }

    pub fn effective_sha256(&self) -> &str {
        if self.use_fast_patch() {
            &self.patch_sha256
        } else {
            &self.sha256
        }
    }

    pub fn effective_size_bytes(&self) -> u64 {
        if self.use_fast_patch() && self.patch_size_bytes > 0 {
            self.patch_size_bytes
        } else {
            self.size_bytes
        }
    }

    pub fn effective_size_label(&self) -> String {
        if self.use_fast_patch() && !self.patch_size_label.is_empty() {
            format!("{} patch", self.patch_size_label)
        } else {
            self.size_label.clone()
        }
    }
}

/// Live state of the background auto-updater.
#[derive(Debug, Clone)]
pub enum UpdateStatus {
    Idle,
    Checking,
    UpToDate,
    Available(ReleaseInfo),
    Downloading {
        version: String,
        downloaded: u64,
        total: u64,
    },
    Verifying {
        version: String,
    },
    ReadyToInstall {
        version: String,
        installer_path: PathBuf,
        is_patch: bool,
    },
    Error(String),
}

/// Thread-safe auto-updater that checks `neoweb.neow.pro/releases.json`,
/// streams the single-EXE installer with progress, verifies SHA-256, and hands off install.
#[derive(Clone)]
pub struct AutoUpdater {
    status: Arc<Mutex<UpdateStatus>>,
    dirty: Arc<AtomicBool>,
}

impl AutoUpdater {
    pub fn new() -> Self {
        Self {
            status: Arc::new(Mutex::new(UpdateStatus::Idle)),
            dirty: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn status(&self) -> UpdateStatus {
        self.status
            .lock()
            .map(|s| s.clone())
            .unwrap_or(UpdateStatus::Idle)
    }

    pub fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::AcqRel)
    }

    fn set_status(&self, next: UpdateStatus) {
        if let Ok(mut guard) = self.status.lock() {
            *guard = next;
        }
        self.dirty.store(true, Ordering::Release);
    }

    /// Checks `RELEASES_URL` in a background thread (optionally after `delay`).
    pub fn check_for_updates(&self, delay: Option<Duration>) {
        {
            let Ok(guard) = self.status.lock() else {
                return;
            };
            if matches!(
                *guard,
                UpdateStatus::Checking
                    | UpdateStatus::Downloading { .. }
                    | UpdateStatus::Verifying { .. }
                    | UpdateStatus::ReadyToInstall { .. }
            ) {
                return;
            }
        }

        if delay.is_none() {
            self.set_status(UpdateStatus::Checking);
        }

        let updater = self.clone();
        std::thread::spawn(move || {
            if let Some(d) = delay {
                std::thread::sleep(d);
                updater.set_status(UpdateStatus::Checking);
            }

            match fetch_latest_release() {
                Ok(Some(release)) => {
                    updater.set_status(UpdateStatus::Available(release));
                }
                Ok(None) => {
                    updater.set_status(UpdateStatus::UpToDate);
                }
                Err(err) => {
                    // Silent failure on automatic background startup check; visible on manual check.
                    if delay.is_some() {
                        updater.set_status(UpdateStatus::Idle);
                    } else {
                        updater.set_status(UpdateStatus::Error(err));
                    }
                }
            }
        });
    }

    /// Downloads the currently `Available` release installer, verifies its SHA-256,
    /// and transitions to `ReadyToInstall`.
    pub fn download_update(&self) {
        let release = {
            let Ok(guard) = self.status.lock() else {
                return;
            };
            match &*guard {
                UpdateStatus::Available(rel) => rel.clone(),
                _ => return,
            }
        };

        let updater = self.clone();
        let version = release.version.clone();
        let is_patch = release.use_fast_patch();
        let total_expected = release.effective_size_bytes();

        updater.set_status(UpdateStatus::Downloading {
            version: version.clone(),
            downloaded: 0,
            total: total_expected,
        });

        std::thread::spawn(move || {
            match download_and_verify(&release, &updater) {
                Ok(installer_path) => {
                    updater.set_status(UpdateStatus::ReadyToInstall {
                        version,
                        installer_path,
                        is_patch,
                    });
                }
                Err(err) => {
                    updater.set_status(UpdateStatus::Error(err));
                }
            }
        });
    }

    /// Applies a fast binary patch in-place (reusing the existing CEF runtime!) or spawns
    /// the full installer with `--wait-pid <current_pid>` when CEF itself changed.
    pub fn launch_installer(&self) -> bool {
        let (installer_path, is_patch) = {
            let Ok(guard) = self.status.lock() else {
                return false;
            };
            match &*guard {
                UpdateStatus::ReadyToInstall {
                    installer_path,
                    is_patch,
                    ..
                } => (installer_path.clone(), *is_patch),
                _ => return false,
            }
        };

        if !installer_path.exists() {
            self.set_status(UpdateStatus::Error(
                "Downloaded update file was removed before launch.".to_string(),
            ));
            return false;
        }

        let pid = std::process::id();
        if is_patch {
            #[cfg(target_os = "windows")]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;

                let Ok(current_exe) = std::env::current_exe() else {
                    self.set_status(UpdateStatus::Error(
                        "Could not locate current NeoWeb.exe path.".to_string(),
                    ));
                    return false;
                };
                let src = installer_path.to_string_lossy().replace('\'', "''");
                let dst = current_exe.to_string_lossy().replace('\'', "''");
                let work_dir = current_exe
                    .parent()
                    .map(|p| p.to_string_lossy().replace('\'', "''"))
                    .unwrap_or_default();

                // Wait for NeoWeb.exe to exit, swap the verified binary in place, clean up temp patch, and relaunch.
                let script = format!(
                    "try {{ Wait-Process -Id {pid} -Timeout 15 -ErrorAction SilentlyContinue }} catch {{}}; \
                     Start-Sleep -Milliseconds 300; \
                     Copy-Item -LiteralPath '{src}' -Destination '{dst}' -Force; \
                     Remove-Item -LiteralPath '{src}' -Force -ErrorAction SilentlyContinue; \
                     Start-Process -FilePath '{dst}' -WorkingDirectory '{work_dir}'"
                );
                return match Command::new("powershell.exe")
                    .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script])
                    .creation_flags(CREATE_NO_WINDOW)
                    .spawn()
                {
                    Ok(_) => true,
                    Err(err) => {
                        self.set_status(UpdateStatus::Error(format!(
                            "Failed to launch patch applier: {err}"
                        )));
                        false
                    }
                };
            }
        }

        match Command::new(&installer_path)
            .args(["--wait-pid", &pid.to_string()])
            .spawn()
        {
            Ok(_) => true,
            Err(err) => {
                self.set_status(UpdateStatus::Error(format!(
                    "Failed to launch installer: {err}"
                )));
                false
            }
        }
    }
}

fn updates_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join("NeoWeb").join("updates");
    let _ = fs::create_dir_all(&dir);
    dir
}

fn fetch_latest_release() -> Result<Option<ReleaseInfo>, String> {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .build()
        .new_agent();

    let mut resp = agent
        .get(RELEASES_URL)
        .header("User-Agent", &format!("NeoWeb/{CURRENT_VERSION}"))
        .call()
        .map_err(|e| format!("Could not reach update server: {e}"))?;

    let body = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("Failed reading update manifest: {e}"))?;

    let manifest: ReleaseManifest = serde_json::from_str(&body)
        .map_err(|e| format!("Invalid update manifest format: {e}"))?;

    if !is_newer_version(&manifest.latest, CURRENT_VERSION) {
        return Ok(None);
    }

    let release = manifest
        .releases
        .into_iter()
        .find(|r| r.version == manifest.latest)
        .ok_or_else(|| format!("Release {} missing from manifest", manifest.latest))?;

    Ok(Some(release))
}

fn download_and_verify(release: &ReleaseInfo, updater: &AutoUpdater) -> Result<PathBuf, String> {
    let dir = updates_dir();
    let is_patch = release.use_fast_patch();
    let expected_sha = release.effective_sha256();
    let expected_size = release.effective_size_bytes();
    let filename = if is_patch {
        format!("NeoWeb-Patch-{}.exe", release.version)
    } else if release.filename.is_empty() {
        format!("NeoWeb-Setup-{}.exe", release.version)
    } else {
        release.filename.clone()
    };
    let final_path = dir.join(&filename);
    let part_path = dir.join(format!("{filename}.part"));

    // Reuse already-verified update file if present on disk.
    if final_path.exists() && !expected_sha.is_empty() {
        updater.set_status(UpdateStatus::Verifying {
            version: release.version.clone(),
        });
        if let Ok(existing_hash) = sha256_file(&final_path)
            && existing_hash.eq_ignore_ascii_case(expected_sha)
        {
            return Ok(final_path);
        }
        let _ = fs::remove_file(&final_path);
    }

    let url = release.effective_download_url();
    let agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .build()
        .new_agent();

    let mut resp = agent
        .get(&url)
        .header("User-Agent", &format!("NeoWeb/{CURRENT_VERSION}"))
        .call()
        .map_err(|e| format!("Download failed: {e}"))?;

    let content_length = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(expected_size);

    let mut reader = resp.body_mut().as_reader();
    let mut file = File::create(&part_path)
        .map_err(|e| format!("Could not create temp update file: {e}"))?;

    let mut buf = vec![0u8; 64 * 1024];
    let mut downloaded: u64 = 0;
    let mut last_reported: u64 = 0;

    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("Network error while downloading: {e}"))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])
            .map_err(|e| format!("Disk write error: {e}"))?;
        downloaded += n as u64;

        if downloaded.saturating_sub(last_reported) >= 128 * 1024 || downloaded == content_length {
            last_reported = downloaded;
            updater.set_status(UpdateStatus::Downloading {
                version: release.version.clone(),
                downloaded,
                total: content_length,
            });
        }
    }
    file.flush().map_err(|e| format!("Disk flush error: {e}"))?;
    drop(file);

    updater.set_status(UpdateStatus::Verifying {
        version: release.version.clone(),
    });

    if !expected_sha.is_empty() {
        let actual = sha256_file(&part_path)
            .map_err(|e| format!("Failed hashing downloaded update: {e}"))?;
        if !actual.eq_ignore_ascii_case(expected_sha) {
            let _ = fs::remove_file(&part_path);
            return Err("SHA-256 verification failed. Update aborted for safety.".to_string());
        }
    }

    if final_path.exists() {
        let _ = fs::remove_file(&final_path);
    }
    fs::rename(&part_path, &final_path)
        .map_err(|e| format!("Could not finalize downloaded installer: {e}"))?;

    Ok(final_path)
}

/// Parses a `major.minor.patch` version string (with optional leading `v`).
fn parse_semver(v: &str) -> Option<(u64, u64, u64)> {
    let clean = v.trim().trim_start_matches('v').split('-').next()?;
    let mut parts = clean.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

/// Returns `true` when `remote` is strictly newer than `current`.
pub fn is_newer_version(remote: &str, current: &str) -> bool {
    match (parse_semver(remote), parse_semver(current)) {
        (Some(r), Some(c)) => r > c,
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Zero-dependency FIPS 180-4 SHA-256 verifier
// ---------------------------------------------------------------------------

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

struct Sha256 {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_bits: u64,
}

impl Sha256 {
    fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
                0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
            ],
            buf: [0u8; 64],
            buf_len: 0,
            total_bits: 0,
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_bits = self.total_bits.wrapping_add((data.len() as u64) * 8);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.compress(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }

    fn finalize_hex(mut self) -> String {
        let mut pad = [0u8; 64];
        pad[0] = 0x80;
        let rem = self.buf_len;
        let pad_len = if rem < 56 { 56 - rem } else { 120 - rem };
        let total_bits = self.total_bits;
        self.update(&pad[..pad_len.min(64)]);
        if pad_len > 64 {
            let zeros = [0u8; 64];
            self.update(&zeros[..pad_len - 64]);
        }
        self.update(&total_bits.to_be_bytes());

        let mut out = String::with_capacity(64);
        for word in self.state {
            use std::fmt::Write;
            let _ = write!(out, "{word:08x}");
        }
        out
    }
}

pub fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize_hex())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison() {
        assert!(is_newer_version("1.0.1", "1.0.0"));
        assert!(is_newer_version("1.1.0", "1.0.9"));
        assert!(is_newer_version("2.0.0", "1.9.9"));
        assert!(is_newer_version("v1.2.3", "1.2.2"));
        assert!(!is_newer_version("1.0.0", "1.0.0"));
        assert!(!is_newer_version("0.9.9", "1.0.0"));
    }

    #[test]
    fn sha256_known_vectors() {
        let mut h_empty = Sha256::new();
        h_empty.update(b"");
        assert_eq!(
            h_empty.finalize_hex(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );

        let mut h_abc = Sha256::new();
        h_abc.update(b"abc");
        assert_eq!(
            h_abc.finalize_hex(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
