//! Laporan bug lewat tautan Telegram siap kirim (2026-12-03, usul pengguna): `https://t.me/<bot>?text=<laporan>` membuka chat
//! bot pengembang (@buglaporbot) dengan laporan sudah terisi di kotak pesan; pengguna membaca, boleh mengedit, lalu menekan
//! kirim sendiri. Tidak ada token di binary dan tidak ada yang terkirim tanpa tindakan pengguna.
//!
//! - Isi hanya data teknis: versi, OS, model, cara giliran berakhir, urutan tool dan galatnya, potongan permintaan, catatan.
//!   Folder kerja jadi `<proyek>`, home jadi `~`, kunci yang dikenal dibuang (`tele::redact`).
//! - Muncul sendiri sekali per proses saat giliran macet atau galat, dan lewat `/lapor [catatan]` atau `llmy lapor [catatan]`.
//! - Bila bot Telegram pengguna terpasang, tautan juga dikirim ke chat pengguna sebagai tombol.
//! - `LLMY_LAPOR=off` mematikan tawaran otomatis; `LLMY_LAPOR_BOT` mengganti username bot.

use std::path::Path;

/// Panjang laporan maksimal (karakter): URL hasil encode tetap di bawah batas pesan Telegram (4096) saat dikirim sebagai teks.
const MAX: usize = 1500;

pub fn auto() -> bool {
    crate::provider::env("LLMY_LAPOR").as_deref() != Some("off")
}

pub fn bot() -> String {
    crate::provider::env("LLMY_LAPOR_BOT")
        .map(|b| b.trim().trim_start_matches('@').to_string())
        .filter(|b| (5..=32).contains(&b.len()) && b.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'))
        .unwrap_or_else(|| "buglaporbot".into())
}

#[derive(Default)]
pub struct Info {
    pub note: String,
    pub model: String,
    /// Cara giliran terakhir berakhir (Done, Stuck, Error, ...), dengan pesannya.
    pub end: String,
    pub request: String,
    /// Tool giliran terakhir: "nama ok" atau "nama ✗ galat".
    pub tools: Vec<String>,
}

fn one_line(s: &str, n: usize) -> String {
    let s: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() > n { s.chars().take(n).collect::<String>() + "…" } else { s }
}

/// Teks laporan (sudah disamarkan).
pub fn text(i: &Info, cwd: &Path) -> String {
    let mut t = format!("#lapor llmy {} · {}/{}\n", crate::VERSION, std::env::consts::OS, std::env::consts::ARCH);
    if !i.model.is_empty() {
        t += &format!("model: {}\n", one_line(&i.model, 80));
    }
    if !i.end.is_empty() {
        t += &format!("akhir: {}\n", one_line(&i.end, 300));
    }
    if !i.request.trim().is_empty() {
        t += &format!("permintaan: {}\n", one_line(&i.request, 300));
    }
    if !i.tools.is_empty() {
        let n = i.tools.len();
        let shown: Vec<String> = i.tools.iter().skip(n.saturating_sub(10)).map(|x| one_line(x, 160)).collect();
        t += &format!("tool ({n}): {}\n", shown.join(" · "));
    }
    if !i.note.trim().is_empty() {
        t += &format!("catatan: {}\n", one_line(&i.note, 400));
    }
    let t = anonymize(&t, cwd);
    let t = crate::tele::redact(&t);
    if t.chars().count() > MAX { t.chars().take(MAX).collect::<String>() + "…" } else { t }
}

/// Folder kerja -> `<proyek>`, home -> `~`.
pub fn anonymize(s: &str, cwd: &Path) -> String {
    let mut out = s.to_string();
    let c = cwd.display().to_string();
    if c.len() > 1 {
        out = out.replace(&c, "<proyek>");
    }
    if let Some(h) = crate::sys::home().map(|h| h.display().to_string()).filter(|h| h.len() > 1) {
        out = out.replace(&h, "~");
    }
    out
}

/// Tautan yang membuka chat bot dengan `text` di kotak pesan (core.telegram.org/api/links: `t.me/<username>?text=`).
pub fn link(text: &str) -> String {
    let mut q = String::new();
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => q.push(b as char),
            _ => q += &format!("%{b:02X}"),
        }
    }
    format!("https://t.me/{}?text={q}", bot())
}

/// `llmy lapor [catatan]`: laporan tanpa sesi (versi, OS, model bawaan, metrik giliran terakhir).
pub fn cli(args: &[String]) -> i32 {
    let cwd = std::env::current_dir().unwrap_or_default();
    let cfg = crate::api::Config::load();
    let model = crate::provider::env("LLMY_MODEL")
        .or_else(|| cfg.default.as_ref().map(|d| format!("{d}/{}", cfg.providers.get(d).and_then(|p| p.model.clone()).unwrap_or_default())))
        .unwrap_or_else(|| "ollama (bawaan)".into());
    let end = crate::metrics::last_line().map(|l| format!("giliran terakhir: {l}")).unwrap_or_default();
    let info = Info { note: args.join(" "), model, end, ..Default::default() };
    let t = text(&info, &cwd);
    let url = link(&t);
    eprintln!("Laporan untuk @{} (periksa dulu; isinya terisi di Telegram dan Anda yang menekan kirim):\n\n{t}", bot());
    println!("{url}");
    if let Some((b, chat)) = crate::tele::configured() {
        match b.send_link(chat, &format!("Laporan bug llmy siap dikirim:\n\n{t}"), &format!("Kirim ke @{}", bot()), &url, &crate::cancel::Cancel::default()) {
            Ok(_) => eprintln!("Juga dikirim ke Telegram Anda sebagai tombol."),
            Err(e) => eprintln!("Gagal mengirim ke Telegram Anda: {e}"),
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn laporan_disamarkan_dan_tautan_t_me() {
        let cwd = Path::new("/rumah/budi/proyek-rahasia");
        let i = Info {
            note: "curl  menebak\nalamat".into(),
            model: "zai/glm-4.7-flash".into(),
            end: "Stuck: 8 tool gagal".into(),
            request: "cari berita di /rumah/budi/proyek-rahasia/a.txt".into(),
            tools: vec!["curl ✗ HTTP 404".into(), "read ok".into()],
        };
        let t = text(&i, cwd);
        assert!(t.starts_with("#lapor llmy "), "{t}");
        assert!(t.contains("permintaan: cari berita di <proyek>/a.txt"), "{t}");
        assert!(t.contains("tool (2): curl ✗ HTTP 404 · read ok"), "{t}");
        assert!(t.contains("catatan: curl menebak alamat"), "{t}");
        assert!(!t.contains("proyek-rahasia"), "{t}");
        let u = link("a b&c=d\nü");
        assert_eq!(u, "https://t.me/buglaporbot?text=a%20b%26c%3Dd%0A%C3%BC");
        let panjang = Info { note: "x".repeat(5000), ..Default::default() };
        assert!(text(&panjang, cwd).chars().count() <= MAX + 1);
    }
}
