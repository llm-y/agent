//! Tectonic (2026-12-04, usul pengguna): mesin LaTeX satu binary, paket diunduh saat dipakai, menjalankan BibTeX dan kompilasi
//! ulang sendiri. Dipasang llmy di `<state>/tectonic/bin` tanpa admin: binary resmi GitHub Releases sesuai OS (versi dipatok),
//! diunduh dengan `curl` dan dibuka dengan `tar` (keduanya ada di Linux, macOS, dan Windows 10+). Dipakai verifikasi LaTeX bila
//! `pdflatex` (atau xelatex/lualatex) tidak ada, atau bila `LLMY_LATEX=tectonic`. Folder bin-nya ditaruh di PATH perintah `bash`.

use crate::cancel::Cancel;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const VERSION: &str = "0.17.0";
const BASE: &str = "https://github.com/tectonic-typesetting/tectonic/releases/download";

fn exe() -> &'static str {
    if cfg!(windows) { "tectonic.exe" } else { "tectonic" }
}

/// Nama aset rilis untuk komputer ini, atau None bila tidak ada binary resminya.
pub fn asset() -> Option<String> {
    let triple = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => "x86_64-unknown-linux-musl",
        ("linux", "aarch64") => "aarch64-unknown-linux-musl",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        ("macos", "aarch64") => "aarch64-apple-darwin",
        ("windows", "x86_64") => "x86_64-pc-windows-msvc",
        _ => return None,
    };
    let ext = if cfg!(windows) { "zip" } else { "tar.gz" };
    Some(format!("tectonic-{VERSION}-{triple}.{ext}"))
}

pub fn dir() -> Option<PathBuf> {
    crate::sys::state_dir().map(|d| d.join("tectonic"))
}

pub fn bin_dir() -> Option<PathBuf> {
    dir().map(|d| d.join("bin"))
}

/// Tectonic milik llmy, bila terpasang.
pub fn managed() -> Option<PathBuf> {
    bin_dir().map(|d| d.join(exe())).filter(|p| p.is_file())
}

/// Program di PATH.
pub fn on_path(name: &str) -> Option<PathBuf> {
    let names: Vec<String> = if cfg!(windows) { vec![format!("{name}.exe"), name.to_string()] } else { vec![name.to_string()] };
    std::env::split_paths(&std::env::var_os("PATH")?).flat_map(|d| names.iter().map(move |n| d.join(n)).collect::<Vec<_>>()).find(|p| p.is_file())
}

/// Tectonic yang bisa dipakai: milik llmy dulu, lalu yang ada di PATH.
pub fn bin() -> Option<PathBuf> {
    managed().or_else(|| on_path("tectonic"))
}

/// Unduh dan pasang. Ok(path binary).
pub fn install(cancel: &Cancel) -> Result<PathBuf, String> {
    let a = asset().ok_or_else(|| format!("Tectonic belum punya binary resmi untuk {} {}", std::env::consts::OS, std::env::consts::ARCH))?;
    let d = dir().ok_or("folder state tidak ditemukan")?;
    let bin = d.join("bin");
    std::fs::create_dir_all(&bin).map_err(|e| format!("{}: {e}", bin.display()))?;
    let base = crate::provider::env("LLMY_TECTONIC_URL").unwrap_or_else(|| BASE.into());
    let url = format!("{base}/tectonic%40{VERSION}/{a}");
    let arch = d.join(&a);
    let run = |c: &mut Command, what: &str| -> Result<(), String> {
        let out = c.stdin(Stdio::null()).output().map_err(|e| format!("{what}: {e}"))?;
        if cancel.is_set() {
            return Err("dibatalkan".into());
        }
        if !out.status.success() {
            let e = String::from_utf8_lossy(&out.stderr);
            return Err(format!("{what} gagal: {}", e.trim().chars().take(200).collect::<String>()));
        }
        Ok(())
    };
    run(Command::new("curl").args(["-fsSL", "--retry", "2", "-o"]).arg(&arch).arg(&url), "curl")?;
    let flag = if a.ends_with(".zip") { "-xf" } else { "-xzf" };
    run(Command::new("tar").arg(flag).arg(&arch).arg("-C").arg(&bin), "tar")?;
    let _ = std::fs::remove_file(&arch);
    let exe = bin.join(exe());
    if !exe.is_file() {
        return Err(format!("{} tidak ada sesudah dibuka", exe.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755));
    }
    version(&exe).map(|_| exe)
}

pub fn version(exe: &Path) -> Result<String, String> {
    let out = Command::new(exe).arg("--version").stdin(Stdio::null()).output().map_err(|e| format!("{}: {e}", exe.display()))?;
    let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if out.status.success() && !v.is_empty() { Ok(v) } else { Err(format!("{} --version gagal", exe.display())) }
}

pub fn remove() -> Result<(), String> {
    let d = dir().ok_or("folder state tidak ditemukan")?;
    if d.exists() {
        std::fs::remove_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    Ok(())
}

pub fn status() -> String {
    match (managed(), on_path("tectonic")) {
        (Some(p), _) => format!("Tectonic milik llmy: {} ({})", p.display(), version(&p).unwrap_or_else(|e| e)),
        (None, Some(p)) => format!("Tectonic di PATH: {} (milik sistem)", p.display()),
        (None, None) => "Tectonic belum dipasang. Pasang: llmy tectonic install (atau /tectonic di chat).".into(),
    }
}

/// `llmy tectonic [install|status|remove]`.
pub fn cli(args: &[String]) -> i32 {
    let cancel = Cancel::default();
    let r = match args.first().map(String::as_str).unwrap_or("status") {
        "install" => {
            eprintln!("Mengunduh Tectonic {VERSION} ({})…", asset().unwrap_or_default());
            install(&cancel).map(|p| format!("Tectonic terpasang: {} ({})\nPaket LaTeX diunduh saat pertama kali dipakai.", p.display(), version(&p).unwrap_or_default()))
        }
        "status" => Ok(status()),
        "remove" => remove().map(|_| "Tectonic milik llmy dihapus.".into()),
        _ => Err("pakai: llmy tectonic [install|status|remove]".into()),
    };
    match r {
        Ok(m) => {
            println!("{m}");
            0
        }
        Err(e) => {
            eprintln!("llmy tectonic: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aset_sesuai_os() {
        let a = asset();
        if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            assert_eq!(a.as_deref(), Some("tectonic-0.17.0-x86_64-unknown-linux-musl.tar.gz"));
        }
        if let Some(a) = a {
            assert!(a.starts_with(&format!("tectonic-{VERSION}-")));
        }
    }
}
