//! Tool `desktop` lewat m0x (github.com/n0z0/m0x, GPL-3.0; usul pengguna 2026-12-20): llmy menggerakkan mouse, mengetik, menekan tombol,
//! menggulir, membuka aplikasi/URL, dan mengambil tangkapan layar desktop pengguna. Hanya mode agent m0x (`--run`) yang dipakai; mode
//! jiggler (gerakan mouse terus-menerus agar layanan web tidak mendeteksi pengguna diam/bot) tidak pernah dijalankan llmy.
//! - m0x tanpa `--run` langsung menjalankan jiggler, dan tidak punya `--version`: llmy SELALU memanggilnya dengan `--run`, status dicek
//!   dari sha256 berkas, bukan dengan menjalankannya.
//! - Binary dari GitHub Releases dengan versi dan sha256 dipatok di sini (m0x tidak menerbitkan SHA256SUMS; digest dari API rilis GitHub),
//!   bukan installer `curl | bash` m0x (yang langsung menjalankan jiggler).
//! - m0x melewati aksi yang tidak dikenal dan memecah skrip di `;` tanpa escape: llmy memvalidasi setiap aksi sendiri.
//! - Tangkapan layar diperkecil ke lebar `SHOT_W`; koordinat `move` dari model dianggap koordinat tangkapan terakhir dan diubah ke layar.
//! - Izin sendiri (`--allow desktop` atau "selalu" per sesi), tidak ikut `--auto`: mengklik dan mengetik di komputer pengguna.

use crate::cancel::Cancel;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;

pub const VERSION: &str = "0.8.0";
const BASE: &str = "https://github.com/n0z0/m0x/releases/download";
/// (os, arch, aset, sha256 aset) dari API rilis GitHub v0.8.0 (2026-12-20).
const ASSETS: [(&str, &str, &str, &str); 3] = [
    ("linux", "x86_64", "m0x-0.8.0-linux-x86_64.tar.gz", "15693067aea6f38acf18e14266a8f686fbe61207aa24d350b9b673f18fccca35"),
    ("macos", "aarch64", "m0x-0.8.0-macos-aarch64.tar.gz", "d1dd298a368f97604ebdc8dc9be83593669dbca05b62801a8a2991c510f962e8"),
    ("windows", "x86_64", "m0x-0.8.0-windows-x86_64.zip", "fba24ad13cfe2d94e617ba1d4c945b8ffc86b42d5e30e808de3c080ecb765448"),
];
/// Lebar tangkapan layar yang dikirim ke model.
const SHOT_W: u32 = 1280;
const MAX_ACTIONS: usize = 20;
const MAX_SLEEP: u64 = 5000;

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

fn asset() -> Option<(&'static str, &'static str)> {
    ASSETS.iter().find(|(o, a, _, _)| *o == std::env::consts::OS && *a == std::env::consts::ARCH).map(|(_, _, n, h)| (*n, *h))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Unduh, cek sha256, buka. Tidak pernah menjalankan m0x. Ok(path binary).
pub fn install(cancel: &Cancel) -> Result<PathBuf, String> {
    let (name, sum) = asset().ok_or_else(|| format!("m0x {VERSION} tidak punya binary untuk {} {}", std::env::consts::OS, std::env::consts::ARCH))?;
    // Uji: server tiruan dan checksum tiruan hanya bersama.
    let (base, sum) = match (crate::provider::env("LLMY_M0X_URL"), crate::provider::env("LLMY_M0X_SHA256")) {
        (Some(u), Some(s)) => (u, s),
        (Some(u), None) => (u, sum.to_string()),
        _ => (format!("{BASE}/v{VERSION}"), sum.to_string()),
    };
    let d = dir().ok_or("folder state tidak ditemukan")?;
    let tmp = d.join(format!(".unduh-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let arch = tmp.join(name);
    let run = |c: &mut Command, what: &str| -> Result<(), String> {
        let out = c.stdin(Stdio::null()).output().map_err(|e| format!("{what}: {e}"))?;
        if cancel.is_set() {
            return Err("dibatalkan".into());
        }
        if !out.status.success() {
            return Err(format!("{what} gagal: {}", String::from_utf8_lossy(&out.stderr).trim().chars().take(200).collect::<String>()));
        }
        Ok(())
    };
    let res = (|| {
        run(Command::new("curl").args(["-fsSL", "--retry", "2", "-o"]).arg(&arch).arg(format!("{base}/{name}")), "curl")?;
        let got = hex(&crate::update::sha256(&std::fs::read(&arch).map_err(|e| e.to_string())?));
        if got != sum {
            return Err(format!("checksum {name} tidak cocok (dapat {got}, harus {sum}); berkas tidak dipasang"));
        }
        let flag = if name.ends_with(".zip") { "-xf" } else { "-xzf" };
        run(Command::new("tar").arg(flag).arg(&arch).arg("-C").arg(&tmp), "tar")?;
        let found = find(&tmp, exe()).ok_or_else(|| format!("{} tidak ada di arsip", exe()))?;
        let dst = d.join(exe());
        std::fs::rename(&found, &dst).or_else(|_| std::fs::copy(&found, &dst).map(|_| ())).map_err(|e| format!("{}: {e}", dst.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(0o755));
        }
        let bsum = hex(&crate::update::sha256(&std::fs::read(&dst).map_err(|e| e.to_string())?));
        std::fs::write(d.join("m0x.sha256"), format!("{bsum}  {VERSION}\n")).map_err(|e| e.to_string())?;
        Ok(dst)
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
    format!("m0x {}: {}{}", rec.split_whitespace().nth(1).unwrap_or("?"), p.display(),
            if ok { " (sha256 cocok dengan saat dipasang)" } else { " (sha256 TIDAK cocok dengan saat dipasang: pasang ulang)" })
}

/// `llmy m0x [install|status|remove]`.
pub fn cli(args: &[String]) -> i32 {
    match args.first().map(String::as_str).unwrap_or("status") {
        "install" => match install(&Cancel::default()) {
            Ok(p) => {
                println!("m0x {VERSION} terpasang: {}\nTool desktop aktif mulai sesi llmy berikutnya; izinkan dengan --allow desktop.", p.display());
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
    Move(i64, i64),
    Click(&'static str),
    Type(String),
    Key(String),
    Scroll(i64),
    Sleep(u64),
    Open(String),
    Shot,
    Pos,
}

pub fn tool_schema() -> Option<Value> {
    if !installed() && std::env::var_os("LLMY_M0X_TOOL").is_none() {
        return None;
    }
    Some(json!({"type":"function","function":{"name":"desktop",
        "description":"Control the user's desktop (mouse, keyboard, screen) with m0x. actions run in order: \"shot\" (screenshot; take one before clicking and after the screen changes), \"move X,Y\" (X,Y in pixels of the LAST screenshot), \"click\" (left; or \"click right\"/\"click middle\"), \"type TEXT\" (no ; or newline; use key enter), \"key ctrl+s\" (also enter, tab, esc, f5, alt+tab), \"scroll N\" (positive = down), \"sleep MS\" (max 5000), \"open URL or app\", \"pos\". Never type passwords or payment details: ask the user. Prefer the browser tool for web pages when it exists.",
        "parameters":{"type":"object","properties":{
            "actions":{"type":"array","items":{"type":"string"},"description":"Up to 20 actions, e.g. [\"move 640,360\", \"click\", \"type hello\", \"key enter\", \"shot\"]"}},
        "required":["actions"]}}}))
}

/// Satu aksi (tata bahasa m0x, divalidasi lebih ketat).
pub fn parse(line: &str) -> Result<Act, String> {
    let line = line.trim();
    let (cmd, rest) = line.split_once(char::is_whitespace).map_or((line, ""), |(a, b)| (a, b.trim()));
    let bad = |m: &str| Err(format!("`{line}`: {m}"));
    match cmd.to_lowercase().as_str() {
        "move" | "goto" => {
            let n: Vec<&str> = rest.split([',', ' ']).filter(|s| !s.is_empty()).collect();
            match n.as_slice() {
                [x, y] => match (x.parse::<i64>(), y.parse::<i64>()) {
                    (Ok(x), Ok(y)) if x >= 0 && y >= 0 && x < 100_000 && y < 100_000 => Ok(Act::Move(x, y)),
                    _ => bad("needs two non-negative integers, e.g. move 640,360"),
                },
                _ => bad("needs X,Y, e.g. move 640,360"),
            }
        }
        "click" => match rest.to_lowercase().as_str() {
            "" | "l" | "left" => Ok(Act::Click("l")),
            "r" | "right" => Ok(Act::Click("r")),
            "m" | "middle" => Ok(Act::Click("m")),
            _ => bad("button must be left, right, or middle"),
        },
        "type" => {
            if rest.is_empty() {
                bad("needs text")
            } else if rest.contains([';', '\n', '\r']) {
                bad("text cannot contain ; or a newline (use key enter between lines)")
            } else if rest.chars().count() > 500 {
                bad("text is longer than 500 characters")
            } else {
                Ok(Act::Type(rest.to_string()))
            }
        }
        "key" => {
            let k = rest.to_lowercase().replace(' ', "");
            if k.is_empty() || !k.chars().all(|c| c.is_ascii_alphanumeric() || c == '+') || k.split('+').any(str::is_empty) {
                bad("needs keys like ctrl+s, enter, alt+tab")
            } else {
                Ok(Act::Key(k))
            }
        }
        "scroll" => match rest.parse::<i64>() {
            Ok(n) if n.abs() <= 50 => Ok(Act::Scroll(n)),
            _ => bad("needs an integer between -50 and 50"),
        },
        "sleep" | "wait" => match rest.parse::<u64>() {
            Ok(ms) if ms <= MAX_SLEEP => Ok(Act::Sleep(ms)),
            _ => bad("needs milliseconds, at most 5000"),
        },
        "open" => {
            if rest.is_empty() || rest.contains([';', '\n', '\r']) || rest.chars().count() > 300 {
                bad("needs a URL or application name without ; or newline")
            } else {
                Ok(Act::Open(rest.to_string()))
            }
        }
        "shot" | "screenshot" if rest.is_empty() => Ok(Act::Shot),
        "shot" | "screenshot" => bad("takes no arguments (llmy chooses the file)"),
        "pos" | "where" => Ok(Act::Pos),
        _ => bad("unknown action; use shot, move, click, type, key, scroll, sleep, open, or pos"),
    }
}

/// Argumen model -> aksi + baris tampilan izin.
pub fn prepare(a: &Value) -> Result<(Vec<Act>, Vec<String>), String> {
    let items: Vec<String> = match &a["actions"] {
        Value::Array(v) => v.iter().map(|x| x.as_str().map(String::from).unwrap_or_else(|| x.to_string())).collect(),
        // Model kecil mengirim satu string "move 1,2; click".
        Value::String(s) => s.split(';').map(str::to_string).collect(),
        _ => return Err("give `actions`, a list like [\"shot\"] or [\"move 640,360\", \"click\"]".into()),
    };
    let items: Vec<String> = items.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    if items.is_empty() || items.len() > MAX_ACTIONS {
        return Err(format!("give 1 to {MAX_ACTIONS} actions"));
    }
    let acts = items.iter().map(|s| parse(s)).collect::<Result<Vec<_>, _>>()?;
    if acts.iter().filter(|x| **x == Act::Shot).count() > 1 {
        return Err("at most one shot per call".into());
    }
    Ok((acts, items))
}

/// Skrip `--run` untuk m0x: koordinat tangkapan -> layar (`scale`), tangkapan ke `shot`.
pub fn script(acts: &[Act], scale: f64, shot: &Path) -> String {
    acts.iter()
        .map(|a| match a {
            Act::Move(x, y) => format!("move {},{}", (*x as f64 * scale).round() as i64, (*y as f64 * scale).round() as i64),
            Act::Click(b) => format!("click {b}"),
            Act::Type(t) => format!("type {t}"),
            Act::Key(k) => format!("key {k}"),
            Act::Scroll(n) => format!("scroll {n}"),
            Act::Sleep(ms) => format!("sleep {ms}"),
            Act::Open(t) => format!("open {t}"),
            Act::Shot => format!("shot {}", shot.display()),
            Act::Pos => "pos".into(),
        })
        .collect::<Vec<_>>()
        .join("; ")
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
        Act::Move(x, y) => format!("move {x},{y}"),
        Act::Click(b) => format!("click {}", match *b { "r" => "right", "m" => "middle", _ => "left" }),
        Act::Type(t) => format!("type {}", t.chars().take(60).collect::<String>()),
        Act::Key(k) => format!("key {k}"),
        Act::Scroll(n) => format!("scroll {n}"),
        Act::Sleep(ms) => format!("sleep {ms}"),
        Act::Open(t) => format!("open {t}"),
        Act::Shot => "shot".into(),
        Act::Pos => "pos".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aksi_divalidasi_sebelum_m0x() {
        assert_eq!(parse("move 640,360"), Ok(Act::Move(640, 360)));
        assert_eq!(parse("goto 10 20"), Ok(Act::Move(10, 20)));
        assert_eq!(parse("click right"), Ok(Act::Click("r")));
        assert_eq!(parse("key Ctrl+S"), Ok(Act::Key("ctrl+s".into())));
        assert_eq!(parse("type halo dunia"), Ok(Act::Type("halo dunia".into())));
        // m0x memecah skrip di `;` tanpa escape: teks dengan ; akan menjadi aksi kedua.
        assert!(parse("type a; key ctrl+w").is_err());
        assert!(parse("sleep 9000").is_err() && parse("scroll 500").is_err() && parse("move -1,5").is_err());
        assert!(parse("drag 1,2").is_err() && parse("shot /etc/x.png").is_err() && parse("key ctrl+;").is_err());
        let (acts, _) = prepare(&json!({"actions": "move 1,2; click"})).unwrap();
        assert_eq!(acts, vec![Act::Move(1, 2), Act::Click("l")]);
        assert!(prepare(&json!({"actions": ["shot", "shot"]})).is_err());
        assert!(prepare(&json!({"actions": vec!["pos"; 21]})).is_err());
    }

    #[test]
    fn koordinat_tangkapan_ke_layar() {
        let acts = vec![Act::Move(640, 360), Act::Click("l"), Act::Type("hi".into()), Act::Shot];
        assert_eq!(script(&acts, 2.0, Path::new("/s/a.png")), "move 1280,720; click l; type hi; shot /s/a.png");
        assert_eq!(script(&[Act::Move(100, 50)], 1.5, Path::new("x")), "move 150,75");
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
