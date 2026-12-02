#![windows_subsystem = "windows"]

use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use flate2::read::GzDecoder;
use tar::Archive;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const PAYLOAD: &[u8] = include_bytes!("../target/neoweb-payload.tar.gz");

fn install_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("NeoWeb").join(VERSION)
}

#[cfg(target_os = "windows")]
fn wait_for_pid_exit(pid: u32, timeout: Duration) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        let out = Command::new("tasklist.exe")
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        match out {
            Ok(o) => {
                let text = String::from_utf8_lossy(&o.stdout);
                if !text.contains(&pid.to_string()) {
                    break;
                }
            }
            Err(_) => break,
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    // Give CEF subprocesses a brief moment to release cache locks.
    std::thread::sleep(Duration::from_millis(350));
}

#[cfg(not(target_os = "windows"))]
fn wait_for_pid_exit(_pid: u32, _timeout: Duration) {}

fn parse_wait_pid() -> Option<u32> {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--wait-pid" {
            return args.next().and_then(|v| v.parse::<u32>().ok());
        }
    }
    None
}

fn create_shortcuts(exe_path: &Path) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let exe_str = exe_path.to_string_lossy().replace('\'', "''");
        let work_dir = exe_path
            .parent()
            .map(|p| p.to_string_lossy().replace('\'', "''"))
            .unwrap_or_default();

        let script = format!(
            "$ws = New-Object -ComObject WScript.Shell; \
             foreach ($dir in @([Environment]::GetFolderPath('Desktop'), \
                                [Environment]::GetFolderPath('Programs'))) {{ \
               if ($dir -and (Test-Path $dir)) {{ \
                 $s = $ws.CreateShortcut((Join-Path $dir 'NeoWeb.lnk')); \
                 $s.TargetPath = '{exe_str}'; \
                 $s.WorkingDirectory = '{work_dir}'; \
                 $s.IconLocation = '{exe_str},0'; \
                 $s.Description = 'NeoWeb Browser'; \
                 $s.Save(); \
               }} \
             }}"
        );

        let _ = Command::new("powershell.exe")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
}

fn main() {
    let target_dir = install_dir();
    let marker = target_dir.join(format!(".installed_{VERSION}"));
    let exe_path = target_dir.join("NeoWeb.exe");

    // Extract first while old process may still be shutting down (versioned directory).
    if !marker.exists() || !exe_path.exists() {
        let _ = fs::create_dir_all(&target_dir);
        let decoder = GzDecoder::new(Cursor::new(PAYLOAD));
        let mut archive = Archive::new(decoder);
        if archive.unpack(&target_dir).is_ok() {
            let _ = fs::write(&marker, VERSION);
            create_shortcuts(&exe_path);
        }
    } else {
        create_shortcuts(&exe_path);
    }

    // If invoked by NeoWeb auto-updater, wait for the previous NeoWeb.exe to exit cleanly.
    if let Some(pid) = parse_wait_pid() {
        wait_for_pid_exit(pid, Duration::from_secs(15));
    }

    if exe_path.exists() {
        let mut cmd = Command::new(&exe_path);
        cmd.current_dir(&target_dir);
        let _ = cmd.spawn();
    }
}
