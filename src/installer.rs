#![windows_subsystem = "windows"]

use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::Command;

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

    if !marker.exists() || !exe_path.exists() {
        let _ = fs::create_dir_all(&target_dir);
        let decoder = GzDecoder::new(Cursor::new(PAYLOAD));
        let mut archive = Archive::new(decoder);
        if archive.unpack(&target_dir).is_ok() {
            let _ = fs::write(&marker, VERSION);
            create_shortcuts(&exe_path);
        }
    }

    if exe_path.exists() {
        let mut cmd = Command::new(&exe_path);
        cmd.current_dir(&target_dir);
        let _ = cmd.spawn();
    }
}
