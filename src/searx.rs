//! SearXNG yang dipasang dan dijalankan llmy sendiri, tanpa container dan tanpa hak admin:
//! uv (dipasang bila belum ada), Python 3.12 lewat uv, kode SearXNG dari arsip GitHub, dan paketnya
//! lewat `uv pip`. Semuanya di satu folder (`<state>/searxng`), jadi bisa dihapus bersih. Server
//! dinyalakan saat tool `searxng` membutuhkannya.
//!
//! Windows tidak didukung resmi oleh SearXNG; diuji di CI (`uji-searxng.yml`) dengan dua penyesuaian:
//! file contoh ber-`:` di arsip dilewati, dan modul Unix `pwd` diberi tiruan.

use crate::cancel::Cancel;
use crate::sys;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const SRC: &str = "https://codeload.github.com/searxng/searxng/tar.gz/refs/heads/master";
const PYTHON: &str = "3.12";
/// Paket yang dipasang dulu, sesuai dokumentasi SearXNG (pemasangan tanpa build isolation).
const BUILD_DEPS: [&str; 6] = ["setuptools", "wheel", "pyyaml", "msgspec", "typing-extensions", "pybind11"];
pub const STEPS: [&str; 5] = ["uv", "Python 3.12", "Kode SearXNG", "Paket Python", "Menyalakan server"];

/// Ekstrak arsip; nama ber-':' (contoh konfigurasi Apache/nginx/uWSGI) tidak sah di Windows.
const EXTRACT: &str = r#"
import os, shutil, sys, tarfile
d = sys.argv[1]
src, tmp = os.path.join(d, "src"), os.path.join(d, "src-baru")
shutil.rmtree(tmp, ignore_errors=True)
with tarfile.open(os.path.join(d, "src.tgz")) as t:
    semua = t.getmembers()
    ms = [m for m in semua if ":" not in m.name]
    t.extractall(tmp, members=ms, filter="data")
root = os.path.join(tmp, os.listdir(tmp)[0])
shutil.rmtree(src, ignore_errors=True)
os.replace(root, src)
shutil.rmtree(tmp, ignore_errors=True)
print("diekstrak", len(ms), "file, dilewati", len(semua) - len(ms))
"#;

/// `searx/valkeydb.py` mengimpor `pwd` di tingkat modul; hanya dipakai bila koneksi Valkey gagal.
const PWD: &str = r#""""Tiruan modul Unix `pwd` dari llmy untuk SearXNG di Windows (hanya jalur galat Valkey)."""
import collections, getpass
struct_passwd = collections.namedtuple("struct_passwd", "pw_name pw_passwd pw_uid pw_gid pw_gecos pw_dir pw_shell")
def getpwuid(uid):
    return struct_passwd(getpass.getuser(), "x", uid, 0, "", "", "")
"#;

pub fn dir() -> Option<PathBuf> {
    sys::state_dir().map(|d| d.join("searxng"))
}

fn python(d: &Path) -> PathBuf {
    if cfg!(windows) { d.join("venv").join("Scripts").join("python.exe") } else { d.join("venv").join("bin").join("python") }
}

pub fn url(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

/// Port server bila sudah terpasang lengkap.
pub fn port(d: &Path) -> Option<u16> {
    if !python(d).is_file() || !d.join("settings.yml").is_file() {
        return None;
    }
    std::fs::read_to_string(d.join("port")).ok()?.trim().parse().ok()
}

pub fn alive(port: u16) -> bool {
    TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_millis(500)).is_ok()
}

/// Alamat ini milik SearXNG yang dipasang llmy (bukan instance pengguna sendiri).
pub fn managed(base: &str) -> Option<PathBuf> {
    let d = dir()?;
    (base.trim_end_matches('/') == url(port(&d)?)).then_some(d)
}

/// uv milik llmy dulu (pernah dipasang lewat menu), lalu uv di PATH. `LLMY_UV=own` hanya memakai
/// (atau memasang) milik llmy, seperti di CI; `LLMY_UV=<path>` memakai uv itu.
fn find_uv(d: &Path) -> Option<PathBuf> {
    let name = if cfg!(windows) { "uv.exe" } else { "uv" };
    let want = crate::provider::env("LLMY_UV");
    if let Some(p) = want.as_deref().filter(|w| *w != "own") {
        return Some(PathBuf::from(p));
    }
    let own = [d.join("bin").join(name), d.join("bin").join("bin").join(name)];
    if let Some(p) = own.into_iter().find(|p| p.is_file()) {
        return Some(p);
    }
    if want.is_some() {
        return None;
    }
    let ok = Command::new("uv").arg("--version").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    ok.is_ok_and(|s| s.success()).then(|| PathBuf::from("uv"))
}

fn uv_cmd(uv: &Path, d: &Path) -> Command {
    let mut c = Command::new(uv);
    // Python dan cache uv di folder ini juga: menghapus folder = menghapus semuanya.
    c.env("UV_PYTHON_INSTALL_DIR", d.join("python")).env("UV_CACHE_DIR", d.join("cache")).env("UV_NO_MODIFY_PATH", "1");
    c
}

pub enum Prog {
    Step(usize),
    Line(String),
}

/// Jalankan satu perintah; keluarannya ke log dan, per baris, ke `p`.
fn run(mut c: Command, log: &mut File, p: &mut dyn FnMut(Prog), cancel: &Cancel) -> Result<(), String> {
    let what = format!("{} {}", c.get_program().to_string_lossy(), c.get_args().map(|a| a.to_string_lossy()).collect::<Vec<_>>().join(" "));
    let _ = writeln!(log, "$ {what}");
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    sys::own_group(&mut c);
    let mut child = c.spawn().map_err(|e| format!("{what}: {e}"))?;
    cancel.set_pid(child.id());
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let pipes: Vec<Box<dyn Read + Send>> = [child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>), child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>)]
        .into_iter()
        .flatten()
        .collect();
    for r in pipes {
        let tx = tx.clone();
        std::thread::spawn(move || {
            for l in BufReader::new(r).lines().map_while(Result::ok) {
                if tx.send(l).is_err() {
                    break;
                }
            }
        });
    }
    drop(tx);
    let mut last: Vec<String> = vec![];
    for l in rx {
        let _ = writeln!(log, "{l}");
        let l = crate::ui::sanitize(&l).trim().to_string();
        if !l.is_empty() {
            p(Prog::Line(l.clone()));
            last.push(l);
            if last.len() > 6 {
                last.remove(0);
            }
        }
    }
    let status = loop {
        match cancel.reap(&mut child) {
            Ok(Some(s)) => break s,
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(e.to_string()),
        }
    };
    if cancel.is_set() {
        return Err("dibatalkan".into());
    }
    if !status.success() {
        return Err(format!("{what} gagal ({status}): {}", last.join(" | ")));
    }
    Ok(())
}

/// Port 8888 bila kosong, selain itu port bebas apa saja.
fn free_port() -> u16 {
    if TcpListener::bind(("127.0.0.1", 8888)).is_ok() {
        return 8888;
    }
    TcpListener::bind(("127.0.0.1", 0)).and_then(|l| l.local_addr()).map(|a| a.port()).unwrap_or(8888)
}

pub fn settings(key: &str, port: u16) -> String {
    // JSON wajib untuk llmy; bawaan SearXNG hanya HTML. Hanya 127.0.0.1: tidak terbuka ke jaringan.
    format!(
        "use_default_settings: true\nserver:\n  secret_key: \"{key}\"\n  bind_address: \"127.0.0.1\"\n  port: {port}\n  limiter: false\n  public_instance: false\nsearch:\n  formats: [html, json]\n"
    )
}

/// Kunci acak dari `secrets` Python yang baru dipasang (sumber acak OS).
fn secret(py: &Path) -> Result<String, String> {
    let o = Command::new(py).args(["-c", "import secrets; print(secrets.token_hex(32))"]).stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    let k = String::from_utf8_lossy(&o.stdout).trim().to_string();
    if o.status.success() && k.len() == 64 && k.bytes().all(|b| b.is_ascii_hexdigit()) { Ok(k) } else { Err("membuat secret_key gagal".into()) }
}

/// Pasang (atau pasang ulang) lalu nyalakan. Hasilnya alamat server.
pub fn install(p: &mut dyn FnMut(Prog), cancel: &Cancel) -> Result<String, String> {
    let d = dir().ok_or("folder state llmy tidak ditemukan")?;
    sys::private_dir(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    stop(&d);
    let mut log = File::create(d.join("install.log")).map_err(|e| e.to_string())?;

    p(Prog::Step(0));
    let uv = match find_uv(&d) {
        Some(uv) => uv,
        None => {
            // Pemasang resmi uv, ke folder ini saja; profil shell tidak diubah.
            let mut c = if cfg!(windows) {
                let mut c = Command::new("powershell");
                c.args(["-NoProfile", "-ExecutionPolicy", "ByPass", "-Command", "irm https://astral.sh/uv/install.ps1 | iex"]);
                c
            } else {
                let mut c = Command::new("sh");
                c.args(["-c", "u=https://astral.sh/uv/install.sh; if command -v curl >/dev/null; then curl -LsSf \"$u\"; else wget -qO- \"$u\"; fi | sh"]);
                c
            };
            c.env("UV_INSTALL_DIR", d.join("bin")).env("UV_NO_MODIFY_PATH", "1");
            run(c, &mut log, p, cancel)?;
            find_uv(&d).ok_or("uv tidak ditemukan setelah dipasang")?
        }
    };
    p(Prog::Line(format!("memakai {}", uv.display())));

    p(Prog::Step(1));
    let _ = std::fs::remove_dir_all(d.join("venv"));
    let mut c = uv_cmd(&uv, &d);
    c.arg("venv").arg("--python").arg(PYTHON).arg(d.join("venv"));
    run(c, &mut log, p, cancel)?;
    let py = python(&d);

    p(Prog::Step(2));
    let mut c = Command::new("curl");
    c.args(["-fsSL", "-o"]).arg(d.join("src.tgz")).arg(SRC);
    run(c, &mut log, p, cancel)?;
    let mut c = Command::new(&py);
    c.arg("-c").arg(EXTRACT).arg(&d);
    run(c, &mut log, p, cancel)?;
    let _ = std::fs::remove_file(d.join("src.tgz"));
    if cfg!(windows) {
        std::fs::write(d.join("venv").join("Lib").join("site-packages").join("pwd.py"), PWD).map_err(|e| e.to_string())?;
    }

    p(Prog::Step(3));
    let mut c = uv_cmd(&uv, &d);
    c.args(["pip", "install", "--python"]).arg(&py).args(BUILD_DEPS);
    run(c, &mut log, p, cancel)?;
    let mut c = uv_cmd(&uv, &d);
    c.args(["pip", "install", "--python"]).arg(&py).args(["--no-build-isolation", "-e"]).arg(d.join("src"));
    run(c, &mut log, p, cancel)?;

    p(Prog::Step(4));
    let port = free_port();
    std::fs::write(d.join("settings.yml"), settings(&secret(&py)?, port)).map_err(|e| e.to_string())?;
    std::fs::write(d.join("port"), port.to_string()).map_err(|e| e.to_string())?;
    start(&d, cancel)?;
    Ok(url(port))
}

/// Nyalakan bila belum jalan; menunggu sampai port menjawab.
pub fn start(d: &Path, cancel: &Cancel) -> Result<u16, String> {
    let port = port(d).ok_or("SearXNG belum dipasang (llmy setup atau llmy searxng install)")?;
    if alive(port) {
        return Ok(port);
    }
    let log = File::create(d.join("searxng.log")).map_err(|e| e.to_string())?;
    let mut c = Command::new(python(d));
    c.args(["-m", "searx.webapp"])
        .current_dir(d.join("src"))
        .env("SEARXNG_SETTINGS_PATH", d.join("settings.yml"))
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log);
    let mut child = sys::spawn_detached(&mut c).map_err(|e| format!("menyalakan SearXNG: {e}"))?;
    let _ = std::fs::write(d.join("searxng.pid"), child.id().to_string());
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(90) {
        if alive(port) {
            return Ok(port);
        }
        if cancel.is_set() {
            return Err("dibatalkan".into());
        }
        if let Ok(Some(s)) = child.try_wait() {
            return Err(format!("SearXNG berhenti ({s}): {}", tail(&d.join("searxng.log"))));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err(format!("SearXNG tidak menjawab dalam 90 detik: {}", tail(&d.join("searxng.log"))))
}

/// Matikan server milik llmy; menunggu (paling lama 10 detik) sampai portnya benar-benar tertutup.
pub fn stop(d: &Path) -> bool {
    let pid = std::fs::read_to_string(d.join("searxng.pid")).ok().and_then(|s| s.trim().parse::<u32>().ok());
    let _ = std::fs::remove_file(d.join("searxng.pid"));
    let Some(pid) = pid else { return false };
    sys::kill_tree(pid);
    if let Some(p) = port(d) {
        let t = Instant::now();
        while alive(p) && t.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    true
}

/// Hentikan dan hapus seluruh folder (uv milik llmy, Python, SearXNG).
pub fn remove(d: &Path) -> Result<(), String> {
    stop(d);
    // Server yang baru dimatikan bisa masih memegang file sesaat (Windows).
    for _ in 0..20 {
        match std::fs::remove_dir_all(d) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) => std::thread::sleep(Duration::from_millis(250)),
        }
    }
    std::fs::remove_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))
}

fn tail(p: &Path) -> String {
    let s = std::fs::read_to_string(p).unwrap_or_default();
    let l: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    l[l.len().saturating_sub(4)..].join(" | ")
}

/// Simpan alamat ke api.json agar tool `searxng` muncul (env SEARXNG_URL tetap didahulukan).
pub fn save_url(u: &str) -> Result<(), String> {
    let mut cfg = crate::api::Config::load_strict()?;
    cfg.web.insert("SEARXNG_URL".into(), u.into());
    cfg.save()
}

pub fn forget_url(d: &Path) -> Result<(), String> {
    let mut cfg = crate::api::Config::load_strict()?;
    if let Some(p) = port(d)
        && cfg.web.get("SEARXNG_URL").is_some_and(|u| u.trim_end_matches('/') == url(p))
    {
        cfg.web.remove("SEARXNG_URL");
        cfg.save()?;
    }
    Ok(())
}

/// `llmy searxng install|start|stop|status|remove`.
pub fn cli(args: &[String]) -> i32 {
    let Some(d) = dir() else {
        eprintln!("llmy searxng: folder state tidak ditemukan");
        return 2;
    };
    let cancel = Cancel::default();
    let r = match args.first().map(String::as_str).unwrap_or("status") {
        "install" => {
            let mut p = |x: Prog| match x {
                Prog::Step(i) => eprintln!("[{}/{}] {}", i + 1, STEPS.len(), STEPS[i]),
                Prog::Line(l) => eprintln!("      {}", l.chars().take(160).collect::<String>()),
            };
            install(&mut p, &cancel).and_then(|u| {
                save_url(&u)?;
                Ok(format!("SearXNG jalan di {u}; tool searxng aktif mulai llmy berikutnya.\nFolder: {}", d.display()))
            })
        }
        "start" => start(&d, &cancel).map(|p| format!("SearXNG jalan di {}", url(p))),
        "stop" => Ok(if stop(&d) { "SearXNG dihentikan.".into() } else { "SearXNG tidak sedang dijalankan oleh llmy.".into() }),
        "status" => Ok(match port(&d) {
            None => "SearXNG belum dipasang. Pasang: llmy searxng install (atau llmy setup).".into(),
            Some(p) if alive(p) => format!("SearXNG jalan di {} ({})", url(p), d.display()),
            Some(p) => format!("SearXNG terpasang, sedang mati ({}); dinyalakan otomatis saat dipakai.", url(p)),
        }),
        "remove" => forget_url(&d).and_then(|_| remove(&d)).map(|_| format!("{} dihapus.", d.display())),
        _ => Err("pakai: llmy searxng [install|start|stop|status|remove]".into()),
    };
    match r {
        Ok(m) => {
            println!("{m}");
            0
        }
        Err(e) => {
            eprintln!("llmy searxng: {e}");
            if d.join("install.log").is_file() {
                eprintln!("Log: {}", d.join("install.log").display());
            }
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_json_dan_lokal() {
        let s = settings("abc", 8899);
        assert!(s.contains("formats: [html, json]") && s.contains("bind_address: \"127.0.0.1\"") && s.contains("port: 8899"));
        assert!(s.contains("secret_key: \"abc\""));
    }

    #[test]
    fn port_dari_folder_lengkap_saja() {
        let d = std::env::temp_dir().join(format!("llmy-searx-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(python(&d).parent().unwrap()).unwrap();
        std::fs::write(d.join("port"), "8899\n").unwrap();
        assert_eq!(port(&d), None, "tanpa python dan settings belum terpasang");
        std::fs::write(python(&d), "").unwrap();
        std::fs::write(d.join("settings.yml"), "x").unwrap();
        assert_eq!(port(&d), Some(8899));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
