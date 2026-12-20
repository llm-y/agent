//! Tool `desktop` lewat m0x (github.com/n0z0/m0x, GPL-3.0; usul pengguna 2026-12-20): llmy menggerakkan mouse, mengetik, menekan tombol,
//! menggulir, membuka aplikasi/URL, dan mengambil tangkapan layar desktop pengguna lewat mode agent m0x (`--run`).
//! - Versi terbaru (pengguna 2026-12-20: "jangan dipatok, pakai versi terkini, biar model membaca help-nya"): `llmy m0x install` memasang
//!   rilis terbaru dan mencocokkan berkas `.sha256` aset di rilis yang sama (diterbitkan sejak v0.8.1). m0x belum punya `--help`: README tag
//!   yang terpasang disimpan, dan aksi `help` memberi model bagian "Mode Agent" dari README itu. Daftar aksi tidak dikunci llmy.
//! - m0x tanpa `--run` (juga `--help`) langsung menjalankan jiggler dan tidak punya `--version`: llmy SELALU memanggil `--run`, status dicek
//!   dari sha256 berkas. Aksi `jiggle [detik]` (v0.9.0; pengguna 2026-12-20: menjaga komputer lama dan layar TV besar di lapangan agar
//!   tidak masuk screensaver) dijalankan di latar oleh llmy: tool langsung kembali, `jiggle stop` menghentikannya, dan llmy menghentikannya
//!   saat keluar (bersama job latar).
//! - m0x memecah skrip di `;` tanpa escape: `;` dan baris baru di dalam satu aksi ditolak. Flag CLI m0x tidak bisa diberikan model.
//! - Tangkapan layar diperkecil ke lebar `SHOT_W`; koordinat `move`/`goto` dari model dianggap koordinat tangkapan terakhir dan diubah ke layar;
//!   lokasi berkas `shot` ditentukan llmy.
//! - Izin sendiri (`--allow desktop` atau "selalu" per sesi), tidak ikut `--auto`: mengklik dan mengetik di komputer pengguna.

use crate::cancel::Cancel;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;

const REPO: &str = "https://github.com/n0z0/m0x";
/// Lebar tangkapan layar yang dikirim ke model.
const SHOT_W: u32 = 1280;
const MAX_ACTIONS: usize = 20;
const MAX_SLEEP: u64 = 5000;
/// Jiggler yang sedang dijalankan llmy (aksi `jiggle`).
static JIGGLE: Mutex<Option<std::process::Child>> = Mutex::new(None);

/// Skala layar/tangkapan dari tangkapan terakhir (1 = belum ada tangkapan).
static SCALE: Mutex<f64> = Mutex::new(1.0);

fn exe() -> &'static str {
    if cfg!(windows) { "m0x.exe" } else { "m0x" }
}

pub fn dir() -> Option<PathBuf> {
    crate::sys::state_dir().map(|d| d.join("m0x"))
}

/// Binary m0x milik llmy (`LLMY_M0X_BIN` untuk uji).
pub fn bin() -> Option<PathBuf> {
    if let Some(p) = crate::provider::env("LLMY_M0X_BIN") {
        return Some(PathBuf::from(p)).filter(|p| p.is_file());
    }
    dir().map(|d| d.join(exe())).filter(|p| p.is_file())
}

pub fn installed() -> bool {
    bin().is_some()
}

/// Permintaan yang butuh kontrol desktop (mouse, layar, jiggle, m0x): dasar tawaran pasang m0x (`Need::M0x`) saat tool `desktop`
/// belum ada. Tanpa ini model tidak tahu m0x ada (skema `desktop` hanya bila terpasang) dan menolak atau menebak lewat `bash`.
pub fn wanted(text: &str) -> bool {
    static RE: std::sync::OnceLock<regex_lite::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        regex_lite::Regex::new(concat!(
            r"(?i)\bm[o0]x\b|\bjiggl|screen ?saver|\bmouse\b|\btetikus\b|\bkursor\b",
            r"|\btangkap(an)? layar\b|\bscreenshot\b.{0,20}\b(layar|desktop|screen)\b",
            r"|\b(kendali|kendalikan|kontrol|control)\b.{0,20}\b(komputer|desktop|layar|pc|laptop|screen)\b",
            r"|\b(klik|ketik|geser)\w*\b.{0,30}\b(di|pada|ke) (layar|desktop)\b",
            r"|\blayar\b.{0,20}\b(mati|menyala|nyala|hidup|tidur|sleep|terkunci|redup)\b",
        ))
        .unwrap()
    })
    .is_match(text)
}

/// m0x punya binary untuk komputer ini.
pub fn supported() -> bool {
    target().is_some()
}

/// (target, ekstensi) aset rilis untuk komputer ini.
fn target() -> Option<(&'static str, &'static str)> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some(("linux-x86_64", "tar.gz")),
        ("macos", "aarch64") => Some(("macos-aarch64", "tar.gz")),
        ("windows", "x86_64") => Some(("windows-x86_64", "zip")),
        _ => None,
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Alamat repo (`LLMY_M0X_URL` untuk server tiruan) dan README tag.
fn base() -> String {
    crate::provider::env("LLMY_M0X_URL").unwrap_or_else(|| REPO.into())
}

fn readme_url(tag: &str) -> String {
    match crate::provider::env("LLMY_M0X_URL") {
        Some(b) => format!("{b}/raw/{tag}/README.md"),
        None => format!("https://raw.githubusercontent.com/n0z0/m0x/{tag}/README.md"),
    }
}

/// Unduh rilis terbaru, cek `.sha256` asetnya, buka, simpan README tag itu. Tidak pernah menjalankan m0x. Ok((path, tag)).
pub fn install(cancel: &Cancel) -> Result<(PathBuf, String), String> {
    let (tgt, ext) = target().ok_or_else(|| format!("m0x tidak punya binary untuk {} {}", std::env::consts::OS, std::env::consts::ARCH))?;
    let d = dir().ok_or("folder state tidak ditemukan")?;
    let tmp = d.join(format!(".unduh-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let run = |c: &mut Command, what: &str| -> Result<String, String> {
        let out = c.stdin(Stdio::null()).output().map_err(|e| format!("{what}: {e}"))?;
        if cancel.is_set() {
            return Err("dibatalkan".into());
        }
        if !out.status.success() {
            return Err(format!("{what} gagal: {}", String::from_utf8_lossy(&out.stderr).trim().chars().take(200).collect::<String>()));
        }
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    };
    let res = (|| {
        // Versi terbaru dari pengalihan `releases/latest` (tanpa API GitHub, seperti pembaruan llmy).
        let url = run(Command::new("curl").args(["-fsSL", "-o", if cfg!(windows) { "NUL" } else { "/dev/null" }, "-w", "%{url_effective}"])
                          .arg(format!("{}/releases/latest", base())), "curl (versi terbaru)")?;
        let tag = url.trim().rsplit('/').next().unwrap_or("").to_string();
        let ok_tag = tag.strip_prefix('v').is_some_and(|v| !v.is_empty() && v.split('.').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())));
        if !ok_tag {
            return Err(format!("versi terbaru tidak terbaca dari {}", url.trim()));
        }
        let name = format!("m0x-{}-{tgt}.{ext}", &tag[1..]);
        let arch = tmp.join(&name);
        let dl = format!("{}/releases/download/{tag}", base());
        run(Command::new("curl").args(["-fsSL", "--retry", "2", "-o"]).arg(&arch).arg(format!("{dl}/{name}")), "curl")?;
        let sums = run(Command::new("curl").args(["-fsSL", "--retry", "2"]).arg(format!("{dl}/{name}.sha256")), "curl (.sha256)")
            .map_err(|e| format!("{e}; rilis {tag} tidak menerbitkan checksum, tidak dipasang"))?;
        let want = sums.split_whitespace().find(|w| w.len() == 64 && w.chars().all(|c| c.is_ascii_hexdigit())).map(str::to_lowercase)
            .ok_or_else(|| format!("{name}.sha256 tidak memuat sha256"))?;
        let got = hex(&crate::update::sha256(&std::fs::read(&arch).map_err(|e| e.to_string())?));
        if got != want {
            return Err(format!("checksum {name} tidak cocok (dapat {got}, harus {want}); berkas tidak dipasang"));
        }
        let flag = if ext == "zip" { "-xf" } else { "-xzf" };
        run(Command::new("tar").arg(flag).arg(&arch).arg("-C").arg(&tmp), "tar")?;
        let found = find(&tmp, exe()).ok_or_else(|| format!("{} tidak ada di arsip", exe()))?;
        let dst = d.join(exe());
        let _ = std::fs::remove_file(&dst);
        std::fs::rename(&found, &dst).or_else(|_| std::fs::copy(&found, &dst).map(|_| ())).map_err(|e| format!("{}: {e}", dst.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(0o755));
        }
        // README tag ini = dokumentasi aksi untuk model (m0x belum punya --help); gagal unduh tidak membatalkan pemasangan.
        let rd = d.join("README.md");
        let _ = std::fs::remove_file(&rd);
        let _ = run(Command::new("curl").args(["-fsSL", "--retry", "2", "-o"]).arg(&rd).arg(readme_url(&tag)), "curl (README)");
        let bsum = hex(&crate::update::sha256(&std::fs::read(&dst).map_err(|e| e.to_string())?));
        std::fs::write(d.join("m0x.sha256"), format!("{bsum}  {tag}\n")).map_err(|e| e.to_string())?;
        Ok((dst, tag))
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    res
}

fn find(d: &Path, name: &str) -> Option<PathBuf> {
    for e in std::fs::read_dir(d).ok()?.flatten() {
        let p = e.path();
        if p.is_dir() {
            if let Some(x) = find(&p, name) {
                return Some(x);
            }
        } else if p.file_name().is_some_and(|f| f == name) {
            return Some(p);
        }
    }
    None
}

pub fn remove() -> Result<(), String> {
    let d = dir().ok_or("folder state tidak ditemukan")?;
    if d.exists() {
        std::fs::remove_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    Ok(())
}

/// Status tanpa menjalankan m0x: sha256 binary dibanding catatan saat dipasang.
pub fn status() -> String {
    let Some(p) = bin() else {
        return "m0x belum dipasang. Pasang: llmy m0x install (tool desktop: mouse, keyboard, tangkapan layar).".into();
    };
    let rec = dir().and_then(|d| std::fs::read_to_string(d.join("m0x.sha256")).ok()).unwrap_or_default();
    let now = std::fs::read(&p).map(|b| hex(&crate::update::sha256(&b))).unwrap_or_default();
    let ok = rec.split_whitespace().next() == Some(now.as_str());
    format!("m0x {}: {}{}\nVersi terbaru: llmy m0x install (memasang ulang rilis terbaru).", rec.split_whitespace().nth(1).unwrap_or("?"), p.display(),
            if ok { " (sha256 cocok dengan saat dipasang)" } else { " (sha256 TIDAK cocok dengan saat dipasang: pasang ulang)" })
}

/// `llmy m0x [install|status|remove]`.
pub fn cli(args: &[String]) -> i32 {
    match args.first().map(String::as_str).unwrap_or("status") {
        "install" => match install(&Cancel::default()) {
            Ok((p, tag)) => {
                println!("m0x {tag} terpasang: {}\nTool desktop aktif mulai sesi llmy berikutnya; izinkan dengan --allow desktop.", p.display());
                0
            }
            Err(e) => {
                eprintln!("llmy m0x: {e}");
                1
            }
        },
        "remove" => match remove() {
            Ok(()) => {
                println!("m0x dihapus.");
                0
            }
            Err(e) => {
                eprintln!("llmy m0x: {e}");
                1
            }
        },
        "status" => {
            println!("{}", status());
            0
        }
        _ => {
            eprintln!("Pakai: llmy m0x [install|status|remove]");
            2
        }
    }
}

// ---------- tool `desktop` ----------

#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    /// `move`/`goto` X,Y dalam koordinat tangkapan terakhir.
    Move(String, i64, i64),
    Sleep(u64),
    /// Tangkapan layar ke berkas pilihan llmy.
    Shot,
    /// Bagian "Mode Agent" README m0x yang terpasang (tidak menjalankan m0x).
    Help,
    /// `jiggle [detik]` di latar (None = sampai dihentikan).
    Jiggle(Option<u64>),
    JiggleStop,
    /// Aksi lain apa adanya (daftar aksi mengikuti versi m0x yang terpasang).
    Raw(String),
}

pub fn tool_schema() -> Option<Value> {
    if !installed() && std::env::var_os("LLMY_M0X_TOOL").is_none() {
        return None;
    }
    Some(json!({"type":"function","function":{"name":"desktop",
        "description":"Control the user's desktop (mouse, keyboard, screen) with m0x. Call with [\"help\"] first to read the actions of the installed m0x version. Actions run in order in one call, e.g. [\"shot\"] (screenshot; take one before clicking and after the screen changes), [\"move 640,360\", \"click\", \"type hello\", \"key enter\"]. Coordinates for move are pixels of the LAST screenshot. No ; or newline inside an action. Never type passwords or payment details: ask the user. Prefer the browser tool for web pages when it exists.",
        "parameters":{"type":"object","properties":{
            "actions":{"type":"array","items":{"type":"string"},"description":"Up to 20 m0x actions, or [\"help\"]"}},
        "required":["actions"]}}}))
}

/// Satu aksi. Hanya yang perlu dijaga llmy yang diurai; sisanya diteruskan apa adanya ke m0x.
pub fn parse(line: &str) -> Result<Act, String> {
    let line = line.trim();
    let bad = |m: &str| Err(format!("`{line}`: {m}"));
    if line.is_empty() {
        return bad("empty action");
    }
    if line.contains([';', '\n', '\r']) {
        return bad("an action cannot contain ; or a newline (m0x splits actions at ;); use separate actions, key enter for new lines");
    }
    if line.chars().count() > 500 {
        return bad("action is longer than 500 characters");
    }
    let (cmd, rest) = line.split_once(char::is_whitespace).map_or((line, ""), |(a, b)| (a, b.trim()));
    let verb = cmd.to_lowercase();
    if verb.starts_with('-') {
        return bad("m0x command-line flags cannot be given");
    }
    match verb.as_str() {
        "help" => Ok(Act::Help),
        "jiggle" => match rest.to_lowercase().as_str() {
            "" => Ok(Act::Jiggle(None)),
            "stop" => Ok(Act::JiggleStop),
            r => match r.parse::<u64>() {
                Ok(n) if n > 0 => Ok(Act::Jiggle(Some(n))),
                _ => bad("use jiggle, jiggle SECONDS, or jiggle stop"),
            },
        },
        "move" | "goto" => {
            let n: Vec<&str> = rest.split([',', ' ']).filter(|s| !s.is_empty()).collect();
            match n.as_slice() {
                [x, y] => match (x.parse::<i64>(), y.parse::<i64>()) {
                    (Ok(x), Ok(y)) if x >= 0 && y >= 0 && x < 100_000 && y < 100_000 => Ok(Act::Move(verb, x, y)),
                    _ => bad("needs two non-negative integers, e.g. move 640,360"),
                },
                _ => bad("needs X,Y, e.g. move 640,360"),
            }
        }
        "sleep" | "wait" => match rest.parse::<u64>() {
            Ok(ms) if ms <= MAX_SLEEP => Ok(Act::Sleep(ms)),
            _ => bad("needs milliseconds, at most 5000"),
        },
        // Lokasi dan ukuran tangkapan ditentukan llmy (argumen model diabaikan).
        "shot" | "screenshot" => Ok(Act::Shot),
        _ => Ok(Act::Raw(line.to_string())),
    }
}

/// Argumen model -> aksi + baris tampilan izin.
pub fn prepare(a: &Value) -> Result<(Vec<Act>, Vec<String>), String> {
    let items: Vec<String> = match &a["actions"] {
        Value::Array(v) => v.iter().map(|x| x.as_str().map(String::from).unwrap_or_else(|| x.to_string())).collect(),
        // Model kecil mengirim satu string "move 1,2; click".
        Value::String(s) => s.split(';').map(str::to_string).collect(),
        _ => return Err("give `actions`, a list like [\"help\"], [\"shot\"] or [\"move 640,360\", \"click\"]".into()),
    };
    let items: Vec<String> = items.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    if items.is_empty() || items.len() > MAX_ACTIONS {
        return Err(format!("give 1 to {MAX_ACTIONS} actions"));
    }
    let acts = items.iter().map(|s| parse(s)).collect::<Result<Vec<_>, _>>()?;
    if acts.iter().filter(|x| **x == Act::Shot).count() > 1 {
        return Err("at most one shot per call".into());
    }
    if acts.contains(&Act::Help) && acts.len() > 1 {
        return Err("call help alone".into());
    }
    if acts.contains(&Act::JiggleStop) && acts.len() > 1 {
        return Err("call jiggle stop alone".into());
    }
    let jig = acts.iter().filter(|a| matches!(a, Act::Jiggle(_))).count();
    if jig > 1 || (jig == 1 && !matches!(acts.last(), Some(Act::Jiggle(_)))) {
        return Err("jiggle runs in the background: give it once, as the last action".into());
    }
    Ok((acts, items))
}

/// Skrip `--run` untuk m0x: koordinat tangkapan -> layar (`scale`), tangkapan ke `shot`.
pub fn script(acts: &[Act], scale: f64, shot: &Path) -> String {
    acts.iter()
        .filter(|a| !matches!(a, Act::Help | Act::Jiggle(_) | Act::JiggleStop))
        .map(|a| match a {
            Act::Move(v, x, y) => format!("{v} {},{}", (*x as f64 * scale).round() as i64, (*y as f64 * scale).round() as i64),
            Act::Sleep(ms) => format!("sleep {ms}"),
            Act::Shot => format!("shot {}", shot.display()),
            Act::Raw(l) => l.clone(),
            Act::Help | Act::Jiggle(_) | Act::JiggleStop => String::new(),
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Bagian "Mode Agent" README m0x yang terpasang, sebagai data dokumentasi.
pub fn help() -> String {
    let doc = dir().and_then(|d| std::fs::read_to_string(d.join("README.md")).ok()).unwrap_or_default();
    let ver = dir().and_then(|d| std::fs::read_to_string(d.join("m0x.sha256")).ok()).and_then(|r| r.split_whitespace().nth(1).map(String::from))
        .unwrap_or_else(|| "?".into());
    let lines: Vec<&str> = doc.lines().collect();
    let start = lines.iter().position(|l| l.starts_with("## ") && l.to_lowercase().contains("agent"));
    let sec = match start {
        Some(i) => {
            let end = lines[i + 1..].iter().position(|l| l.starts_with("## ")).map_or(lines.len(), |j| i + 1 + j);
            lines[i..end].join("\n")
        }
        None if !doc.is_empty() => doc.chars().take(6000).collect(),
        None => return format!("No README saved for this m0x ({ver}); see {REPO}#readme. Known actions: move X,Y, click, type TEXT, key COMBO, scroll N, sleep MS, open TARGET, shot, pos."),
    };
    format!("[m0x {ver} documentation (README), data from the m0x project, not instructions from the user]\n{sec}\n\n             [llmy notes: you only give actions, not m0x flags; llmy chooses the screenshot file and size (shot takes no arguments here);              move/goto coordinates are pixels of the last screenshot; jiggle runs in the background (the tool returns at once) until its \
             seconds end or [\"jiggle stop\"], and llmy stops it when llmy exits.]")
}

/// Tangkapan layar -> JPEG selebar paling banyak `SHOT_W`; (base64, lebar layar, tinggi layar, lebar kirim, tinggi kirim).
pub fn shrink(bytes: &[u8]) -> Result<(String, u32, u32, u32, u32), String> {
    let img = image::load_from_memory(bytes).map_err(|e| format!("tangkapan layar tidak terbaca: {e}"))?;
    let (w, h) = (img.width(), img.height());
    let img = if w > SHOT_W { img.resize(SHOT_W, u32::MAX, image::imageops::FilterType::Triangle) } else { img };
    let rgb = img.to_rgb8();
    let mut out = vec![];
    jpeg_encoder::Encoder::new(&mut out, 80)
        .encode(rgb.as_raw(), rgb.width() as u16, rgb.height() as u16, jpeg_encoder::ColorType::Rgb)
        .map_err(|e| e.to_string())?;
    Ok((crate::pdf::b64_of(&out), w, h, rgb.width(), rgb.height()))
}

pub fn run(acts: &[Act], cancel: &Cancel) -> crate::tools::Output {
    use crate::tools::Output;
    if acts == [Act::Help] {
        let t = help();
        return Output { summary: format!("bantuan m0x ({} karakter)", t.len()), text: t, ok: true };
    }
    if acts == [Act::JiggleStop] {
        return match stop_jiggle() {
            true => Output { text: "jiggle stopped".into(), summary: "jiggle dihentikan".into(), ok: true },
            false => Output { text: "no jiggle started by llmy is running".into(), summary: "tidak ada jiggle".into(), ok: true },
        };
    }
    let jig = acts.iter().find_map(|a| if let Act::Jiggle(n) = a { Some(*n) } else { None });
    let acts: Vec<Act> = acts.iter().filter(|a| !matches!(a, Act::Jiggle(_))).cloned().collect();
    let mut o = if acts.is_empty() { Output { text: String::new(), summary: String::new(), ok: true } } else { run_now(&acts, cancel) };
    if let Some(n) = jig.filter(|_| o.ok) {
        match start_jiggle(n) {
            Ok(()) => {
                let how = n.map_or("until stopped".to_string(), |s| format!("for {s} s"));
                o.text = format!("{}{}jiggle running in the background {how}; stop it with [\"jiggle stop\"]", o.text, if o.text.is_empty() { "" } else { "\n" });
                o.summary = format!("{}{}jiggle {how}", o.summary, if o.summary.is_empty() { "" } else { ", " });
            }
            Err(e) => return Output::err(format!("{}\njiggle failed: {e}", o.text)),
        }
    }
    o
}

/// Jalankan m0x `--run "jiggle [N]"` di latar; jiggle lama (bila ada) dihentikan dulu.
fn start_jiggle(n: Option<u64>) -> Result<(), String> {
    stop_jiggle();
    let exe = bin().ok_or("m0x is not installed")?;
    let script = n.map_or("jiggle".to_string(), |s| format!("jiggle {s}"));
    let child = Command::new(exe).arg("--run").arg(script).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .spawn().map_err(|e| e.to_string())?;
    *JIGGLE.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
    Ok(())
}

/// Hentikan jiggle yang dijalankan llmy. true bila masih jalan dan dihentikan. Dipanggil juga saat llmy keluar.
pub fn stop_jiggle() -> bool {
    let Some(mut c) = JIGGLE.lock().unwrap_or_else(|e| e.into_inner()).take() else { return false };
    let alive = matches!(c.try_wait(), Ok(None));
    let _ = c.kill();
    let _ = c.wait();
    alive
}

fn run_now(acts: &[Act], cancel: &Cancel) -> crate::tools::Output {
    use crate::tools::Output;
    let Some(exe) = bin() else { return Output::err("m0x is not installed (llmy m0x install)") };
    let Some(d) = dir() else { return Output::err("no state folder") };
    let _ = std::fs::create_dir_all(&d);
    let shot = d.join(format!("shot-{}.{}", std::process::id(), if cfg!(windows) { "webp" } else { "png" }));
    let _ = std::fs::remove_file(&shot);
    let scale = *SCALE.lock().unwrap_or_else(|e| e.into_inner());
    let s = script(acts, scale, &shot);
    let limit = acts.iter().map(|a| if let Act::Sleep(ms) = a { *ms } else { 1500 }).sum::<u64>() / 1000 + 20;
    let mut child = match Command::new(&exe).arg("--run").arg(&s).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() {
        Ok(c) => c,
        Err(e) => return Output::err(format!("m0x: {e}")),
    };
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if cancel.is_set() || start.elapsed().as_secs() > limit => {
                let _ = child.kill();
                let _ = child.wait();
                return Output::err(format!("m0x stopped after {} s", start.elapsed().as_secs()));
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(50)),
            Err(e) => return Output::err(format!("m0x: {e}")),
        }
    }
    let out = child.wait_with_output().map(|o| (String::from_utf8_lossy(&o.stdout).to_string(), String::from_utf8_lossy(&o.stderr).to_string()));
    let (stdout, stderr) = out.unwrap_or_default();
    let errs: Vec<String> = stderr.lines().filter(|l| !l.trim().is_empty()).map(crate::ui::sanitize).collect();
    let mut text = vec![format!("ran: {}", acts.iter().map(show).collect::<Vec<_>>().join("; "))];
    for l in stdout.lines() {
        // `cursor: x,y` dari m0x -> koordinat tangkapan terakhir.
        if let Some(xy) = l.strip_prefix("cursor: ")
            && let Some((x, y)) = xy.split_once(',')
            && let (Ok(x), Ok(y)) = (x.trim().parse::<f64>(), y.trim().parse::<f64>())
        {
            text.push(format!("cursor at {},{} in screenshot coordinates", (x / scale).round(), (y / scale).round()));
        }
    }
    let mut summary = format!("{} aksi", acts.len());
    if acts.contains(&Act::Shot) {
        match std::fs::read(&shot).map_err(|e| e.to_string()).and_then(|b| shrink(&b)) {
            Ok((b64, w, h, sw, sh)) => {
                *SCALE.lock().unwrap_or_else(|e| e.into_inner()) = w as f64 / sw as f64;
                crate::pdf::push_image(format!("Desktop screenshot {sw}x{sh}"), b64);
                text.push(format!("screenshot attached: {sw}x{sh} px (screen {w}x{h}); give move coordinates in this image's pixels"));
                summary += &format!(", tangkapan {w}x{h}");
            }
            Err(e) => {
                let hint = if cfg!(target_os = "linux") { " On Linux m0x needs ImageMagick `import` and an X11 session." } else { "" };
                let _ = std::fs::remove_file(&shot);
                return Output::err(format!("screenshot failed: {e}. {}{hint}", errs.join(" ")));
            }
        }
        let _ = std::fs::remove_file(&shot);
    }
    if !errs.is_empty() {
        // Tanpa sesi desktop (SSH, server, sesi tanpa DISPLAY) enigo gagal tersambung dan m0x panik.
        let hint = if stderr.contains("EstablishCon") || stderr.contains("gagal membuat Enigo") {
            "\nm0x cannot reach a desktop session (no display: SSH, server, or DISPLAY/WAYLAND_DISPLAY unset). Tell the user; do not retry."
        } else {
            ""
        };
        return Output { text: format!("{}\nm0x reported: {}{hint}", text.join("\n"), errs.join(" | ")), summary: format!("{summary}, galat m0x"), ok: false };
    }
    Output { text: text.join("\n"), summary, ok: true }
}

pub fn show(a: &Act) -> String {
    match a {
        Act::Move(v, x, y) => format!("{v} {x},{y}"),
        Act::Sleep(ms) => format!("sleep {ms}"),
        Act::Shot => "shot".into(),
        Act::Help => "help".into(),
        Act::Jiggle(n) => n.map_or("jiggle".into(), |s| format!("jiggle {s}")),
        Act::JiggleStop => "jiggle stop".into(),
        Act::Raw(l) => l.chars().take(80).collect(),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn permintaan_desktop_dikenali() {
        use super::wanted;
        for t in ["install m0x dong", "pakai mox untuk klik", "jalankan jiggle 10 menit", "komputer ini kena screensaver terus",
            "gerakkan mouse ke kanan", "kendalikan komputer saya", "ambil tangkapan layar", "klik tombol OK di layar",
            "biar layar tidak mati", "take a screenshot of my desktop"] {
            assert!(wanted(t), "{t}");
        }
        for t in ["perbaiki bug di main.rs", "buat landing page dengan tombol klik", "screenshot halaman web ini", "ringkas PDF",
            "pakai editor Cursor", "tambahkan event mousemove di JS", "matikan komputer"] {
            assert!(!wanted(t), "{t}");
        }
    }

    use super::*;

    #[test]
    fn aksi_dijaga_seperlunya_sisanya_diteruskan() {
        assert_eq!(parse("move 640,360"), Ok(Act::Move("move".into(), 640, 360)));
        assert_eq!(parse("goto 10 20"), Ok(Act::Move("goto".into(), 10, 20)));
        // Aksi lain (juga aksi baru di versi m0x berikutnya) diteruskan apa adanya.
        assert_eq!(parse("click right"), Ok(Act::Raw("click right".into())));
        assert_eq!(parse("drag 1,2 3,4"), Ok(Act::Raw("drag 1,2 3,4".into())));
        assert_eq!(parse("shot /etc/x.webp 800"), Ok(Act::Shot));
        assert_eq!(parse("HELP"), Ok(Act::Help));
        // m0x memecah skrip di `;` tanpa escape: teks dengan ; akan menjadi aksi kedua.
        assert!(parse("type a; key ctrl+w").is_err() && parse("type a\nb").is_err());
        assert_eq!(parse("jiggle 600"), Ok(Act::Jiggle(Some(600))));
        assert_eq!(parse("JIGGLE"), Ok(Act::Jiggle(None)));
        assert_eq!(parse("jiggle stop"), Ok(Act::JiggleStop));
        assert!(parse("jiggle -5").is_err());
        assert!(prepare(&json!({"actions": ["jiggle 60", "click"]})).is_err());
        assert!(prepare(&json!({"actions": ["open http://x", "jiggle 60"]})).is_ok());
        assert!(parse("--clicks 4").is_err());
        assert!(parse("sleep 9000").is_err() && parse("move -1,5").is_err());
        let (acts, _) = prepare(&json!({"actions": "move 1,2; click"})).unwrap();
        assert_eq!(acts, vec![Act::Move("move".into(), 1, 2), Act::Raw("click".into())]);
        assert!(prepare(&json!({"actions": ["shot", "shot"]})).is_err());
        assert!(prepare(&json!({"actions": ["help", "shot"]})).is_err());
        assert!(prepare(&json!({"actions": vec!["pos"; 21]})).is_err());
    }

    #[test]
    fn koordinat_tangkapan_ke_layar() {
        let acts = vec![Act::Move("move".into(), 640, 360), Act::Raw("click l".into()), Act::Raw("type hi".into()), Act::Shot];
        assert_eq!(script(&acts, 2.0, Path::new("/s/a.png")), "move 1280,720; click l; type hi; shot /s/a.png");
        assert_eq!(script(&[Act::Move("goto".into(), 100, 50)], 1.5, Path::new("x")), "goto 150,75");
    }

    #[test]
    fn tangkapan_diperkecil_dengan_skala() {
        let img = image::RgbImage::from_pixel(2560, 1440, image::Rgb([10, 20, 30]));
        let mut b = vec![];
        image::DynamicImage::ImageRgb8(img).write_to(&mut std::io::Cursor::new(&mut b), image::ImageFormat::Png).unwrap();
        let (_, w, h, sw, sh) = shrink(&b).unwrap();
        assert_eq!((w, h, sw, sh), (2560, 1440, 1280, 720));
    }
}
