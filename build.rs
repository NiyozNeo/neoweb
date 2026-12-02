use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/neoweb.ico");
    println!("cargo:rerun-if-changed=assets/neoweb.rc");

    #[cfg(target_os = "windows")]
    {
        let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR not set"));
        let res_path = out_dir.join("neoweb.res");
        let rc_bin = if Command::new("rc.exe").arg("/?").output().is_ok() {
            PathBuf::from("rc.exe")
        } else {
            PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin\10.0.26100.0\x64\rc.exe")
        };
        let status = Command::new(rc_bin)
            .args([
                "/nologo",
                "/I",
                "assets",
                "/fo",
                res_path.to_str().expect("valid utf-8 path"),
                "assets/neoweb.rc",
            ])
            .status();

        if let Ok(s) = status
            && s.success()
        {
            println!("cargo:rustc-link-arg-bins={}", res_path.display());
        } else {
            println!("cargo:warning=rc.exe not found or failed; skipping embedded .exe icon");
        }
    }
}
