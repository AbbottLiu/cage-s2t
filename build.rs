use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=assets/app.ico");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let rc_path = manifest_dir.join("assets").join("app.rc");
    if !rc_path.exists() {
        return;
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();

    if target_env == "gnu" {
        let obj_path = out_dir.join("cage_s2t_res.o");
        if let Some(windres) = find_windres() {
            let status = Command::new(&windres)
                .arg("-i")
                .arg(&rc_path)
                .arg("-I")
                .arg(manifest_dir.join("assets"))
                .arg("-o")
                .arg(&obj_path)
                .arg("-O")
                .arg("coff")
                .arg("--codepage=65001")
                .status();
            match status {
                Ok(s) if s.success() => {
                    println!("cargo:rustc-link-arg={}", obj_path.display());
                    return;
                }
                Ok(s) => {
                    println!(
                        "cargo:warning=windres ({}) exited with status {}",
                        windres.display(),
                        s
                    );
                }
                Err(e) => {
                    println!(
                        "cargo:warning=failed to run windres ({}): {e}",
                        windres.display()
                    );
                }
            }
        } else {
            println!("cargo:warning=windres not found; building Windows exe without embedded .ico resource");
        }
    } else if target_env == "msvc" {
        let res_path = out_dir.join("cage_s2t_res.res");
        let status = Command::new("rc.exe")
            .arg("/fo")
            .arg(&res_path)
            .arg("/I")
            .arg(manifest_dir.join("assets"))
            .arg(&rc_path)
            .status();
        if let Ok(s) = status {
            if s.success() {
                println!("cargo:rustc-link-arg={}", res_path.display());
            }
        }
    }
}

fn find_windres() -> Option<PathBuf> {
    let candidates = [
        "windres.exe",
        "windres",
        "x86_64-w64-mingw32-windres.exe",
        "x86_64-w64-mingw32-windres",
        r"D:\program\devtools\winlibs\mingw64\bin\windres.exe",
        r"C:\msys64\mingw64\bin\windres.exe",
    ];
    for c in candidates {
        let p = Path::new(c);
        if p.is_absolute() {
            if p.exists() {
                return Some(p.to_path_buf());
            }
        } else if Command::new(c).arg("--version").output().is_ok() {
            return Some(PathBuf::from(c));
        }
    }
    None
}
