//! Pembaruan llmy (2026-12-06, usul pengguna). Ditawarkan, tidak dipasang diam-diam: saat llmy interaktif dibuka, versi terbaru
//! dicek paling sering sekali sehari (GitHub Releases, tanpa API); bila lebih baru, isi rilisnya ditampilkan dan pengguna memilih lewat menu
//! `Need::Update` (Perbarui sekarang / Nanti / Jangan tanya lagi). `llmy update [--cek|--rollback]` dan `/update` memasang langsung.
//! Pemasangan sama dengan installer: aset menurut arsitektur dan libc binary ini, SHA-256 dari `SHA256SUMS`, `tar` untuk membuka,
//! binary baru dijalankan dulu (`--version`), lalu diganti lewat rename (aman walau sedang berjalan, juga di Windows); yang lama
//! disimpan sebagai `.llmy.lama` untuk `--rollback`. Tidak pernah di `-p`, `LLMY_UPDATE=off`, atau build lokal (versi 0.1.0).

use crate::http::{self, Req};
use crate::cancel::Cancel;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const REPO: &str = "llm-y/agent";
/// Jeda antar pengecekan otomatis.
const EVERY: u64 = 86_400;

/// Alamat unduhan GitHub, bukan `api.github.com`: API tanpa token dibatasi 60 permintaan per jam per IP, cepat habis di jaringan
/// kampus/kantor yang keluar lewat satu IP (2026-12-15, usul pengguna). `LLMY_UPDATE_URL` mengarahkan ke server tiruan (uji).
fn base() -> String {
    crate::provider::env("LLMY_UPDATE_URL").unwrap_or_else(|| "https://github.com".into())
}

/// Pengecekan otomatis boleh: bukan build lokal (kecuali diarahkan ke server uji), tidak dimatikan.
pub fn enabled() -> bool {
    crate::provider::env("LLMY_UPDATE").is_none_or(|v| v != "off") && (crate::VERSION != "0.1.0" || crate::provider::env("LLMY_UPDATE_URL").is_some())
}

/// (mayor, minor, patch) dari "v0.47.0" atau "0.47.0".
fn parse(v: &str) -> Option<(u64, u64, u64)> {
    let mut it = v.trim().trim_start_matches('v').split('.').map(|x| x.parse::<u64>().ok());
    Some((it.next()??, it.next()??, it.next()??))
}

/// `latest` lebih baru dari `current`.
pub fn newer(latest: &str, current: &str) -> bool {
    matches!((parse(latest), parse(current)), (Some(a), Some(b)) if a > b)
}

/// Nama aset rilis untuk binary ini (arsitektur, OS, dan libc yang sama dengan yang sedang berjalan).
pub fn asset() -> Option<String> {
    let arch = if cfg!(target_arch = "x86_64") {
        "x86_64"
    } else if cfg!(target_arch = "aarch64") {
        "aarch64"
    } else {
        return None;
    };
    let os = if cfg!(windows) {
        "pc-windows-msvc"
    } else if cfg!(target_os = "macos") {
        "apple-darwin"
    } else if cfg!(target_env = "musl") {
        "unknown-linux-musl"
    } else {
        "unknown-linux-gnu"
    };
    Some(format!("llmy-{arch}-{os}.{}", if cfg!(windows) { "zip" } else { "tar.gz" }))
}

/// GET dengan pengalihan diikuti (unduhan GitHub dialihkan ke server objek). Header hanya dikirim ke host yang sama.
pub(crate) fn get(url: &str, max: u64) -> Result<Vec<u8>, String> {
    let mut url = url.to_string();
    for _ in 0..5 {
        let (host, path) = split(&url).ok_or_else(|| format!("alamat tidak dikenal: {url}"))?;
        let headers = vec![("User-Agent", "llmy".to_string()), ("Accept", "*/*".to_string())];
        let mut out = vec![];
        match http::download(&Req { base: host, method: "GET", path, headers: &headers, body: "" }, &Cancel::default(), &mut out, max) {
            Ok(_) => return Ok(out),
            Err(f) if (300..400).contains(&f.status) && f.location.is_some() => {
                let to = f.location.unwrap_or_default();
                url = if to.starts_with('/') { format!("{host}{to}") } else { to };
            }
            Err(f) => return Err(format!("{} (HTTP {})", f.msg, f.status)),
        }
    }
    Err("terlalu banyak pengalihan".into())
}

/// "https://host:port" dan "/path".
fn split(url: &str) -> Option<(&str, &str)> {
    let rest = url.split_once("://")?.1;
    let i = rest.find('/').map_or(url.len(), |i| url.len() - rest.len() + i);
    Some((&url[..i], if i < url.len() { &url[i..] } else { "/" }))
}

fn state() -> Option<PathBuf> {
    crate::sys::state_dir().map(|d| d.join("update.json"))
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Versi terbaru (tag). `force`: selalu tanya server; selain itu hasil tersimpan dipakai bila belum sehari.
pub fn latest(force: bool) -> Result<String, String> {
    let f = state();
    let saved: serde_json::Value = f.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    if !force
        && now().saturating_sub(saved["checked"].as_u64().unwrap_or(0)) < EVERY
        && let Some(t) = saved["latest"].as_str()
    {
        return Ok(t.to_string());
    }
    let tag = latest_tag()?;
    if let Some(f) = f {
        let _ = std::fs::create_dir_all(f.parent().unwrap_or(Path::new(".")));
        let _ = std::fs::write(f, serde_json::json!({"checked": now(), "latest": tag}).to_string());
    }
    Ok(tag)
}

/// Tag rilis terbaru: `releases/latest` dialihkan ke `releases/tag/<tag>`; tag dibaca dari pengalihan itu, tanpa mengikutinya.
fn latest_tag() -> Result<String, String> {
    let url = format!("{}/{REPO}/releases/latest", base());
    let (host, path) = split(&url).ok_or_else(|| format!("alamat tidak dikenal: {url}"))?;
    let headers = vec![("User-Agent", "llmy".to_string())];
    match http::download(&Req { base: host, method: "GET", path, headers: &headers, body: "" }, &Cancel::default(), &mut std::io::sink(), 1 << 20) {
        Err(f) if (300..400).contains(&f.status) => {
            let to = f.location.unwrap_or_default();
            tag_from(&to).ok_or_else(|| format!("pengalihan releases/latest tanpa tag versi: {to}"))
        }
        Ok(_) => Err("GitHub tidak mengalihkan releases/latest (belum ada rilis?)".into()),
        Err(f) => Err(format!("{} (HTTP {})", f.msg, f.status)),
    }
}

/// "https://github.com/llm-y/agent/releases/tag/v0.54.0" -> "v0.54.0"; bukan tag versi (halaman login, rilis kosong) -> None.
fn tag_from(location: &str) -> Option<String> {
    location.rsplit_once("/releases/tag/").map(|(_, t)| t.trim_end_matches('/').to_string()).filter(|t| parse(t).is_some())
}

/// Ringkasan isi rilis: butir `feat:`/`fix:` dari aset `CATATAN.txt` rilis `tag` (dibuat release.yml dari subjek commit; catatan rilis
/// GitHub hanya tautan), untuk versi sesudah versi ini sampai `tag`. Kosong bila gagal (rilis sebelum v0.54.1 tidak punya berkas itu).
pub fn notes(tag: &str) -> Vec<String> {
    let Ok(raw) = get(&format!("{}/{REPO}/releases/download/{tag}/CATATAN.txt", base()), 1 << 20) else { return vec![] };
    pick_notes(&String::from_utf8_lossy(&raw), tag, crate::VERSION)
}

/// Baris `CATATAN.txt`: "v0.54.1 fix: ...", terbaru dulu. Maks. 6 butir, 110 karakter.
fn pick_notes(text: &str, tag: &str, current: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| l.trim_end().split_once(' '))
        .filter(|(v, _)| newer(v, current) && !newer(v, tag))
        .filter_map(|(_, m)| m.strip_prefix("feat: ").or(m.strip_prefix("fix: ")))
        .map(|l| {
            let s: String = l.chars().take(110).collect();
            if s.len() < l.len() { format!("{s}…") } else { s }
        })
        .take(6)
        .collect()
}

/// Pembaruan tersedia (tag), untuk pengecekan otomatis saat llmy dibuka.
pub fn available() -> Option<String> {
    if !enabled() {
        return None;
    }
    latest(false).ok().filter(|t| newer(t, crate::VERSION))
}

/// Pasang `tag` menggantikan binary yang sedang berjalan. Hasil: pesan untuk pengguna.
pub fn install(tag: &str) -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
    let dir = exe.parent().ok_or("folder binary tidak diketahui")?.to_path_buf();
    let name = asset().ok_or("arsitektur ini tidak punya rilis")?;
    let tmp = crate::sys::state_dir().unwrap_or_else(std::env::temp_dir).join(format!("update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let r = place(tag, &name, &tmp, &dir, &exe);
    let _ = std::fs::remove_dir_all(&tmp);
    r
}

fn place(tag: &str, name: &str, tmp: &Path, dir: &Path, exe: &Path) -> Result<String, String> {
    let url = format!("{}/{REPO}/releases/download/{tag}", base());
    let arch = get(&format!("{url}/{name}"), 200 << 20).map_err(|e| format!("unduh {name}: {e}"))?;
    let sums = get(&format!("{url}/SHA256SUMS"), 1 << 20).map_err(|e| format!("unduh SHA256SUMS: {e}"))?;
    let want = String::from_utf8_lossy(&sums)
        .lines()
        .find_map(|l| l.split_once(char::is_whitespace).filter(|(_, f)| f.trim().trim_start_matches('*') == name).map(|(h, _)| h.to_lowercase()))
        .ok_or_else(|| format!("checksum untuk {name} tidak ada"))?;
    if hex(&sha256(&arch)) != want {
        return Err("checksum tidak cocok; pembaruan dibatalkan".into());
    }
    let file = tmp.join(name);
    std::fs::write(&file, &arch).map_err(|e| e.to_string())?;
    let flag = if name.ends_with(".zip") { "-xf" } else { "-xzf" };
    let ok = Command::new("tar").arg(flag).arg(&file).arg("-C").arg(tmp).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    if !ok.is_ok_and(|s| s.success()) {
        return Err("tar gagal membuka arsip".into());
    }
    let bin = if cfg!(windows) { "llmy.exe" } else { "llmy" };
    let fresh = tmp.join(bin);
    let suffix = if cfg!(windows) { ".exe" } else { "" };
    let new = dir.join(format!(".llmy.baru{suffix}"));
    let old = dir.join(format!(".llmy.lama{suffix}"));
    std::fs::copy(&fresh, &new).map_err(|e| format!("tidak bisa menulis ke {}: {e} (pasang ulang dengan installer)", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755));
    }
    // Binary baru harus jalan di mesin ini sebelum menggantikan yang lama (arsitektur/libc salah, arsip rusak).
    let ver = Command::new(&new).arg("--version").stdin(Stdio::null()).output();
    let ver = match ver {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).trim().to_string(),
        _ => {
            let _ = std::fs::remove_file(&new);
            return Err("binary baru tidak bisa dijalankan di mesin ini; pembaruan dibatalkan".into());
        }
    };
    clear(&old);
    std::fs::rename(exe, &old).map_err(|e| format!("tidak bisa memindahkan binary lama: {e}"))?;
    if let Err(e) = std::fs::rename(&new, exe) {
        let _ = std::fs::rename(&old, exe);
        return Err(format!("tidak bisa memasang binary baru: {e}"));
    }
    if let Some(f) = state() {
        let _ = std::fs::write(f, serde_json::json!({"checked": now(), "latest": tag}).to_string());
    }
    Ok(format!("{ver} terpasang di {}; versi lama disimpan (llmy update --rollback). Berlaku saat llmy dibuka lagi.", crate::chrome::plain(exe).display()))
}

/// Singkirkan versi lama. Di Windows berkas yang masih berjalan (host ekstensi yang dinyalakan browser sebelum pembaruan terakhir) tidak bisa
/// dihapus atau ditimpa, tetapi bisa diganti nama; sisanya dihapus pada pembaruan berikutnya.
fn clear(old: &Path) {
    let Some(dir) = old.parent() else { return };
    for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if f.file_name().to_string_lossy().starts_with(".llmy.lama-") {
            let _ = std::fs::remove_file(f.path());
        }
    }
    if std::fs::remove_file(old).is_err() && old.exists() {
        let _ = std::fs::rename(old, dir.join(format!(".llmy.lama-{}{}", std::process::id(), std::env::consts::EXE_SUFFIX)));
    }
}

/// Kembalikan binary sebelum pembaruan terakhir.
pub fn rollback() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
    let dir = exe.parent().ok_or("folder binary tidak diketahui")?;
    let suffix = if cfg!(windows) { ".exe" } else { "" };
    let old = dir.join(format!(".llmy.lama{suffix}"));
    if !old.exists() {
        return Err("tidak ada versi lama yang tersimpan".into());
    }
    let swap = dir.join(format!(".llmy.tukar{suffix}"));
    std::fs::rename(&exe, &swap).map_err(|e| e.to_string())?;
    std::fs::rename(&old, &exe).map_err(|e| e.to_string())?;
    let _ = std::fs::rename(&swap, &old);
    let ver = Command::new(&exe).arg("--version").stdin(Stdio::null()).output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    Ok(format!("Dikembalikan ke {ver}; versi yang tadi disimpan sebagai cadangan (rollback lagi menukarnya)."))
}

/// `llmy update [--cek|--rollback]`.
pub fn cli(args: &[String]) -> i32 {
    let a = args.first().map(String::as_str).unwrap_or("");
    let r = match a {
        "--rollback" => rollback(),
        "--cek" | "--check" => latest(true).map(|t| {
            if newer(&t, crate::VERSION) {
                let n = notes(&t);
                format!("{t} tersedia (terpasang v{}).{}\nPasang: llmy update", crate::VERSION, n.iter().map(|l| format!("\n  • {l}")).collect::<String>())
            } else {
                format!("Sudah versi terbaru (v{}).", crate::VERSION)
            }
        }),
        "" => latest(true).and_then(|t| if newer(&t, crate::VERSION) { install(&t) } else { Ok(format!("Sudah versi terbaru (v{}).", crate::VERSION)) }),
        _ => Err("pemakaian: llmy update [--cek | --rollback]".into()),
    };
    match r {
        Ok(m) => {
            println!("{m}");
            0
        }
        Err(e) => {
            eprintln!("llmy update: {e}");
            1
        }
    }
}

/// SHA-256 (FIPS 180-4), untuk memeriksa unduhan tanpa program luar.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3,
        0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
        0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208,
        0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u64).wrapping_mul(8)).to_be_bytes());
    for block in msg.chunks(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([block[4 * i], block[4 * i + 1], block[4 * i + 2], block[4 * i + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            (hh, g, f, e, d, c, b, a) = (g, f, e, d.wrapping_add(t1), c, b, a, t1.wrapping_add(t2));
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *x = x.wrapping_add(y);
        }
    }
    let mut out = [0u8; 32];
    for (i, x) in h.iter().enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&x.to_be_bytes());
    }
    out
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_vektor_resmi() {
        assert_eq!(hex(&sha256(b"")), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(hex(&sha256(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(
            hex(&sha256(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq")),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        // Lintas batas blok (55, 56, 64 byte).
        assert_eq!(hex(&sha256(&[b'a'; 1_000_000])), "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0");
    }

    #[test]
    fn versi_dan_aset() {
        assert!(newer("v0.47.0", "0.46.4") && newer("v1.0.0", "0.99.9") && newer("v0.46.10", "0.46.9"));
        assert!(!newer("v0.46.4", "0.46.4") && !newer("v0.45.0", "0.46.0") && !newer("rusak", "0.1.0"));
        let a = asset().unwrap();
        assert!(a.starts_with("llmy-") && (a.ends_with(".tar.gz") || a.ends_with(".zip")), "{a}");
        assert_eq!(split("https://github.com/a/b"), Some(("https://github.com", "/a/b")));
        assert_eq!(split("http://127.0.0.1:9/x"), Some(("http://127.0.0.1:9", "/x")));
    }

    #[test]
    fn tag_dari_pengalihan_releases_latest() {
        assert_eq!(tag_from("https://github.com/llm-y/agent/releases/tag/v0.54.0").as_deref(), Some("v0.54.0"));
        assert_eq!(tag_from("/llm-y/agent/releases/tag/v1.2.3/").as_deref(), Some("v1.2.3"));
        assert_eq!(tag_from("https://github.com/llm-y/agent/releases"), None);
        assert_eq!(tag_from("https://github.com/llm-y/agent/releases/tag/nightly"), None);
    }

    #[test]
    fn catatan_rilis_hanya_versi_sesudah_yang_terpasang() {
        let t = "v0.56.0 feat: c\nv0.55.1 fix: b\nv0.55.1 chore: x\nv0.55.0 feat: a\nv0.54.0 fix: lama\n";
        assert_eq!(pick_notes(t, "v0.55.1", "0.54.0"), ["b", "a"]);
        assert_eq!(pick_notes(t, "v0.56.0", "0.55.1"), ["c"]);
        assert!(pick_notes(t, "v0.56.0", "0.56.0").is_empty() && pick_notes("<html>", "v1.0.0", "0.1.0").is_empty());
        assert_eq!(pick_notes(&"v1.0.0 fix: z\n".repeat(9), "v1.0.0", "0.1.0").len(), 6);
    }
}
