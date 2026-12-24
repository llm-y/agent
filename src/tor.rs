//! Tor tanpa admin (2026-12-24, usul pengguna: VPN/proxy gratis): Tor Expert Bundle resmi (BSD-3) dari dist.torproject.org, versi
//! terbaru dari `downloads.json` Tor Browser, SHA-256 dicocokkan dengan `sha256sums-signed-build.txt` versi itu (lewat https; tanda
//! tangan GPG tidak diperiksa). Dipasang di `<state>/tor/bin`, berjalan sebagai proses latar milik llmy (dipakai bersama oleh semua
//! llmy, seperti SearXNG): `SocksPort 127.0.0.1:<port>`, `DataDirectory <state>/tor/data`, siap saat log menulis "Bootstrapped 100%".
//! `--proxy tor`/`/proxy tor` = `socks5h://127.0.0.1:<port>`. `llmy tor install|start|stop|status|remove`.
//! Linux: pustaka bundel (libevent, OpenSSL) di samping binary, tanpa RPATH -> `LD_LIBRARY_PATH` (terbukti dengan bundel 16.0.4).

use crate::cancel::Cancel;
use crate::sys;
use std::fs::File;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const VERSION_URL: &str = "https://aus1.torproject.org/torbrowser/update_3/release/downloads.json";
const DIST: &str = "https://dist.torproject.org";

pub fn dir() -> Option<PathBuf> {
    sys::state_dir().map(|d| d.join("tor"))
}

fn exe(d: &Path) -> PathBuf {
    d.join("bin/tor").join(if cfg!(windows) { "tor.exe" } else { "tor" })
}

pub fn installed() -> bool {
    dir().is_some_and(|d| exe(&d).is_file())
}

/// Nama arsip bundel untuk OS dan arsitektur ini.
pub fn asset(version: &str) -> Option<String> {
    let os = match std::env::consts::OS {
        "linux" => "linux",
        "macos" => "macos",
        "windows" => "windows",
        _ => return None,
    };
    let arch = match (os, std::env::consts::ARCH) {
        (_, "x86_64") => "x86_64",
        ("windows", "x86") => "i686",
        ("linux" | "macos", "aarch64") => "aarch64",
        _ => return None,
    };
    Some(format!("tor-expert-bundle-{os}-{arch}-{version}.tar.gz"))
}

/// (alamat downloads.json, alamat dasar dist); `LLMY_TOR_URL` untuk uji (keduanya di server yang sama).
fn urls() -> (String, String) {
    match crate::provider::env("LLMY_TOR_URL") {
        Some(b) => {
            let b = b.trim_end_matches('/').to_string();
            (format!("{b}/downloads.json"), b)
        }
        None => (VERSION_URL.into(), DIST.into()),
    }
}

fn valid_version(v: &str) -> bool {
    !v.is_empty() && v.len() <= 20 && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '.')
}

/// Pasang versi terbaru; `p` menerima kabar untuk layar. Hasil: versi.
pub fn install(p: &mut dyn FnMut(&str), cancel: &Cancel) -> Result<String, String> {
    let d = dir().ok_or("folder state tidak ditemukan")?;
    let (vurl, dist) = urls();
    p("Mencari versi Tor terbaru…");
    let meta: serde_json::Value = serde_json::from_slice(&crate::update::get(&vurl, 1 << 20)?).map_err(|e| format!("downloads.json: {e}"))?;
    let v = meta["version"].as_str().filter(|v| valid_version(v)).ok_or("downloads.json tanpa versi")?.to_string();
    let a = asset(&v).ok_or_else(|| format!("Tor Expert Bundle tidak tersedia untuk {} {}", std::env::consts::OS, std::env::consts::ARCH))?;
    let sums = String::from_utf8_lossy(&crate::update::get(&format!("{dist}/torbrowser/{v}/sha256sums-signed-build.txt"), 1 << 20)?).into_owned();
    let want = sums
        .lines()
        .find_map(|l| l.split_once(char::is_whitespace).filter(|(_, n)| n.trim().trim_start_matches('*') == a).map(|(h, _)| h.to_ascii_lowercase()))
        .ok_or_else(|| format!("{a} tidak ada di daftar SHA-256 resmi"))?;
    if cancel.is_set() {
        return Err("dibatalkan".into());
    }
    p(&format!("Mengunduh {a} (±35 MB)…"));
    let data = crate::update::get(&format!("{dist}/torbrowser/{v}/{a}"), 200 << 20)?;
    let got = crate::update::hex(&crate::update::sha256(&data));
    if got != want {
        return Err(format!("SHA-256 {a} tidak cocok dengan daftar resmi (unduhan rusak atau diubah); tidak dipasang"));
    }
    stop(&d);
    std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    let tmp = d.join(format!("bin.part-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let arch = d.join(&a);
    std::fs::write(&arch, &data).map_err(|e| format!("{}: {e}", arch.display()))?;
    let out = Command::new("tar").arg("-xzf").arg(&arch).arg("-C").arg(&tmp).stdin(Stdio::null()).output().map_err(|e| format!("tar: {e}"));
    let _ = std::fs::remove_file(&arch);
    let out = out?;
    if !out.status.success() {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(format!("tar gagal: {}", String::from_utf8_lossy(&out.stderr).trim().chars().take(200).collect::<String>()));
    }
    if !tmp.join("tor").join(if cfg!(windows) { "tor.exe" } else { "tor" }).is_file() {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err("isi bundel tidak dikenal (folder tor/ tidak ada)".into());
    }
    let bin = d.join("bin");
    let _ = std::fs::remove_dir_all(&bin);
    std::fs::rename(&tmp, &bin).map_err(|e| format!("{}: {e}", bin.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(exe(&d), std::fs::Permissions::from_mode(0o755));
    }
    let _ = std::fs::write(d.join("versi"), &v);
    Ok(v)
}

fn port_file(d: &Path) -> Option<u16> {
    std::fs::read_to_string(d.join("tor.port")).ok()?.trim().parse().ok()
}

fn alive(port: u16) -> bool {
    TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(300)).is_ok()
}

fn ready(log: &Path) -> bool {
    std::fs::read_to_string(log).is_ok_and(|s| s.contains("Bootstrapped 100%"))
}

/// Persen bootstrap terakhir di log.
fn percent(log: &Path) -> Option<u32> {
    let s = std::fs::read_to_string(log).ok()?;
    s.rmatch_indices("Bootstrapped ").find_map(|(i, m)| s[i + m.len()..].split('%').next()?.trim().parse().ok())
}

fn tail(p: &Path) -> String {
    let s = std::fs::read_to_string(p).unwrap_or_default();
    let l: Vec<&str> = s.lines().filter(|l| l.contains("[warn]") || l.contains("[err]")).collect();
    l[l.len().saturating_sub(3)..].join(" | ").chars().take(400).collect()
}

/// Nyalakan (atau pakai yang sudah jalan) dan tunggu sampai tersambung ke jaringan Tor (paling lama 120 detik). Hasil: port SOCKS.
pub fn start(p: &mut dyn FnMut(&str), cancel: &Cancel) -> Result<u16, String> {
    let d = dir().ok_or("folder state tidak ditemukan")?;
    if !exe(&d).is_file() {
        return Err("Tor belum terpasang: llmy tor install (±35 MB dari dist.torproject.org, tanpa admin), atau /proxy tor".into());
    }
    let log = d.join("tor.log");
    if let Some(port) = port_file(&d)
        && alive(port)
        && ready(&log)
    {
        return Ok(port);
    }
    stop(&d);
    let data = d.join("data");
    std::fs::create_dir_all(&data).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700));
    }
    let port = TcpListener::bind(("127.0.0.1", 0)).and_then(|l| l.local_addr()).map(|a| a.port()).map_err(|e| format!("port: {e}"))?;
    let out = File::create(&log).map_err(|e| e.to_string())?;
    let bin = d.join("bin");
    let mut c = Command::new(exe(&d));
    c.arg("-f").arg(d.join("torrc")).arg("--ignore-missing-torrc")
        .arg("--SocksPort").arg(format!("127.0.0.1:{port}"))
        .arg("--DataDirectory").arg(&data)
        .arg("--GeoIPFile").arg(bin.join("data/geoip"))
        .arg("--GeoIPv6File").arg(bin.join("data/geoip6"))
        .args(["--Log", "notice stdout"])
        .current_dir(&d)
        .stdin(Stdio::null())
        .stdout(out.try_clone().map_err(|e| e.to_string())?)
        .stderr(out);
    if cfg!(target_os = "linux") {
        c.env("LD_LIBRARY_PATH", bin.join("tor"));
    }
    let mut child = sys::spawn_detached(&mut c).map_err(|e| format!("menyalakan Tor: {e}"))?;
    let _ = std::fs::write(d.join("tor.pid"), child.id().to_string());
    let _ = std::fs::write(d.join("tor.port"), port.to_string());
    let t = Instant::now();
    let mut shown = None;
    while t.elapsed() < Duration::from_secs(120) {
        if ready(&log) && alive(port) {
            return Ok(port);
        }
        if cancel.is_set() {
            stop(&d);
            return Err("dibatalkan".into());
        }
        if let Ok(Some(s)) = child.try_wait() {
            return Err(format!("Tor berhenti ({s}): {}", tail(&log)));
        }
        // Kabar tiap kenaikan 25% (bootstrap menulis belasan tahap).
        if let Some(pc) = percent(&log)
            && shown.is_none_or(|s: u32| pc >= s + 25)
        {
            shown = Some(pc - pc % 25);
            p(&format!("Menyambung ke jaringan Tor… {pc}%"));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    stop(&d);
    Err(format!("Tor belum tersambung dalam 120 detik (jaringan memblokir Tor?): {}", tail(&log)))
}

/// Matikan Tor milik llmy.
pub fn stop(d: &Path) -> bool {
    let pid = std::fs::read_to_string(d.join("tor.pid")).ok().and_then(|s| s.trim().parse::<u32>().ok());
    let _ = std::fs::remove_file(d.join("tor.pid"));
    let Some(pid) = pid else { return false };
    sys::kill_tree(pid);
    if let Some(p) = port_file(d) {
        let t = Instant::now();
        while alive(p) && t.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    true
}

/// Alamat proxy Tor; dipasang lebih dulu bila `install_ok`.
pub fn ensure(install_ok: bool, p: &mut dyn FnMut(&str), cancel: &Cancel) -> Result<String, String> {
    if install_ok && !installed() {
        let v = install(p, cancel)?;
        p(&format!("Tor {v} terpasang."));
    }
    start(p, cancel).map(|port| format!("socks5h://127.0.0.1:{port}"))
}

pub fn status() -> String {
    let Some(d) = dir() else { return "folder state tidak ditemukan".into() };
    if !exe(&d).is_file() {
        return "Tor belum terpasang (llmy tor install)".into();
    }
    let v = std::fs::read_to_string(d.join("versi")).unwrap_or_default();
    match port_file(&d).filter(|p| alive(*p)) {
        Some(p) if ready(&d.join("tor.log")) => format!("Tor (bundel {}) berjalan: socks5h://127.0.0.1:{p}", v.trim()),
        Some(p) => format!("Tor (bundel {}) menyambung, port {p}", v.trim()),
        None => format!("Tor (bundel {}) terpasang, tidak berjalan", v.trim()),
    }
}

pub fn cli(args: &[String]) -> i32 {
    let cancel = Cancel::default();
    let mut say = |m: &str| eprintln!("{m}");
    let fail = |e: String| {
        eprintln!("llmy tor: {e}");
        1
    };
    match args.first().map(String::as_str).unwrap_or("status") {
        "install" => match install(&mut say, &cancel) {
            Ok(v) => {
                println!("Tor {v} terpasang di {}", dir().map(|d| d.display().to_string()).unwrap_or_default());
                0
            }
            Err(e) => fail(e),
        },
        "start" => match start(&mut say, &cancel) {
            Ok(p) => {
                println!("Tor berjalan: socks5h://127.0.0.1:{p} (pakai: llmy --proxy tor). Tetap berjalan sampai llmy tor stop.");
                0
            }
            Err(e) => fail(e),
        },
        "stop" => {
            let ok = dir().is_some_and(|d| stop(&d));
            println!("{}", if ok { "Tor dimatikan." } else { "Tor milik llmy tidak berjalan." });
            0
        }
        "status" => {
            println!("{}", status());
            0
        }
        "remove" => match dir() {
            Some(d) => {
                stop(&d);
                match std::fs::remove_dir_all(&d) {
                    Ok(()) => {
                        println!("Tor dihapus dari {}", d.display());
                        0
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        println!("Tor belum terpasang.");
                        0
                    }
                    Err(e) => fail(e.to_string()),
                }
            }
            None => fail("folder state tidak ditemukan".into()),
        },
        _ => {
            println!("llmy tor [install|start|stop|status|remove]  Tor tanpa admin (Tor Expert Bundle resmi); --proxy tor, /proxy tor");
            0
        }
    }
}

/// Cloudflare WARP (klien resmi dalam mode proxy, `warp-cli mode proxy`): `warp` = port 40000, `warp:<port>`. llmy tidak memasang
/// atau mengubah setelan WARP (daemon root, ketentuan Cloudflare); hanya memakai proxy lokalnya bila sudah menjawab.
pub fn warp(spec: &str) -> Option<Result<String, String>> {
    let s = spec.trim().to_ascii_lowercase();
    let port = match s.split_once(':') {
        None if s == "warp" => 40000,
        Some(("warp", p)) if !p.starts_with("//") => match p.parse::<u16>() {
            Ok(n) if n > 0 => n,
            _ => return Some(Err(format!("port WARP tidak valid: {p}"))),
        },
        _ => return None,
    };
    Some(if alive(port) {
        Ok(format!("socks5h://127.0.0.1:{port}"))
    } else {
        Err(format!(
            "proxy Cloudflare WARP tidak menjawab di 127.0.0.1:{port}. Pasang klien WARP resmi (https://one.one.one.one), lalu: warp-cli registration new; warp-cli mode proxy; warp-cli connect (port lain: warp:<port>)"
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nama_bundel_dan_warp() {
        let a = asset("16.0.4");
        if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            assert_eq!(a.as_deref(), Some("tor-expert-bundle-linux-x86_64-16.0.4.tar.gz"));
        }
        assert!(valid_version("16.0.4") && !valid_version("../x") && !valid_version(""));
        assert!(warp("warpx").is_none() && warp("http://warp:1").is_none());
        assert!(warp("warp:0").unwrap().is_err());
        // Port yang pasti tertutup: diikat lalu dilepas.
        let p = TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
        assert!(warp(&format!("warp:{p}")).unwrap().unwrap_err().contains("warp-cli mode proxy"));
        let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let p = l.local_addr().unwrap().port();
        assert_eq!(warp(&format!("WARP:{p}")).unwrap().unwrap(), format!("socks5h://127.0.0.1:{p}"));
    }
}
