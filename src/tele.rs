//! Bot Telegram (2026-12-02, usul pengguna): notifikasi giliran selesai/berhenti (dengan cuplikan jawaban) dan izin
//! yang menunggu, tombol izin, pesan dan file dari pemilik bot ke agent.
//!
//! - Token dan chat dari env `LLMY_TELEGRAM_TOKEN`/`LLMY_TELEGRAM_CHAT` atau bagian `web` api.json (menu `llmy setup`,
//!   pemasangan dengan kode sekali pakai). Token tidak pernah masuk env `bash` dan dihapus dari pesan galat.
//! - Hanya ke https://api.telegram.org. Pesan dari chat lain diabaikan; izin path yang dijaga tetap harus di terminal.
//! - Hanya mode interaktif. Pembaruan lama (sebelum llmy jalan) dibuang. Satu token hanya boleh dibaca satu proses:
//!   balasan 409 menghentikan pembacaan, notifikasi tetap jalan.
//! - `LLMY_TELEGRAM=off` mematikan. `LLMY_TELEGRAM_BASE` khusus uji (hanya alamat lokal).

use crate::agent::Ev;
use crate::cancel::Cancel;
use crate::http::{self, Req};
use crate::perm::Answer;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

pub const TOKEN: &str = "LLMY_TELEGRAM_TOKEN";
pub const CHAT: &str = "LLMY_TELEGRAM_CHAT";
/// Batas file dari Telegram (Bot API: getFile maks. 20 MB).
const MAX_FILE: u64 = 20 << 20;
/// Batas teks satu pesan Telegram 4096 karakter.
const MAX_TEXT: usize = 3900;

#[derive(Clone)]
pub struct Bot {
    token: String,
    base: String,
}

/// Dari Telegram ke UI.
pub enum In {
    /// Tombol izin: (nomor izin, jawaban, id callback).
    Answer(u64, Answer, String),
    Text(String),
    /// File tersimpan (path relatif ke folder kerja) dan keterangannya.
    File { path: String, caption: String },
    Stop,
    /// Pemberitahuan untuk layar (pembacaan berhenti, file gagal diambil).
    Note(String),
}

/// Dari UI ke Telegram (lewat thread kirim, supaya UI tidak menunggu jaringan).
pub enum Out {
    Text(String),
    /// Pesan izin nomor `n`; tanpa tombol bila `buttons` kosong.
    Ask { n: u64, text: String, buttons: Vec<(String, String)> },
    /// Ganti pesan izin `n` (tombol hilang).
    Resolve { n: u64, text: String },
    Callback { id: String, text: String },
    /// Pesan dengan tombol tautan (laporan bug siap kirim, `lapor.rs`).
    Link { text: String, label: String, url: String },
}

/// Bot yang dipasang: (bot, chat id), atau None.
pub fn configured() -> Option<(Bot, i64)> {
    if crate::provider::env("LLMY_TELEGRAM").as_deref() == Some("off") {
        return None;
    }
    let token = crate::web::secret(TOKEN)?;
    let chat = crate::web::secret(CHAT)?.trim().parse().ok()?;
    Some((Bot::new(&token), chat))
}

impl Bot {
    pub fn new(token: &str) -> Bot {
        let base = crate::provider::env("LLMY_TELEGRAM_BASE")
            .filter(|b| http::is_local(b))
            .unwrap_or_else(|| "https://api.telegram.org".into());
        Bot { token: token.trim().to_string(), base }
    }

    fn scrub(&self, s: &str) -> String {
        if self.token.is_empty() { s.to_string() } else { s.replace(&self.token, "***") }
    }

    /// Panggil method Bot API. Err((status HTTP, pesan)); status 0 = jaringan.
    pub fn call(&self, method: &str, body: &Value, cancel: &Cancel) -> Result<Value, (u16, String)> {
        self.post(method, &[], body.to_string().as_bytes(), cancel)
    }

    fn post(&self, method: &str, headers: &[(&str, String)], body: &[u8], cancel: &Cancel) -> Result<Value, (u16, String)> {
        let path = format!("/bot{}/{method}", self.token);
        let req = Req { base: &self.base, method: "POST", path: &path, headers, body: "" };
        let mut raw = String::new();
        let r = http::upload(&req, body, cancel, &mut |l| {
            raw.push_str(l);
            raw.push('\n');
            Ok(())
        });
        if let Err(f) = r {
            return Err((f.status, self.scrub(&f.msg)));
        }
        let v: Value = serde_json::from_str(&raw).map_err(|e| (0, format!("balasan Telegram bukan JSON: {e}")))?;
        if v["ok"].as_bool() != Some(true) {
            let code = v["error_code"].as_u64().unwrap_or(0) as u16;
            return Err((code, self.scrub(v["description"].as_str().unwrap_or("ditolak Telegram"))));
        }
        Ok(v["result"].clone())
    }

    /// Nama bot (`getMe`), untuk memeriksa token.
    pub fn name(&self, cancel: &Cancel) -> Result<String, String> {
        let v = self.call("getMe", &json!({}), cancel).map_err(|e| e.1)?;
        Ok(v["username"].as_str().unwrap_or("bot").to_string())
    }

    pub fn send(&self, chat: i64, text: &str, buttons: &[(String, String)], cancel: &Cancel) -> Result<i64, String> {
        let mut body = json!({"chat_id": chat, "text": clip(text), "disable_web_page_preview": true});
        if !buttons.is_empty() {
            let row: Vec<Value> = buttons.iter().map(|(t, d)| json!({"text": t, "callback_data": d})).collect();
            body["reply_markup"] = json!({"inline_keyboard": [row]});
        }
        let v = self.call("sendMessage", &body, cancel).map_err(|e| e.1)?;
        Ok(v["message_id"].as_i64().unwrap_or(0))
    }

    /// Pesan dengan satu tombol tautan (inline keyboard `url`); bila tombol ditolak (URL terlalu panjang), tautan masuk ke teks.
    pub fn send_link(&self, chat: i64, text: &str, label: &str, url: &str, cancel: &Cancel) -> Result<i64, String> {
        let body = json!({"chat_id": chat, "text": clip(text), "disable_web_page_preview": true,
            "reply_markup": {"inline_keyboard": [[{"text": label, "url": url}]]}});
        match self.call("sendMessage", &body, cancel) {
            Ok(v) => Ok(v["message_id"].as_i64().unwrap_or(0)),
            Err(_) => self.send(chat, &format!("{}\n\n{label}: {url}", clip(text)), &[], cancel),
        }
    }

    /// Kirim file (multipart): `how` = (method `send*`, nama bagian file `photo`/`audio`/`document`/...).
    pub fn send_file(&self, chat: i64, how: (&str, &str), name: &str, data: &[u8], caption: &str, cancel: &Cancel) -> Result<i64, String> {
        let (method, field) = how;
        let boundary = format!("llmy{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
        // Nama file di header bagian: tanpa kutip dan ganti baris.
        let name: String = name.chars().map(|c| if c == '"' || c == '\\' || c.is_control() { '_' } else { c }).collect();
        let mut body = Vec::with_capacity(data.len() + 512);
        let mut part = |k: &str, v: &str| {
            body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n").as_bytes());
        };
        part("chat_id", &chat.to_string());
        if !caption.is_empty() {
            part("caption", caption);
        }
        body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes());
        body.extend(data);
        body.extend(format!("\r\n--{boundary}--\r\n").as_bytes());
        let headers = [("Content-Type", format!("multipart/form-data; boundary={boundary}"))];
        let v = self.post(method, &headers, &body, cancel).map_err(|e| e.1)?;
        Ok(v["message_id"].as_i64().unwrap_or(0))
    }

    /// Pembaruan mulai `offset`, menunggu sampai `wait` detik.
    pub fn updates(&self, offset: i64, wait: u64, cancel: &Cancel) -> Result<Vec<Value>, (u16, String)> {
        let v = self.call("getUpdates", &json!({"offset": offset, "timeout": wait, "allowed_updates": ["message", "callback_query"]}), cancel)?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }

    /// Buang pembaruan yang menumpuk sebelum llmy jalan; kembalikan offset berikutnya.
    pub fn skip_old(&self, cancel: &Cancel) -> Result<i64, (u16, String)> {
        let v = self.updates(-1, 0, cancel)?;
        Ok(v.last().and_then(|u| u["update_id"].as_i64()).map_or(0, |i| i + 1))
    }

    /// Unduh file Telegram ke `dir` (nama aman, tidak menimpa). Path lengkap file.
    fn download(&self, file_id: &str, name: &str, dir: &Path, cancel: &Cancel) -> Result<PathBuf, String> {
        let f = self.call("getFile", &json!({"file_id": file_id}), cancel).map_err(|e| e.1)?;
        if f["file_size"].as_u64().unwrap_or(0) > MAX_FILE {
            return Err("file lebih dari 20 MB".into());
        }
        let fp = f["file_path"].as_str().ok_or("Telegram tidak memberi file_path")?;
        if fp.contains("..") || fp.starts_with('/') {
            return Err("file_path tidak sah".into());
        }
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let dest = free_name(dir, &safe_name(name));
        let tmp = dest.with_extension("part");
        let mut out = std::fs::File::create(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
        let path = format!("/file/bot{}/{fp}", self.token);
        let req = Req { base: &self.base, method: "GET", path: &path, headers: &[], body: "" };
        let r = http::download(&req, cancel, &mut out, MAX_FILE);
        drop(out);
        if let Err(e) = r {
            let _ = std::fs::remove_file(&tmp);
            return Err(self.scrub(&e.msg));
        }
        std::fs::rename(&tmp, &dest).map_err(|e| format!("{}: {e}", dest.display()))?;
        Ok(dest)
    }
}

fn clip(s: &str) -> String {
    if s.chars().count() <= MAX_TEXT {
        return s.to_string();
    }
    s.chars().take(MAX_TEXT).collect::<String>() + "\n…"
}

/// Nama file dari Telegram tanpa folder, tanpa titik di depan, tanpa karakter kendali.
pub fn safe_name(n: &str) -> String {
    let base = n.rsplit(['/', '\\']).next().unwrap_or("");
    let s: String = base
        .chars()
        .map(|c| if c.is_control() || matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c })
        .collect::<String>()
        .trim_start_matches('.')
        .trim()
        .chars()
        .take(120)
        .collect();
    if s.is_empty() { "file".into() } else { s }
}

/// `dir/name`, atau `dir/name-2.ext`, ... bila sudah ada.
fn free_name(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    if !p.exists() {
        return p;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    (2..).map(|i| dir.join(format!("{stem}-{i}{ext}"))).find(|p| !p.exists()).unwrap()
}

/// Jawaban tombol: "y:3" -> (3, Yes).
fn parse_button(d: &str) -> Option<(u64, Answer)> {
    let (a, n) = d.split_once(':')?;
    let a = match a {
        "y" => Answer::Yes,
        "a" => Answer::Always,
        "n" => Answer::No,
        _ => return None,
    };
    Some((n.parse().ok()?, a))
}

/// Thread kirim: urut, tanpa membuat UI menunggu; menyimpan id pesan izin untuk diganti sesudah dijawab.
pub fn outbox(bot: Bot, chat: i64) -> Sender<Out> {
    let (tx, rx): (Sender<Out>, Receiver<Out>) = channel();
    std::thread::spawn(move || {
        let cancel = Cancel::default();
        let mut asks: HashMap<u64, i64> = HashMap::new();
        for o in rx {
            match o {
                Out::Text(t) => {
                    let _ = bot.send(chat, &t, &[], &cancel);
                }
                Out::Link { text, label, url } => {
                    let _ = bot.send_link(chat, &text, &label, &url, &cancel);
                }
                Out::Ask { n, text, buttons } => {
                    if let Ok(id) = bot.send(chat, &text, &buttons, &cancel) {
                        asks.insert(n, id);
                    }
                }
                Out::Resolve { n, text } => {
                    if let Some(id) = asks.remove(&n) {
                        let _ = bot.call("editMessageText", &json!({"chat_id": chat, "message_id": id, "text": clip(&text)}), &cancel);
                    }
                }
                Out::Callback { id, text } => {
                    let _ = bot.call("answerCallbackQuery", &json!({"callback_query_id": id, "text": text}), &cancel);
                }
            }
        }
    });
    tx
}

/// Thread baca: long polling, hanya dari `chat`; file disimpan ke `<cwd>/inbox/`.
pub fn listen(bot: Bot, chat: i64, cwd: PathBuf, tx: Sender<Ev>) {
    std::thread::spawn(move || {
        let cancel = Cancel::default();
        let send = |i: In| tx.send(Ev::Tele(i)).is_ok();
        let gone = |code: u16, msg: &str| match code {
            409 => Some("Bot Telegram sedang dibaca proses lain (llmy lain atau rprompt); pesan dari Telegram tidak diterima di sini, notifikasi tetap jalan.".to_string()),
            401 | 404 => Some(format!("Token bot Telegram ditolak ({msg}); perbarui lewat /setup.")),
            _ => None,
        };
        let mut offset = loop {
            match bot.skip_old(&cancel) {
                Ok(o) => break o,
                Err((c, m)) => {
                    if let Some(g) = gone(c, &m) {
                        send(In::Note(g));
                        return;
                    }
                    std::thread::sleep(Duration::from_secs(10));
                }
            }
        };
        let mut wait = 5;
        loop {
            let ups = match bot.updates(offset, 25, &cancel) {
                Ok(u) => {
                    wait = 5;
                    u
                }
                Err((c, m)) => {
                    if let Some(g) = gone(c, &m) {
                        send(In::Note(g));
                        return;
                    }
                    std::thread::sleep(Duration::from_secs(wait));
                    wait = (wait * 2).min(60);
                    continue;
                }
            };
            for u in ups {
                offset = offset.max(u["update_id"].as_i64().unwrap_or(0) + 1);
                if let Some(ev) = handle(&bot, chat, &cwd, &u, &cancel)
                    && !send(ev)
                {
                    return;
                }
            }
        }
    });
}

/// Satu pembaruan -> peristiwa UI, atau None (bukan dari pemilik, atau tidak dikenal).
fn handle(bot: &Bot, chat: i64, cwd: &Path, u: &Value, cancel: &Cancel) -> Option<In> {
    if let Some(q) = u.get("callback_query") {
        if q["from"]["id"].as_i64() != Some(chat) || q["message"]["chat"]["id"].as_i64() != Some(chat) {
            return None;
        }
        let (n, a) = parse_button(q["data"].as_str()?)?;
        return Some(In::Answer(n, a, q["id"].as_str().unwrap_or("").to_string()));
    }
    let m = u.get("message")?;
    // Hanya chat pribadi pemilik: chat.id dan from.id sama dengan chat yang dipasangkan.
    if m["chat"]["id"].as_i64() != Some(chat) || m["from"]["id"].as_i64() != Some(chat) {
        return None;
    }
    let caption = m["caption"].as_str().unwrap_or("").trim().to_string();
    let file = if let Some(d) = m.get("document") {
        Some((d["file_id"].as_str()?, d["file_name"].as_str().unwrap_or("dokumen").to_string()))
    } else if let Some(p) = m["photo"].as_array().and_then(|v| v.last()) {
        Some((p["file_id"].as_str()?, format!("foto-{}.jpg", m["message_id"].as_i64().unwrap_or(0))))
    } else {
        ["audio", "voice", "video"].iter().find_map(|k| {
            let d = m.get(*k)?;
            let ext = match *k { "voice" => "ogg", "video" => "mp4", _ => "mp3" };
            Some((d["file_id"].as_str()?, d["file_name"].as_str().map(String::from).unwrap_or(format!("{k}-{}.{ext}", m["message_id"]))))
        })
    };
    if let Some((id, name)) = file {
        return Some(match bot.download(id, &name, &cwd.join("inbox"), cancel) {
            Ok(p) => In::File { path: p.strip_prefix(cwd).unwrap_or(&p).display().to_string().replace('\\', "/"), caption },
            Err(e) => In::Note(format!("File dari Telegram gagal diambil: {e}")),
        });
    }
    let t = m["text"].as_str()?.trim();
    match t {
        "" | "/start" | "/help" => None,
        "/stop" => Some(In::Stop),
        _ => Some(In::Text(t.to_string())),
    }
}

/// Tombol untuk izin nomor `n`; tanpa tombol untuk path yang dijaga.
pub fn ask_buttons(n: u64, always: Option<&str>, guarded: bool) -> Vec<(String, String)> {
    if guarded {
        return vec![];
    }
    let mut b = vec![("✅ Ya".to_string(), format!("y:{n}"))];
    if let Some(a) = always {
        b.push((a.chars().take(30).collect(), format!("a:{n}")));
    }
    b.push(("❌ Tidak".into(), format!("n:{n}")));
    b
}

/// Pemasangan: tunggu pesan berisi `code` dari chat pribadi; chat id pengirimnya. `stop` diperiksa tiap putaran.
pub fn pair(bot: &Bot, code: &str, secs: u64, stop: &mut dyn FnMut() -> bool) -> Result<Option<i64>, String> {
    let cancel = Cancel::default();
    let mut offset = bot.skip_old(&cancel).map_err(|e| e.1)?;
    let end = std::time::Instant::now() + Duration::from_secs(secs);
    while std::time::Instant::now() < end {
        if stop() {
            return Ok(None);
        }
        for u in bot.updates(offset, 1, &cancel).map_err(|e| e.1)? {
            offset = offset.max(u["update_id"].as_i64().unwrap_or(0) + 1);
            let m = &u["message"];
            let private = m["chat"]["type"].as_str() == Some("private");
            if private && m["text"].as_str().is_some_and(|t| t.contains(code)) && let Some(id) = m["chat"]["id"].as_i64() {
                // Konfirmasi offset supaya pesan kode tidak terbaca lagi sebagai prompt.
                let _ = bot.updates(offset, 0, &cancel);
                return Ok(Some(id));
            }
        }
    }
    Ok(None)
}

// ---- tool `telegram`: model mengirim pesan dan file ke Telegram pemilik (2026-12-03, usul pengguna) ----

/// Batas unggah Bot API.
pub const MAX_UPLOAD: u64 = 50 << 20;
/// Batas foto (`sendPhoto`); lebih besar dikirim sebagai dokumen.
const MAX_PHOTO: u64 = 10 << 20;
/// Batas keterangan file.
const MAX_CAPTION: usize = 1000;

/// Jenis kiriman untuk file: (jenis, method Bot API, nama bagian file). `kind` dari model menang bila dikenal; selain itu
/// dari ekstensi. Format yang tidak diputar Telegram (wav, flac, mov) dikirim sebagai dokumen.
pub fn media(path: &Path, kind: &str, size: u64) -> (&'static str, &'static str, &'static str) {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let k = match kind {
        "photo" | "picture" | "image" => "photo",
        "animation" | "gif" => "animation",
        "voice" => "voice",
        "audio" | "sound" | "music" => "audio",
        "video" => "video",
        "document" | "file" => "document",
        _ => match ext.as_str() {
            "jpg" | "jpeg" | "png" | "webp" => "photo",
            "gif" => "animation",
            "ogg" | "oga" | "opus" => "voice",
            "mp3" | "m4a" => "audio",
            "mp4" => "video",
            _ => "document",
        },
    };
    match k {
        "photo" if size <= MAX_PHOTO => ("photo", "sendPhoto", "photo"),
        "animation" => ("animation", "sendAnimation", "animation"),
        "voice" => ("voice", "sendVoice", "voice"),
        "audio" => ("audio", "sendAudio", "audio"),
        "video" => ("video", "sendVideo", "video"),
        _ => ("document", "sendDocument", "document"),
    }
}

/// Nilai rahasia yang dikenal llmy (kunci provider dan tool, token bot) diganti `***` sebelum teks keluar.
pub fn redact(text: &str) -> String {
    let mut out = text.to_string();
    let mut names: Vec<String> = crate::web::KEYS.iter().map(|(_, k)| k.to_string()).collect();
    names.push(TOKEN.into());
    names.extend(crate::setup::WEB.iter().filter(|w| w.secret).map(|w| w.var.to_string()));
    names.extend(std::env::vars().map(|(k, _)| k).filter(|k| ["_KEY", "_TOKEN", "_SECRET"].iter().any(|s| k.ends_with(s))));
    let mut vals: Vec<String> = names.iter().filter_map(|n| crate::web::secret(n)).collect();
    vals.extend(crate::api::Config::load().providers.into_values().filter_map(|p| p.key));
    for v in vals {
        if v.trim().len() >= 8 {
            out = out.replace(v.trim(), "***");
        }
    }
    out
}

/// Jalankan tool `telegram`: teks saja, file saja, atau file dengan keterangan. Penerima selalu chat pemilik yang dipasang.
pub fn run_tool(text: &str, file: Option<&Path>, kind: &str, cancel: &Cancel) -> crate::tools::Output {
    use crate::tools::Output;
    let Some((bot, chat)) = configured() else {
        return Output::err("bot Telegram belum dipasang (llmy setup -> Bot Telegram)");
    };
    let text = redact(text.trim());
    let Some(path) = file else {
        // Teks panjang: dikirim sebagai file .txt, bukan dipotong.
        if text.chars().count() > MAX_TEXT {
            return match bot.send_file(chat, ("sendDocument", "document"), "pesan.txt", text.as_bytes(), "", cancel) {
                Ok(_) => Output { text: "Sent to the user's Telegram as pesan.txt (the text was too long for one message).".into(), summary: "terkirim sebagai pesan.txt".into(), ok: true },
                Err(e) => Output::err(format!("Telegram: {e}")),
            };
        }
        return match bot.send(chat, &text, &[], cancel) {
            Ok(_) => Output { text: "Message sent to the user's Telegram.".into(), summary: "pesan terkirim".into(), ok: true },
            Err(e) => Output::err(format!("Telegram: {e}")),
        };
    };
    let data = match std::fs::read(path) {
        Ok(d) => d,
        Err(e) => return Output::err(format!("membaca {}: {e}", path.display())),
    };
    if data.len() as u64 > MAX_UPLOAD {
        return Output::err(format!("{} lebih dari 50 MB, batas unggah bot Telegram", path.display()));
    }
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
    let (k, method, field) = media(path, kind, data.len() as u64);
    // Keterangan panjang dikirim sebagai pesan sendiri sesudah file.
    let (caption, after) = if text.chars().count() <= MAX_CAPTION { (text.as_str(), "") } else { ("", text.as_str()) };
    let size = if data.len() >= 1 << 20 { format!("{:.1} MB", data.len() as f64 / (1 << 20) as f64) } else { format!("{} KB", data.len().div_ceil(1024)) };
    let label = match k {
        "photo" => "gambar",
        "animation" => "animasi",
        "voice" => "pesan suara",
        "audio" => "audio",
        "video" => "video",
        _ => "dokumen",
    };
    match bot.send_file(chat, (method, field), &name, &data, caption, cancel) {
        Ok(_) => {
            if !after.is_empty() && let Err(e) = bot.send(chat, after, &[], cancel) {
                return Output::err(format!("{name} terkirim, tetapi pesannya gagal: {e}"));
            }
            Output { text: format!("Sent {name} to the user's Telegram as {k} ({size})."), summary: format!("{label} {name} terkirim ({size})"), ok: true }
        }
        Err(e) => Output::err(format!("Telegram {method}: {e}")),
    }
}

pub fn tool_schema() -> Option<Value> {
    configured()?;
    Some(json!({"type":"function","function":{"name":"telegram",
        "description":"Send a message, file, picture, or sound to the user's own Telegram (the bot paired in llmy setup). Use it only when the user asks to send something to Telegram or to their phone. The recipient is always the user. Pictures (jpg, png, webp), gif, voice (ogg), audio (mp3, m4a), and mp4 video are sent so Telegram shows or plays them; other files as documents. Max 50 MB.",
        "parameters":{"type":"object","properties":{
            "text":{"type":"string","description":"Message, or caption when path is given"},
            "path":{"type":"string","description":"File to send, relative to the working directory"},
            "kind":{"type":"string","enum":["auto","photo","animation","voice","audio","video","document"],"description":"Default auto: chosen from the file extension"}},
        "required":[]}}}))
}

#[cfg(test)]
mod tests {
    #[test]
    fn jenis_kiriman_dari_ekstensi_dan_kind() {
        let m = |p: &str, k: &str, n: u64| media(Path::new(p), k, n);
        assert_eq!(m("a/grafik.PNG", "auto", 100), ("photo", "sendPhoto", "photo"));
        assert_eq!(m("besar.jpg", "auto", 11 << 20), ("document", "sendDocument", "document"));
        assert_eq!(m("x.gif", "", 1).1, "sendAnimation");
        assert_eq!(m("x.ogg", "auto", 1).1, "sendVoice");
        assert_eq!(m("x.mp3", "auto", 1).1, "sendAudio");
        assert_eq!(m("x.wav", "auto", 1).1, "sendDocument");
        assert_eq!(m("x.mp4", "auto", 1).1, "sendVideo");
        assert_eq!(m("x.pdf", "auto", 1).1, "sendDocument");
        assert_eq!(m("x.pdf", "photo", 1).1, "sendPhoto");
        assert_eq!(m("x.png", "document", 1).1, "sendDocument");
        assert_eq!(m("x.wav", "sound", 1).1, "sendAudio");
    }

    use super::*;

    #[test]
    fn nama_file_aman() {
        assert_eq!(safe_name("../../etc/passwd"), "passwd");
        assert_eq!(safe_name("..\\x\\.bashrc"), "bashrc");
        assert_eq!(safe_name("a:b?.pdf"), "a_b_.pdf");
        assert_eq!(safe_name("..."), "file");
        assert_eq!(safe_name("laporan akhir.docx"), "laporan akhir.docx");
    }

    #[test]
    fn tombol_dan_nama_bebas() {
        assert_eq!(parse_button("y:3").map(|x| x.0), Some(3));
        assert!(matches!(parse_button("a:12"), Some((12, Answer::Always))));
        assert!(parse_button("x:1").is_none() && parse_button("y:z").is_none());
        assert!(ask_buttons(1, Some("Ya, selalu"), true).is_empty());
        assert_eq!(ask_buttons(1, None, false).len(), 2);
        let d = std::env::temp_dir().join(format!("llmy-tele-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("a.txt"), "").unwrap();
        std::fs::write(d.join("a-2.txt"), "").unwrap();
        assert_eq!(free_name(&d, "a.txt"), d.join("a-3.txt"));
        assert_eq!(free_name(&d, "b"), d.join("b"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn token_disamarkan() {
        let b = Bot { token: "123:ABC".into(), base: String::new() };
        assert_eq!(b.scrub("gagal /bot123:ABC/getMe"), "gagal /bot***/getMe");
    }
}
