//! `llmy setup`: TUI inline untuk memasang provider LLM gratis (protokol OpenAI) atau server sendiri (Ollama/OpenAI di
//! alamat mana pun). Kunci diperiksa dengan mengambil daftar model, lalu profil disimpan seperti `llmy api set`.

use crate::api::{self, Config, Profile};
use crate::cancel::Cancel;
use crate::http::{self, Req};
use crate::provider::Kind;
use crate::ui::sanitize;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::{execute, terminal};
use std::io::{IsTerminal, Write};
use std::time::Duration;

const RST: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";
const RED: &str = "\x1b[31m";
const GREEN: &str = "\x1b[32m";
const CYAN: &str = "\x1b[36m";
/// Baris daftar yang tampil sekaligus.
const WINDOW: usize = 12;

pub struct Free {
    /// Nama profil di api.json, dipakai sebagai `-m <name>/<model>`.
    pub name: &'static str,
    /// Protokol: OpenAI, kecuali Gemini (native).
    pub kind: Kind,
    /// Env kunci, yang pertama untuk pesan; dipakai bila api.json tidak menyimpan kunci.
    pub env: &'static [&'static str],
    /// Bisa dipakai tanpa akun: tanpa kunci, header Authorization tidak dikirim.
    pub keyless: bool,
    pub label: &'static str,
    /// Alamat protokol OpenAI; `{account}` diganti Account ID (Cloudflare).
    pub base: &'static str,
    /// Alamat daftar model bila bukan `{base}/models`.
    pub list: Option<&'static str>,
    /// Alamat untuk memeriksa kunci bila daftar model bisa dibaca tanpa kunci.
    pub check: Option<&'static str>,
    /// Daftar model terbuka tanpa kunci, dan tidak ada `check`: kunci baru teruji saat dipakai.
    pub public_list: bool,
    pub key_url: &'static str,
    pub key_hint: &'static str,
    /// Disarankan untuk kerja agent (mendukung tool call), terbaik dulu.
    pub models: &'static [&'static str],
    /// Hanya model berakhiran `:free` (OpenRouter).
    pub only_free: bool,
    /// Model gratis tidak tercantum di `/models` server (Z.ai, BigModel: hanya model berbayar yang terdaftar): saran llmy
    /// selalu tampil sebagai "gratis", model lain dari server ditandai berbayar.
    pub unlisted: bool,
    pub note: &'static str,
}

// Diperiksa dengan dokumentasi resmi pada 2026-11-26; ID model cepat berganti, jadi daftar
// dari server didahulukan dan yang di sini hanya saran.
pub const FREE: [Free; 14] = [
    Free {
        name: "groq", kind: Kind::OpenAi, env: &["GROQ_API_KEY"], keyless: false,
        label: "Groq", base: "https://api.groq.com/openai/v1", list: None, check: None, public_list: false,
        key_url: "https://console.groq.com/keys", key_hint: "",
        models: &["openai/gpt-oss-120b", "qwen/qwen3.8-27b", "llama-3.3-70b-versatile"],
        only_free: false, unlisted: false, note: "sangat cepat; gratis 30 permintaan dan 8K token per menit",
    },
    Free {
        name: "cerebras", kind: Kind::OpenAi, env: &["CEREBRAS_API_KEY"], keyless: false,
        label: "Cerebras", base: "https://api.cerebras.ai/v1", list: None, check: None, public_list: false,
        key_url: "https://cloud.cerebras.ai", key_hint: "",
        models: &["qwen-3.8-27b", "gpt-oss-120b"],
        only_free: false, unlisted: false, note: "sangat cepat; kredit uji coba, gpt-oss-120b hanya 5 permintaan per menit",
    },
    Free {
        name: "openrouter", kind: Kind::OpenAi, env: &["OPENROUTER_API_KEY"], keyless: false,
        label: "OpenRouter (model :free)", base: "https://openrouter.ai/api/v1", list: None,
        check: Some("https://openrouter.ai/api/v1/key"), public_list: true,
        key_url: "https://openrouter.ai/keys", key_hint: "sk-or-v1-",
        // nemotron-3-ultra-550b-a55b (saran pertama sampai v0.74.0): 404 "Function ... Not found for account" di NVIDIA, OpenRouter, dan
        // Kilo, hilang dari daftar :free kenari (2026-12-26/27). Kini pilihan kedua (pengguna: akun lain bisa saja lancar), dengan
        // keterangan `star`; pertama = Super VL: tool call lulus di keempatnya, alur AI-DLC tuntas di NVIDIA.
        models: &["nvidia/nemotron-3.5-super-vl:free", "nvidia/nemotron-3-ultra-550b-a55b:free", "google/gemma-4-31b-it:free"],
        only_free: true, unlisted: false, note: "model :free berganti-ganti; 20 permintaan per menit, 50 per hari",
    },
    Free {
        name: "cohere", kind: Kind::OpenAi, env: &["COHERE_API_KEY"], keyless: false,
        label: "Cohere", base: "https://api.cohere.ai/compatibility/v1",
        list: Some("https://api.cohere.com/v1/models?endpoint=chat"), check: None, public_list: false,
        key_url: "https://dashboard.cohere.com/api-keys", key_hint: "",
        models: &["command-a-plus-05-2026", "command-a-03-2025", "command-a-reasoning-08-2025"],
        only_free: false, unlisted: false, note: "kunci trial: 20 permintaan per menit, 1.000 per bulan",
    },
    Free {
        name: "nvidia", kind: Kind::OpenAi, env: &["NVIDIA_API_KEY"], keyless: false,
        label: "NVIDIA NIM", base: "https://integrate.api.nvidia.com/v1", list: None, check: None, public_list: true,
        key_url: "https://build.nvidia.com (Get API Key di halaman model)", key_hint: "",
        models: &["nvidia/nemotron-3.5-super-vl-120b-a12b", "nvidia/nemotron-3-ultra-550b-a55b", "z-ai/glm-5.3-flash", "moonshotai/kimi-k3.1-pro"],
        only_free: false, unlisted: false, note: "gratis untuk pengembangan; sekitar 40 permintaan per menit",
    },
    Free {
        name: "cloudflare", kind: Kind::OpenAi, env: &["CLOUDFLARE_API_TOKEN"], keyless: false,
        label: "Cloudflare Workers AI", base: "https://api.cloudflare.com/client/v4/accounts/{account}/ai/v1",
        list: Some("https://api.cloudflare.com/client/v4/accounts/{account}/ai/models/search?task=Text%20Generation"),
        check: None, public_list: false,
        key_url: "https://dash.cloudflare.com/profile/api-tokens (API token, izin Workers AI)", key_hint: "",
        models: &["@cf/qwen/qwen3.8-27b", "@cf/zai-org/glm-4.7-flash", "@cf/openai/gpt-oss-120b"],
        only_free: false, unlisted: false, note: "10.000 neuron per hari gratis; butuh Account ID",
    },
    // Ditambahkan 2026-11-26 dari dokumentasi resmi dan uji endpoint (tanpa kunci / kunci salah).
    Free {
        name: "zai", kind: Kind::OpenAi, env: &["ZAI_API_KEY", "Z_AI_API_KEY"], keyless: false,
        label: "Z.ai (GLM Flash)", base: "https://api.z.ai/api/paas/v4", list: None, check: None, public_list: false,
        key_url: "https://z.ai/manage-apikey/apikey-list (Standard API Key, bukan Coding Plan)", key_hint: "",
        // Dicek 2026-12-03 dengan kunci asli: glm-4.5-flash menjawab, glm-4.7-flash 429 (sibuk); keduanya tidak ada di /models.
        // glm-4.6v-flash (vision, usul pengguna 2026-12-05): ada (429 "overloaded", bukan 1211 "Unknown Model"); tool call belum teruji.
        models: &["glm-4.5-flash", "glm-4.7-flash", "glm-4.6v-flash"],
        only_free: false, unlisted: true, note: "gratis hanya glm-4.5-flash, glm-4.7-flash, glm-4.6v-flash (sering sibuk, 429); model lain berbayar",
    },
    Free {
        name: "bigmodel", kind: Kind::OpenAi, env: &["ZHIPU_API_KEY", "BIGMODEL_API_KEY", "ZAI_API_KEY", "Z_AI_API_KEY"], keyless: false,
        label: "Zhipu BigModel (Tiongkok)", base: "https://open.bigmodel.cn/api/paas/v4", list: None, check: None, public_list: false,
        key_url: "https://bigmodel.cn/usercenter/proj-mgmt/apikeys", key_hint: "",
        // glm-4-flash-250414 dibuang: "模型不存在" (model tidak ada), dicek 2026-12-03.
        models: &["glm-4.5-flash", "glm-4.7-flash", "glm-4.6v-flash"],
        only_free: false, unlisted: true, note: "gratis hanya glm-4.5-flash, glm-4.7-flash, glm-4.6v-flash (sering sibuk); model lain berbayar",
    },
    Free {
        name: "gemini", kind: Kind::Gemini, env: &["GEMINI_API_KEY", "GOOGLE_API_KEY"], keyless: false,
        label: "Google AI Studio (Gemini)", base: "https://generativelanguage.googleapis.com/v1beta", list: None, check: None, public_list: false,
        key_url: "https://aistudio.google.com/apikey", key_hint: "AIza",
        models: &["gemini-3.5-flash-lite", "gemini-3.8-flash", "gemini-2.5-flash"],
        only_free: false, unlisted: false, note: "batas harian kecil (Flash sekitar 20 per hari); data tier gratis dipakai melatih model Google",
    },
    Free {
        name: "kilo", kind: Kind::OpenAi, env: &["KILO_API_KEY"], keyless: true,
        label: "Kilo Gateway (tanpa akun)", base: "https://ai-gateway.kilo.ai/api/v1", list: None,
        check: Some("https://api.kilo.ai/api/profile"), public_list: true,
        key_url: "https://app.kilo.ai (opsional; tanpa kunci pun jalan)", key_hint: "",
        models: &["nvidia/nemotron-3.5-super-vl:free", "nvidia/nemotron-3-ultra-550b-a55b:free", "nvidia/nemotron-3.5-lightning:free", "kilo-auto/free"],
        only_free: true, unlisted: false, note: "model :free tanpa akun, 200 permintaan per jam per IP; sebagian melatih dari prompt",
    },
    // Ditambahkan 2026-12-08 (usul pengguna; kunci asli Singapura): /models 107 ID tanpa metadata (gambar, suara, embedding ikut ->
    // `chat_ids`); tool call lulus qwen3.8-flash/-max/-27b, qwen4-max, kimi-k3, glm-5.3, deepseek-v4.1-flash; llmy -p read+edit lulus 5 model.
    // Kunci terikat region (401 di region lain); alamat Singapura per workspace `https://<ws>.ap-southeast-1.maas.aliyuncs.com/compatible-mode/v1`
    // (dok. baru), `dashscope-intl` (lama) tetap menerima kunci yang sama -> `ALIBABA_BASE_URL`/`DASHSCOPE_BASE_URL` (hanya *.aliyuncs.com).
    // Kuota gratis (dok. new-free-quota 2026-12-07): hanya Singapura, per model (umumnya 1 juta token), 90 hari, lalu otomatis ditagih
    // kecuali "Free Quota Only"; qwen-flash/qwen-plus/qwen3.7-flash dll. tidak lagi diberi kuota untuk pengguna baru.
    Free {
        name: "alibaba", kind: Kind::OpenAi, env: &["ALIBABA_API_KEY", "DASHSCOPE_API_KEY"], keyless: false,
        label: "Alibaba Model Studio", base: "https://dashscope-intl.aliyuncs.com/compatible-mode/v1", list: None, check: None,
        public_list: false,
        key_url: "https://modelstudio.console.alibabacloud.com (region Singapura → API Key)", key_hint: "sk-",
        models: &["qwen3.8-flash", "qwen3.8-max", "kimi-k3"],
        only_free: false, unlisted: false,
        note: "gratis ±1 jt token/model 90 hari, lalu DITAGIH kecuali Free Quota Only",
    },
    // Ditambahkan 2026-12-11 (usul pengguna; kunci asli `kn-`): gateway Indonesia, OpenAI `/v1` (juga Anthropic `/v1/messages`), Rupiah/QRIS.
    // `/v1/models` publik dengan `endpoints` dan `tool_call` per model (gambar/suara/video disaring `ids`); kunci diperiksa lewat
    // `/v1/account/quota` (401 tanpa/kunci salah). Model `:free`: 50 per hari, 5 per menit (`/api/public/pricing` free_tier; top-up
    // Rp10.000 -> 1.000/hari). Probe tool call: nemotron-3-5-super-vl :free 2 dtk (2026-12-27), nemotron-3-5-lightning :free 6 dtk, solar-mini-4-5 :free
    // 2 dtk lulus; glm-4-7-flash :free tanpa balasan 120 dtk; laguna-xs-2-1 :free tidak memanggil tool.
    Free {
        name: "kenari", kind: Kind::OpenAi, env: &["KENARI_API_KEY"], keyless: false,
        label: "kenari.id (Indonesia)", base: "https://kenari.id/v1", list: None,
        check: Some("https://kenari.id/v1/account/quota"), public_list: true,
        key_url: "https://kenari.id/login (API Keys → Buat API Key)", key_hint: "kn-",
        models: &["nemotron-3-5-super-vl:free", "nemotron-3-ultra-550b-a55b:free", "nemotron-3-5-lightning:free", "solar-mini-4-5:free"],
        only_free: false, unlisted: false,
        note: "model :free 50 permintaan/hari, 5/menit; model lain berbayar Rupiah (QRIS, langganan)",
    },
    // Ditambahkan 2026-12-11 (usul pengguna; kunci asli `sk-`): Mnemonic Router, reseller pihak ketiga (DeepSeek V4.1 Flash dan 9 model
    // lain), OpenAI `/v1`; `/v1/models` butuh kunci (401 kunci salah) dan tanpa metadata. Kunci gratis 1 jam (7 model, 50 RPM, maks. 2 IP),
    // berbayar mulai Rp5.000 lewat bot Telegram (QRIS). Probe tool call: semua 8 model lulus (1,5-23 dtk); mimo-v2.6-flash menulis path
    // server router (`/home/mnemonic/.../9router/app/a.txt`): permintaan diteruskan lewat server pengelola.
    Free {
        name: "mnemonic", kind: Kind::OpenAi, env: &["MNEMONIC_API_KEY"], keyless: false,
        label: "Mnemonic Router (reseller)", base: "https://api.mnemonic.my.id/v1", list: None, check: None, public_list: false,
        key_url: "https://mnemonic.my.id (Get Free Key, atau bot Telegram untuk kunci berbayar)", key_hint: "sk-",
        models: &["deepseek-v4.1-flash-1017", "agnes-3.0-flash", "sensenova-6.8-flash"],
        only_free: false, unlisted: false,
        note: "kunci gratis berlaku 1 jam; berbayar mulai Rp5.000; prompt lewat server pihak ketiga",
    },
    Free {
        name: "deepseek", kind: Kind::OpenAi, env: &["DEEPSEEK_API_KEY"], keyless: false,
        label: "DeepSeek (berbayar)", base: "https://api.deepseek.com", list: None, check: None, public_list: false,
        key_url: "https://platform.deepseek.com/api_keys", key_hint: "sk-",
        models: &["deepseek-flash", "deepseek-v4-pro"],
        only_free: false, unlisted: false, note: "BERBAYAR, tanpa tier gratis: isi saldo dulu; deepseek-flash murah, separuh harga di luar jam sibuk",
    },
];

pub fn find(name: &str) -> Option<&'static Free> {
    FREE.iter().find(|f| f.name == name)
}

// ---- tampilan ----

/// Sumber tombol: terminal langsung (`llmy setup`), atau antrean event UI (`/setup` di chat), karena di
/// sana thread UI yang membaca terminal.
/// `None` = tunggu sampai ada event; `Some(t)` = paling lama `t`, lalu `Ok(None)`.
pub type Keys<'a> = Box<dyn FnMut(Option<Duration>) -> Result<Option<Event>, String> + 'a>;

struct Screen<'a> {
    out: std::io::Stderr,
    drawn: usize,
    keys: Keys<'a>,
}

impl Screen<'_> {
    fn width() -> usize {
        // `s` bisa melaporkan 0x0 di awal; lihat `ui::size`.
        crate::ui::size(terminal::size().unwrap_or((0, 0))).0.min(200)
    }

    /// Gambar ulang area yang sama: naik ke baris pertama, hapus, cetak.
    fn draw(&mut self, lines: &[(&str, String)]) {
        let w = Self::width() - 1;
        let mut s = String::new();
        if self.drawn > 0 {
            s += &format!("\r\x1b[{}A", self.drawn);
        }
        s += "\r\x1b[J";
        for (style, l) in lines {
            let t: String = sanitize(l).replace('\n', " ").chars().take(w).collect();
            s += &format!("{style}{t}{RST}\r\n");
        }
        self.drawn = lines.len();
        let _ = self.out.write_all(s.as_bytes());
        let _ = self.out.flush();
    }

    /// Biarkan isi terakhir tetap di layar.
    fn keep(&mut self) {
        self.drawn = 0;
    }
}

enum Key {
    Char(char),
    Paste(String),
    Back,
    Up,
    Down,
    PageUp,
    PageDown,
    Enter,
    Esc,
    Redraw,
}

impl Screen<'_> {
    fn key(&mut self) -> Result<Key, String> {
        loop {
            if let Some(e) = (self.keys)(None)?
                && let Some(k) = to_key(e)
            {
                return k;
            }
        }
    }

    /// Satu tombol bila ada dalam `t`; dipakai saat pekerjaan panjang berjalan (Esc membatalkan).
    fn poll(&mut self, t: Duration) -> Result<Option<Key>, String> {
        match (self.keys)(Some(t))? {
            Some(e) => to_key(e).transpose(),
            None => Ok(None),
        }
    }
}

fn to_key(e: Event) -> Option<Result<Key, String>> {
    Some(Ok(match e {
        Event::Key(k) if k.kind != KeyEventKind::Release => {
            let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
            match k.code {
                KeyCode::Char('c') | KeyCode::Char('d') if ctrl => return Some(Err("dibatalkan".into())),
                KeyCode::Char('u') if ctrl => Key::Paste("\u{15}".into()),
                KeyCode::Char(c) if !ctrl => Key::Char(c),
                KeyCode::Backspace => Key::Back,
                KeyCode::Up => Key::Up,
                KeyCode::Down => Key::Down,
                KeyCode::PageUp => Key::PageUp,
                KeyCode::PageDown => Key::PageDown,
                KeyCode::Enter => Key::Enter,
                KeyCode::Esc => Key::Esc,
                _ => return None,
            }
        }
        Event::Paste(s) => Key::Paste(s),
        Event::Resize(..) => Key::Redraw,
        _ => return None,
    }))
}

pub struct Item {
    pub label: String,
    pub note: String,
}

/// Pilih satu dari daftar. `filter`: ketikan menyaring daftar. None = Esc.
fn pick(scr: &mut Screen, title: &str, help: &str, items: &[Item], filter: bool) -> Result<Option<usize>, String> {
    pick_at(scr, title, help, items, filter, 0)
}

/// `pick` dengan kursor awal di `start` (kembali dari submenu ke item yang tadi dipilih).
fn pick_at(scr: &mut Screen, title: &str, help: &str, items: &[Item], filter: bool, start: usize) -> Result<Option<usize>, String> {
    let (mut sel, mut top, mut q) = (start.min(items.len().saturating_sub(1)), 0usize, String::new());
    loop {
        let shown: Vec<usize> = (0..items.len())
            .filter(|&i| q.is_empty() || items[i].label.to_lowercase().contains(&q.to_lowercase()))
            .collect();
        sel = sel.min(shown.len().saturating_sub(1));
        if sel < top {
            top = sel;
        }
        if sel >= top + WINDOW {
            top = sel + 1 - WINDOW;
        }
        let mut lines: Vec<(&str, String)> = vec![(BOLD, title.to_string())];
        if filter {
            lines.push((CYAN, format!("  cari: {q}▏")));
        }
        for (n, &i) in shown.iter().enumerate().skip(top).take(WINDOW) {
            let it = &items[i];
            let mark = if n == sel { "›" } else { " " };
            let num = match (filter, n < 9) {
                (false, true) => format!("{}. ", n + 1),
                (false, false) => "   ".into(),
                (true, _) => String::new(),
            };
            let note = if it.note.is_empty() { String::new() } else { format!("  {}", it.note) };
            lines.push((if n == sel { BOLD } else { "" }, format!("{mark} {num}{}{note}", it.label)));
        }
        if shown.is_empty() {
            lines.push((DIM, "  (tidak ada yang cocok)".into()));
        } else if shown.len() > WINDOW {
            lines.push((DIM, format!("  {}–{} dari {}", top + 1, (top + WINDOW).min(shown.len()), shown.len())));
        }
        lines.push((DIM, help.to_string()));
        scr.draw(&lines);
        match scr.key()? {
            Key::Up => sel = sel.saturating_sub(1),
            Key::Down => sel = (sel + 1).min(shown.len().saturating_sub(1)),
            Key::PageUp => sel = sel.saturating_sub(WINDOW),
            Key::PageDown => sel = (sel + WINDOW).min(shown.len().saturating_sub(1)),
            Key::Enter if !shown.is_empty() => return Ok(Some(shown[sel])),
            Key::Esc => return Ok(None),
            Key::Char(c @ '1'..='9') if !filter => {
                let n = c as usize - '1' as usize;
                if n < shown.len() {
                    return Ok(Some(shown[n]));
                }
            }
            Key::Char(c) if filter => {
                q.push(c);
                sel = 0;
            }
            Key::Back if filter => {
                q.pop();
                sel = 0;
            }
            Key::Paste(s) if filter && s != "\u{15}" => {
                q += s.trim();
                sel = 0;
            }
            _ => {}
        }
    }
}

/// Satu baris masukan. `secret`: tampil sebagai titik. None = Esc.
fn input(scr: &mut Screen, head: &[(&str, String)], prompt: &str, secret: bool) -> Result<Option<String>, String> {
    let mut buf = String::new();
    loop {
        let shown = if secret { "•".repeat(buf.chars().count().min(40)) } else { buf.clone() };
        let mut lines = head.to_vec();
        lines.push(("", format!("{prompt}{shown}▏")));
        lines.push((DIM, "Enter simpan · Esc kembali · Ctrl+U hapus".into()));
        scr.draw(&lines);
        match scr.key()? {
            Key::Enter => return Ok(Some(buf.trim().to_string())),
            Key::Esc => return Ok(None),
            Key::Back => {
                buf.pop();
            }
            Key::Paste(s) if s == "\u{15}" => buf.clear(),
            Key::Paste(s) => buf += s.trim(),
            Key::Char(c) => buf.push(c),
            _ => {}
        }
    }
}

/// Masukan kunci API: dirapikan (`api::tidy_key`); yang tersalin dalam bentuk tersamar ditolak dan ditanya lagi. Bukan untuk password.
fn key_input(scr: &mut Screen, head: &[(&str, String)], prompt: &str) -> Result<Option<String>, String> {
    let mut lines = head.to_vec();
    loop {
        let Some(k) = input(scr, &lines, prompt, true)? else { return Ok(None) };
        let k = api::tidy_key(&k);
        let Some(e) = api::bad_key(&k) else { return Ok(Some(k)) };
        lines.truncate(head.len());
        lines.push((BOLD, format!("  ✗ {e}")));
    }
}

// ---- jaringan ----

fn get(url: &str, key: &str, kind: Kind, cancel: &Cancel) -> Result<serde_json::Value, http::Fail> {
    let (root, path) = match url.find("://").and_then(|i| url[i + 3..].find('/').map(|j| i + 3 + j)) {
        Some(i) => (&url[..i], url[i..].to_string()),
        None => (url, "/".to_string()),
    };
    let mut headers = vec![("Accept", "application/json".to_string())];
    match kind {
        _ if key.is_empty() => {}
        Kind::Gemini => headers.push(("x-goog-api-key", key.to_string())),
        _ => headers.push(("Authorization", format!("Bearer {key}"))),
    }
    let mut raw = String::new();
    http::request(&Req { base: root, method: "GET", path: &path, headers: &headers, body: "" }, cancel, &mut |l| {
        raw.push_str(l);
        Ok(())
    })?;
    serde_json::from_str(&raw).map_err(|e| http::Fail::from(format!("balasan bukan JSON: {e}")))
}

/// ID model yang bisa dipakai agent. Bentuk OpenAI `data[].id`; Cohere `models[].name`;
/// Cloudflare `result[].name`. Model yang menyatakan tidak mendukung tool dibuang.
pub fn ids(v: &serde_json::Value) -> Vec<String> {
    let list = v["data"].as_array().or(v["models"].as_array()).or(v["result"].as_array()).cloned().unwrap_or_default();
    let mut out: Vec<String> = list
        .iter()
        .filter(|m| {
            let no_tools = m["supported_parameters"].as_array().is_some_and(|p| !p.iter().any(|x| x == "tools"))
                || m["capabilities"]["function_calling"] == false
                || m["tools_calling"] == false
                || m["is_deprecated"] == true
                // kenari.id: `tool_call` per model; `endpoints` membedakan chat dari gambar/suara/video.
                || m["tool_call"] == false
                || m["endpoints"].as_array().is_some_and(|e| !e.iter().any(|x| x == "chat"))
                // Cloudflare: sifat model di `properties`; tanpa function_calling tidak bisa tool call,
                // dan require_workers_paid tidak jalan di akun gratis.
                || m["properties"].as_array().is_some_and(|p| !cf_prop(p, "function_calling") || cf_prop(p, "require_workers_paid"))
                // Gemini: model embedding dan sejenisnya tidak bisa chat.
                || m["supportedGenerationMethods"].as_array().is_some_and(|p| !p.iter().any(|x| x == "generateContent"));
            !no_tools
        })
        // Cloudflare: `id` berupa UUID, nama model (`@cf/...`) di `name`.
        .filter_map(|m| m["id"].as_str().filter(|i| !is_uuid(i)).or(m["name"].as_str()).map(|s| s.strip_prefix("models/").unwrap_or(s).to_string()))
        .collect();
    out.sort();
    out.dedup();
    out
}

fn cf_prop(props: &[serde_json::Value], id: &str) -> bool {
    props.iter().any(|p| p["property_id"] == id && (p["value"] == "true" || p["value"] == true))
}

fn is_uuid(s: &str) -> bool {
    s.len() == 36 && s.char_indices().all(|(i, c)| if [8, 13, 18, 23].contains(&i) { c == '-' } else { c.is_ascii_hexdigit() })
}

/// Periksa kunci (bila ada alamatnya) lalu ambil daftar model.
fn models(f: &Free, base: &str, account: &str, key: &str, cancel: &Cancel) -> Result<Vec<String>, http::Fail> {
    let test = std::env::var("LLMY_SETUP_BASE").is_ok();
    if let Some(c) = f.check.filter(|_| !test && !key.is_empty()) {
        get(c, key, f.kind, cancel)?;
    }
    let url = match f.list.filter(|_| !test) {
        Some(l) => l.replace("{account}", account),
        None if f.kind == Kind::Gemini => format!("{base}/models?pageSize=1000"),
        None => format!("{base}/models"),
    };
    match get(&url, key, f.kind, cancel) {
        Ok(v) => Ok(chat_ids(f, ids(&v))),
        // Gemini membalas kunci salah dengan 400, bukan 401.
        Err(mut e) if e.status == 400 && (e.msg.contains("API_KEY_INVALID") || e.msg.contains("API key not valid")) => {
            e.status = 401;
            Err(e)
        }
        Err(e) => Err(e),
    }
}

/// Keterangan model saran di menu; yang tidak bisa dipanggil semua akun diberi tahu, bukan dibuang.
fn star(m: &str) -> &'static str {
    if m.contains("nemotron-3-ultra") { "pilihan; di sebagian akun 404" } else { "★ disarankan" }
}

/// Urutan tampil: yang disarankan dan tersedia dulu, lalu sisanya.
pub fn order(f: &Free, fetched: &[String]) -> Vec<Item> {
    let ok = |m: &str| !f.only_free || m.ends_with(":free") || m.ends_with("/free");
    let mut v: Vec<Item> = vec![];
    let have = |m: &str| fetched.is_empty() || f.unlisted || fetched.iter().any(|x| x == m);
    for m in f.models.iter().filter(|m| have(m)) {
        v.push(Item { label: m.to_string(), note: if f.unlisted { "★ gratis" } else { star(m) }.into() });
    }
    for m in fetched.iter().filter(|m| ok(m) && !f.models.contains(&m.as_str())) {
        let note = if f.unlisted {
            "berbayar"
        } else if !f.only_free && m.ends_with(":free") {
            "gratis"
        } else {
            ""
        };
        v.push(Item { label: m.clone(), note: note.into() });
    }
    v
}

fn base_of(f: &Free, account: &str) -> String {
    if let Ok(b) = std::env::var("LLMY_SETUP_BASE") {
        // Untuk uji: semua provider diarahkan ke server tiruan.
        return b.trim_end_matches('/').to_string();
    }
    if f.name == "alibaba" && let Some(b) = alibaba_base() {
        return b;
    }
    f.base.replace("{account}", account)
}

/// Alamat Alibaba dari env (`ALIBABA_BASE_URL`, `DASHSCOPE_BASE_URL`): alamat workspace atau region lain, karena kunci terikat region.
/// Hanya https ke `*.aliyuncs.com`, agar kunci tidak terkirim ke tempat lain.
pub fn alibaba_base() -> Option<String> {
    ["ALIBABA_BASE_URL", "DASHSCOPE_BASE_URL"].iter().filter_map(|k| crate::provider::env(k)).map(|u| u.trim().trim_end_matches('/').to_string()).find(|u| {
        let host = u.strip_prefix("https://").map(|r| r.split(['/', ':']).next().unwrap_or(""));
        host.is_some_and(|h| h.ends_with(".aliyuncs.com") && h.len() > ".aliyuncs.com".len())
    })
}

/// Alibaba `/models` tanpa metadata: model gambar, suara, terjemahan langsung, dan embedding dibuang menurut namanya.
fn chat_ids(f: &Free, ids: Vec<String>) -> Vec<String> {
    if f.name != "alibaba" {
        return ids;
    }
    const NOT_CHAT: [&str; 12] = ["embedding", "tts", "asr", "realtime", "livetranslate", "image", "wan2", "tingwu", "-mt-", "ocr", "s2s", "audio"];
    ids.into_iter().filter(|m| !NOT_CHAT.iter().any(|w| m.contains(w))).collect()
}

pub fn valid_account(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

// ---- alur ----

/// Satu provider. None = kembali ke daftar provider.
fn provider(scr: &mut Screen, f: &Free, how: Use) -> Result<Option<Done>, String> {
    let cfg = Config::load_strict()?;
    let old = cfg.providers.get(f.name).cloned();
    let mut head: Vec<(&str, String)> = vec![
        (BOLD, f.label.to_string()),
        ("", format!("  Buat kunci di: {}", f.key_url)),
        (DIM, format!("  {}", f.note)),
    ];
    let mut account = String::new();
    if f.base.contains("{account}") {
        let had = old.as_ref().and_then(|p| p.url.as_deref()).and_then(|u| u.split("/accounts/").nth(1)).and_then(|r| r.split('/').next()).unwrap_or("").to_string();
        loop {
            let prompt = if had.is_empty() { "Account ID: ".to_string() } else { format!("Account ID (Enter = {had}): ") };
            let mut h = head.clone();
            h.push((DIM, "  Account ID: di dashboard tekan Ctrl/Cmd+K lalu \"Copy account ID\", atau Workers & Pages → Account Details.".into()));
            let Some(a) = input(scr, &h, &prompt, false)? else { return Ok(None) };
            let a = if a.is_empty() { had.clone() } else { a };
            if valid_account(&a) {
                account = a;
                break;
            }
            head.push((RED, "  Account ID berupa 32 karakter heksadesimal.".into()));
        }
        head.retain(|(s, _)| *s != RED);
    }
    let base = base_of(f, &account);
    let cancel = Cancel::default();
    let fetched = loop {
        let keep = old.as_ref().and_then(|p| p.key.clone());
        let from_env = f.env.iter().find(|e| crate::provider::env(e).is_some());
        let prompt = match (&keep, from_env) {
            (Some(k), _) => format!("Kunci API (Enter = pakai {}): ", api::mask(k)),
            (None, Some(e)) => format!("Kunci API (Enter = pakai env {e}): "),
            (None, None) if f.keyless => "Kunci API (Enter = tanpa kunci): ".into(),
            (None, None) if f.key_hint.is_empty() => "Kunci API: ".into(),
            (None, None) => format!("Kunci API ({}...): ", f.key_hint),
        };
        let Some(k) = key_input(scr, &head, &prompt)? else { return Ok(None) };
        let key = match (k.is_empty(), keep, from_env) {
            (false, _, _) => k,
            (true, Some(k), _) => k,
            (true, None, Some(e)) => crate::provider::env(e).unwrap_or_default(),
            (true, None, None) if f.keyless => String::new(),
            (true, None, None) => continue,
        };
        let mut h = head.clone();
        h.push((DIM, "  Memeriksa kunci dan mengambil daftar model…".into()));
        scr.draw(&h);
        match models(f, &base, &account, &key, &cancel) {
            Ok(m) => break (key, m),
            Err(e) if matches!(e.status, 401 | 403) => {
                head.retain(|(s, _)| *s != RED);
                head.push((RED, format!("  Kunci ditolak ({}). Periksa lalu ulangi.", e.status)));
            }
            // Daftar model tidak tersedia, tetapi kuncinya belum tentu salah: lanjut dengan yang disarankan.
            Err(e) => {
                head.retain(|(s, _)| *s != RED);
                head.push((RED, format!("  Daftar model tidak terambil: {}", e.msg.chars().take(120).collect::<String>())));
                break (key, vec![]);
            }
        }
    };
    let (key, list) = fetched;
    let mut items = order(f, &list);
    items.push(Item { label: "Ketik nama model lain…".into(), note: String::new() });
    let title = if list.is_empty() {
        format!("{} · pilih model (daftar saran llmy; kunci belum diperiksa)", f.label)
    } else if key.is_empty() {
        format!("{} · {} model · tanpa kunci", f.label, items.len() - 1)
    } else if f.public_list && f.check.is_none() {
        format!("{} · {} model · kunci baru diperiksa saat dipakai", f.label, items.len() - 1)
    } else {
        format!("{} · kunci diterima · {} model", f.label, items.len() - 1)
    };
    let model = loop {
        let Some(i) = pick(scr, &title, "ketik untuk menyaring · ↑↓ pilih · Enter lanjut · Esc kembali", &items, true)? else {
            return Ok(None);
        };
        if i + 1 < items.len() {
            break items[i].label.clone();
        }
        if let Some(m) = input(scr, &[(BOLD, title.clone())], "Nama model: ", false)?.filter(|m| !m.is_empty()) {
            break m;
        }
    };
    // Kunci dari env tidak disalin ke api.json: llmy membacanya lagi dari env.
    let from_env = !key.is_empty() && f.env.iter().any(|e| crate::provider::env(e).as_deref() == Some(key.as_str()));
    let key = (!key.is_empty() && !from_env).then_some(key);
    finish(scr, how, f.name, f.label, Profile { protocol: f.kind, url: Some(base), key, model: Some(model) })
}

/// Tanya "jadikan bawaan?" (kecuali pertama kali: langsung bawaan), simpan profil, dan pesan penutup.
fn finish(scr: &mut Screen, how: Use, name: &str, label: &str, p: Profile) -> Result<Option<Done>, String> {
    let model = p.model.clone().unwrap_or_default();
    let spec = format!("{name}/{model}");
    let d = if how == Use::First {
        0
    } else {
        let later = format!("pakai dengan `llmy -m {spec}`");
        let no = if how == Use::Chat { format!("dipakai di sesi ini saja; lain kali {later}") } else { later };
        let yes = [Item { label: "Ya".into(), note: format!("`llmy` langsung memakai {spec}") }, Item { label: "Tidak".into(), note: no }];
        let Some(d) = pick(scr, "Jadikan provider bawaan?", "1/2 atau ↑↓ · Enter · Esc kembali", &yes, false)? else {
            return Ok(None);
        };
        d
    };
    let mut cfg = Config::load_strict()?;
    cfg.providers.insert(name.into(), p);
    if d == 0 {
        cfg.default = Some(name.into());
    }
    cfg.save()?;
    scr.draw(&[(GREEN, format!("✓ {label} tersimpan: model {model}"))]);
    scr.keep();
    let file = api::file().map(|p| p.display().to_string()).unwrap_or_default();
    let msg = match how {
        Use::Chat | Use::First => format!("  Disimpan di {file} (hanya terbaca pemiliknya)."),
        _ => {
            let run = if d == 0 { "llmy".to_string() } else { format!("llmy -m {spec}") };
            format!("  Jalankan: {run}\n  Disimpan di {file} (hanya terbaca pemiliknya).")
        }
    };
    Ok(Some(Done { msg, profile: Some((name.to_string(), model)) }))
}

/// Alamat server sendiri: Ollama (`/api/tags`) dulu, lalu protokol OpenAI (`/v1/models`, juga `/models`).
/// Ok((protokol, alamat profil, model)). Kunci ditolak langsung dilaporkan, tanpa mencoba protokol lain.
fn probe(url: &str, key: &str, cancel: &Cancel) -> Result<(Kind, String, Vec<String>), http::Fail> {
    let mut last = None;
    let v1 = url.ends_with("/v1");
    if !v1 {
        match get(&format!("{url}/api/tags"), key, Kind::Ollama, cancel) {
            Ok(v) if v["models"].is_array() => return Ok((Kind::Ollama, url.to_string(), ids(&v))),
            Ok(_) => {}
            Err(e) if matches!(e.status, 401 | 403) => return Err(e),
            Err(e) => last = Some(e),
        }
    }
    let bases = if v1 { vec![url.to_string()] } else { vec![format!("{url}/v1"), url.to_string()] };
    for b in bases {
        match get(&format!("{b}/models"), key, Kind::OpenAi, cancel) {
            Ok(v) if v["data"].is_array() => return Ok((Kind::OpenAi, b, ids(&v))),
            Ok(_) => {}
            Err(e) if matches!(e.status, 401 | 403) => return Err(e),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| http::Fail::from("bukan server Ollama atau API kompatibel OpenAI".to_string())))
}

/// Server sendiri: Ollama di komputer lain atau domain, Ollama Cloud, atau API kompatibel OpenAI (vLLM, LM Studio,
/// llama.cpp). Protokol dikenali dari daftar modelnya; kunci hanya ditanya untuk https (lewat http tidak dikirim).
fn server(scr: &mut Screen, how: Use) -> Result<Option<Done>, String> {
    let mut head: Vec<(&str, String)> = vec![
        (BOLD, "Server sendiri (URL)".to_string()),
        ("", "  Ollama di komputer lain atau domain, Ollama Cloud, atau API kompatibel OpenAI (vLLM, LM Studio, llama.cpp).".into()),
        (DIM, "  Contoh: 192.168.1.10:11434 · https://ollama.domainanda.com · https://ollama.com · http://host:8000/v1".into()),
        (DIM, "  Kunci API hanya ditanya dan dikirim lewat https.".into()),
    ];
    let cancel = Cancel::default();
    let (kind, base, key, list) = loop {
        let Some(u) = input(scr, &head, "Alamat: ", false)? else { return Ok(None) };
        head.retain(|(s, _)| *s != RED);
        let u = u.trim().trim_end_matches('/');
        if u.is_empty() {
            continue;
        }
        let url = if u.contains("://") { u.to_string() } else { format!("http://{u}") };
        if !(url.starts_with("http://") || url.starts_with("https://")) || !http::valid_base(&url) {
            head.push((RED, format!("  Alamat tidak valid: {url}")));
            continue;
        }
        let key = if http::is_tls(&url) {
            let Some(k) = key_input(scr, &head, "Kunci API (Enter = tanpa kunci): ")? else { return Ok(None) };
            k
        } else {
            String::new()
        };
        let mut h = head.clone();
        h.push((DIM, format!("  Menghubungi {url}…")));
        scr.draw(&h);
        match probe(&url, &key, &cancel) {
            Ok((k, b, m)) => break (k, b, key, m),
            Err(e) if matches!(e.status, 401 | 403) => head.push((RED, format!("  Kunci ditolak ({}) oleh {url}.", e.status))),
            Err(e) => head.push((RED, format!("  Tidak tersambung ke {url}: {}", e.msg.chars().take(120).collect::<String>()))),
        }
    };
    let proto = if kind == Kind::Ollama { "Ollama" } else { "API kompatibel OpenAI" };
    let title = format!("{proto} di {base} · {} model", list.len());
    let mut items: Vec<Item> = list.iter().map(|m| Item { label: m.clone(), note: String::new() }).collect();
    items.push(Item { label: "Ketik nama model lain…".into(), note: String::new() });
    let model = loop {
        let Some(i) = pick(scr, &title, "ketik untuk menyaring · ↑↓ pilih · Enter lanjut · Esc kembali", &items, true)? else {
            return Ok(None);
        };
        if i + 1 < items.len() {
            break items[i].label.clone();
        }
        if let Some(m) = input(scr, &[(BOLD, title.clone())], "Nama model: ", false)?.filter(|m| !m.is_empty()) {
            break m;
        }
    };
    let mut h: Vec<(&str, String)> = vec![(BOLD, title.clone()), (DIM, format!("  Model {model}; dipakai dengan `llmy -m <profil>/{model}`."))];
    let name = loop {
        let Some(n) = input(scr, &h, "Nama profil (Enter = server): ", false)? else { return Ok(None) };
        let n = if n.is_empty() { "server".to_string() } else { n };
        if api::valid_name(&n) && !api::is_builtin(&n) && find(&n).is_none() {
            break n;
        }
        h.retain(|(s, _)| *s != RED);
        h.push((RED, format!("  \"{n}\" tidak bisa dipakai: huruf, angka, - _ . saja, dan bukan nama provider bawaan.")));
    };
    let label = format!("Profil {name} ({base})");
    finish(scr, how, &name, &label, Profile { protocol: kind, url: Some(base), key: (!key.is_empty()).then_some(key), model: Some(model) })
}

// ---- kunci tool internet ----

pub struct WebKey {
    /// Nama env, juga kunci di bagian `web` api.json.
    pub var: &'static str,
    pub label: &'static str,
    pub note: &'static str,
    pub url: &'static str,
    /// Isian lanjutan sesudah kunci: (nama env, pertanyaan).
    pub then: Option<(&'static str, &'static str)>,
    /// Disembunyikan saat diketik dan ditampilkan tersamar; alamat (SearXNG) tidak.
    pub secret: bool,
}

// Paket gratis diperiksa di dokumentasi resmi 2026-12-01 (Tavily dan Firecrawl 1.000 kredit/bulan,
// Exa dan Linkup kredit bulanan); angkanya sering berubah, jadi tidak ditulis di layar.
pub const WEB: [WebKey; 11] = [
    WebKey { var: "SEARXNG_URL", label: "SearXNG (tanpa kunci)", note: "pencarian web umum; llmy bisa memasangnya (tanpa admin)", url: "https://docs.searxng.org", then: None, secret: false },
    WebKey { var: "TAVILY_API_KEY", label: "Tavily", note: "pencarian web + jawaban singkat · ada paket gratis bulanan", url: "https://app.tavily.com", then: None, secret: true },
    WebKey { var: "EXA_API_KEY", label: "Exa", note: "pencarian web menurut makna · ada kredit gratis", url: "https://dashboard.exa.ai", then: None, secret: true },
    WebKey { var: "LINKUP_API_KEY", label: "Linkup", note: "pencarian web dengan sumber · ada kredit gratis bulanan", url: "https://app.linkup.so", then: None, secret: true },
    WebKey { var: "FIRECRAWL_API_KEY", label: "Firecrawl", note: "ambil isi halaman dan situs · ada paket gratis bulanan", url: "https://www.firecrawl.dev", then: None, secret: true },
    WebKey { var: "WOS_API_KEY", label: "Web of Science", note: "cek terindeks WoS (Clarivate Starter API) · paket gratis 50 permintaan/hari", url: "https://developer.clarivate.com/apis/wos-starter", then: None, secret: true },
    WebKey { var: "SCOPUS_API_KEY", label: "Scopus (Elsevier)", note: "cari artikel jurnal terindeks Scopus", url: "https://dev.elsevier.com", then: None, secret: true },
    WebKey { var: "BRIGHTDATA_API_KEY", label: "Bright Data", note: "ambil halaman yang memblokir bot (Web Unlocker) · berbayar", url: "https://brightdata.com", then: Some(("BRIGHTDATA_ZONE", "Nama zone Web Unlocker")), secret: true },
    WebKey { var: "GITHUB_TOKEN", label: "GitHub token", note: "opsional: menaikkan batas permintaan tool github", url: "https://github.com/settings/tokens", then: None, secret: true },
    // Tanpa kunci, anggaran harian OpenAlex dibagi per IP dan cepat habis (E16); kunci gratis punya anggaran sendiri.
    // Bukan tool untuk model: proxy (--proxy ur, /proxy). Kunci `urn_` dibuat di pengaturan akun ur.io.
    WebKey { var: "UR_API_KEY", label: "URnetwork", note: "proxy HTTPS ±100 negara (--proxy ur, /proxy) · gratis 30 GiB/hari", url: "https://ur.io/app/account/settings", then: None, secret: true },
    WebKey { var: "OPENALEX_API_KEY", label: "OpenAlex", note: "opsional, gratis: kuota sendiri untuk mencari rujukan ilmiah", url: "https://help.openalex.org/api/authentication/", then: None, secret: true },
];

/// Daftar kunci tool internet. true = ada yang disimpan.
fn web(scr: &mut Screen, how: Use) -> Result<bool, String> {
    let (mut saved, mut flash) = (false, None::<String>);
    loop {
        let cfg = Config::load_strict()?;
        let items: Vec<Item> = WEB
            .iter()
            .map(|w| {
                let state = match (crate::provider::env(w.var), cfg.web.get(w.var)) {
                    (Some(_), _) => "[dari env] ".to_string(),
                    (None, Some(k)) if !w.secret => format!("[{k}] "),
                    (None, Some(k)) => format!("[tersimpan: {}] ", api::mask(k)),
                    _ => String::new(),
                };
                Item { label: format!("{:<20}", w.label), note: format!("{state}{}", w.note) }
            })
            .collect();
        let title = flash.take().unwrap_or_else(|| "Kunci tool internet (pencarian web dan scrape)".into());
        let help = match how {
            Use::Chat => "↑↓ atau 1-9 pilih · Enter lanjut · Esc kembali · berlaku saat llmy dijalankan lagi",
            _ => "↑↓ atau 1-9 pilih · Enter lanjut · Esc kembali",
        };
        let Some(i) = pick(scr, &title, help, &items, false)? else {
            return Ok(saved);
        };
        let w = &WEB[i];
        let r = if w.var == "SEARXNG_URL" { searxng(scr)? } else { enter_key(scr, w)? };
        if let Some((s, m)) = r {
            saved |= s;
            flash = Some(m);
        }
    }
}

/// Isi kunci (atau alamat) satu layanan. Some((tersimpan, pesan)) bila ada yang perlu ditampilkan.
fn enter_key(scr: &mut Screen, w: &WebKey) -> Result<Option<(bool, String)>, String> {
    let head: Vec<(&str, String)> = vec![
        (BOLD, w.label.to_string()),
        ("", format!("  Buat kunci di: {}", w.url)),
        (DIM, format!("  {}", w.note)),
    ];
    let mut cfg = Config::load_strict()?;
    let prompt = match cfg.web.get(w.var) {
        Some(k) if !w.secret => format!("{} (Enter = tetap {k}, - = hapus): ", w.var),
        Some(k) => format!("{} (Enter = tetap {}, - = hapus): ", w.var, api::mask(k)),
        None => format!("{}: ", w.var),
    };
    let k = if w.secret { key_input(scr, &head, &prompt)? } else { input(scr, &head, &prompt, false)? };
    let Some(k) = k else { return Ok(None) };
    let msg = match k.as_str() {
        "" => return Ok(None),
        "-" => {
            cfg.web.remove(w.var);
            if let Some((z, _)) = w.then {
                cfg.web.remove(z);
            }
            format!("✓ {} dihapus", w.label)
        }
        _ if w.var.ends_with("_URL") && !(k.starts_with("http://") || k.starts_with("https://")) => {
            return Ok(Some((false, format!("✗ {} harus diawali http:// atau https://", w.var))));
        }
        _ => {
            cfg.web.insert(w.var.into(), k.trim_end_matches('/').to_string());
            if let Some((z, what)) = w.then {
                let had = cfg.web.get(z).cloned().unwrap_or_default();
                let p = if had.is_empty() { format!("{what}: ") } else { format!("{what} (Enter = {had}): ") };
                if let Some(v) = input(scr, &head, &p, false)?.filter(|v| !v.is_empty()) {
                    cfg.web.insert(z.into(), v);
                }
            }
            format!("✓ {} tersimpan", w.label)
        }
    };
    cfg.save()?;
    Ok(Some((true, msg)))
}

// ---- bot Telegram ----

/// Pasang bot Telegram: token dari BotFather, lalu kode sekali pakai yang dikirim pengguna ke bot (menentukan chat
/// pemilik; orang lain yang kebetulan mengirim pesan ke bot tidak ikut terpasang).
fn telegram(scr: &mut Screen, how: Use) -> Result<Option<(bool, String)>, String> {
    use crate::tele::{Bot, CHAT, TOKEN};
    let mut cfg = Config::load_strict()?;
    let head = vec![
        (BOLD, "Bot Telegram".to_string()),
        ("", "  1. Di Telegram buka @BotFather, kirim /newbot, lalu salin token bot.".to_string()),
        (DIM, "  Laporan giliran (dengan cuplikan jawaban) dan permintaan izin dikirim ke bot; pesan dan file dari Anda diterima llmy.".to_string()),
        (DIM, "  Pakai bot sendiri untuk llmy: satu bot hanya bisa dibaca satu program (mis. bukan bot rprompt).".to_string()),
    ];
    let prompt = match cfg.web.get(TOKEN) {
        Some(k) => format!("Token (Enter = tetap {}, - = hapus): ", api::mask(k)),
        None => "Token: ".into(),
    };
    let Some(k) = key_input(scr, &head, &prompt)? else { return Ok(None) };
    let token = match k.trim() {
        "-" => {
            cfg.web.remove(TOKEN);
            cfg.web.remove(CHAT);
            cfg.save()?;
            return Ok(Some((true, "✓ Bot Telegram dihapus".into())));
        }
        "" => match cfg.web.get(TOKEN) {
            Some(t) => t.clone(),
            None => return Ok(None),
        },
        t => t.to_string(),
    };
    let bot = Bot::new(&token);
    scr.draw(&[(DIM, "Memeriksa token…".into())]);
    let name = match bot.name(&Cancel::default()) {
        Ok(n) => n,
        Err(e) => return Ok(Some((false, format!("✗ Token ditolak: {e}")))),
    };
    let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos()) ^ std::process::id();
    let code = format!("{:06}", seed.wrapping_mul(2_654_435_761) % 1_000_000);
    let (t0, secs) = (std::time::Instant::now(), 180);
    let mut stop = || {
        let left = secs - t0.elapsed().as_secs().min(secs);
        scr.draw(&[
            (BOLD, format!("Bot @{name}")),
            ("", format!("  2. Dari akun Telegram Anda, kirim kode ini ke @{name}:  {code}")),
            (DIM, format!("  Menunggu… {left} dtk · Esc batal")),
        ]);
        matches!(scr.poll(Duration::from_millis(50)), Ok(Some(Key::Esc)) | Err(_))
    };
    let chat = match crate::tele::pair(&bot, &code, secs, &mut stop) {
        Ok(Some(c)) => c,
        Ok(None) => return Ok(Some((false, "✗ Kode belum diterima; bot tidak dipasang".into()))),
        Err(e) => return Ok(Some((false, format!("✗ Telegram: {e}")))),
    };
    let hello = "✅ llmy terhubung. Laporan giliran dan permintaan izin dikirim ke sini. Kirim pesan atau file untuk memberi tugas; /stop menghentikan giliran.";
    if let Err(e) = bot.send(chat, hello, &[], &Cancel::default()) {
        return Ok(Some((false, format!("✗ Pesan uji gagal: {e}"))));
    }
    cfg.web.insert(TOKEN.into(), token);
    cfg.web.insert(CHAT.into(), chat.to_string());
    cfg.save()?;
    let when = if how == Use::Chat { "; aktif saat llmy dijalankan lagi" } else { "" };
    Ok(Some((true, format!("✓ Bot @{name} terhubung (pesan uji terkirim){when}"))))
}

// ---- SearXNG milik llmy ----

#[derive(Clone, Copy)]
enum Sx {
    Install,
    Start,
    Stop,
    Remove,
    Manual,
}

/// SearXNG: pasang otomatis (uv + Python + SearXNG, tanpa admin), kelola, atau isi alamat sendiri.
fn searxng(scr: &mut Screen) -> Result<Option<(bool, String)>, String> {
    let w = WEB.iter().find(|w| w.var == "SEARXNG_URL").expect("SEARXNG_URL di WEB");
    let Some(d) = crate::searx::dir() else { return enter_key(scr, w) };
    let mut flash = None::<String>;
    loop {
        let it = |l: &str, n: String| Item { label: format!("{l:<20}"), note: n };
        let mut menu: Vec<(Sx, Item)> = vec![];
        match crate::searx::port(&d) {
            None => menu.push((Sx::Install, it("Pasang otomatis", "disarankan: uv, Python 3.12, SearXNG; tanpa admin, ±300 MB".into()))),
            Some(p) => {
                let st = if crate::searx::alive(p) { format!("jalan di {}", crate::searx::url(p)) } else { "mati; dinyalakan otomatis saat dipakai".into() };
                menu.push((Sx::Start, it("Nyalakan", st)));
                menu.push((Sx::Stop, it("Hentikan", String::new())));
                menu.push((Sx::Install, it("Pasang ulang", "ambil SearXNG terbaru".into())));
                menu.push((Sx::Remove, it("Hapus pemasangan", format!("folder {}", d.display()))));
            }
        }
        menu.push((Sx::Manual, it("Isi alamat sendiri", "SearXNG yang sudah Anda jalankan sendiri".into())));
        let (acts, items): (Vec<Sx>, Vec<Item>) = menu.into_iter().unzip();
        let title = flash.take().unwrap_or_else(|| "SearXNG: pencarian web umum tanpa kunci".into());
        let Some(i) = pick(scr, &title, "↑↓ atau 1-9 pilih · Enter lanjut · Esc kembali", &items, false)? else { return Ok(None) };
        let cancel = Cancel::default();
        match acts[i] {
            Sx::Manual => return enter_key(scr, w),
            Sx::Stop => {
                flash = Some(if crate::searx::stop(&d) { "✓ SearXNG dihentikan".into() } else { "SearXNG tidak sedang dijalankan oleh llmy".into() })
            }
            Sx::Start => {
                scr.draw(&[(DIM, "Menyalakan SearXNG…".into())]);
                flash = Some(match crate::searx::start(&d, &cancel) {
                    Ok(p) => format!("✓ SearXNG jalan di {}", crate::searx::url(p)),
                    Err(e) => format!("✗ {e}"),
                });
            }
            Sx::Remove => {
                let yes = [Item { label: "Ya, hapus".into(), note: format!("{} beserta uv dan Python milik llmy", d.display()) }, Item { label: "Batal".into(), note: String::new() }];
                if pick(scr, "Hapus SearXNG?", "1/2 · Enter · Esc kembali", &yes, false)? == Some(0) {
                    crate::searx::forget_url(&d)?;
                    crate::searx::remove(&d)?;
                    return Ok(Some((true, "✓ SearXNG dihapus".into())));
                }
            }
            Sx::Install => {
                let yes = [
                    Item { label: "Ya, pasang".into(), note: "uv (bila belum ada), Python 3.12, SearXNG dari GitHub, paket dari PyPI".into() },
                    Item { label: "Batal".into(), note: String::new() },
                ];
                let title = format!("Pasang SearXNG di {}?", d.display());
                if pick(scr, &title, "1/2 · Enter · Esc kembali · tanpa hak admin; hanya untuk komputer ini (127.0.0.1)", &yes, false)? != Some(0) {
                    continue;
                }
                match install_progress(scr)? {
                    Ok(u) => {
                        crate::searx::save_url(&u)?;
                        return Ok(Some((true, format!("✓ SearXNG terpasang dan jalan di {u}"))));
                    }
                    Err(e) => flash = Some(format!("✗ {} (log: {})", e.chars().take(200).collect::<String>(), d.join("install.log").display())),
                }
            }
        }
    }
}

/// Pemasangan di thread lain; layar menampilkan langkah dan baris keluaran terakhir. Esc membatalkan.
fn install_progress(scr: &mut Screen) -> Result<Result<String, String>, String> {
    use crate::searx::{Prog, STEPS};
    let cancel = std::sync::Arc::new(Cancel::default());
    let (tx, rx) = std::sync::mpsc::channel();
    let c = cancel.clone();
    let h = std::thread::spawn(move || {
        let mut p = |x: Prog| {
            let _ = tx.send(x);
        };
        crate::searx::install(&mut p, &c)
    });
    let (mut step, mut line, t) = (0, String::new(), std::time::Instant::now());
    loop {
        while let Ok(x) = rx.try_recv() {
            match x {
                Prog::Step(i) => step = i,
                Prog::Line(l) => line = l,
            }
        }
        let mut lines: Vec<(&str, String)> = vec![(BOLD, format!("Memasang SearXNG… {} dtk", t.elapsed().as_secs()))];
        for (i, s) in STEPS.iter().enumerate() {
            let (st, m) = if i < step { (GREEN, "✓") } else if i == step { ("", "›") } else { (DIM, "·") };
            lines.push((st, format!("  {m} {s}")));
        }
        lines.push((DIM, format!("    {line}")));
        lines.push((DIM, if cancel.is_set() { "Membatalkan…".into() } else { "Esc batal".into() }));
        scr.draw(&lines);
        if h.is_finished() {
            break;
        }
        match scr.poll(Duration::from_millis(200)) {
            Ok(Some(Key::Esc)) => cancel.cancel(),
            Ok(_) => {}
            Err(e) => {
                cancel.cancel();
                let _ = h.join();
                return Err(e);
            }
        }
    }
    Ok(h.join().unwrap_or_else(|_| Err("pemasang berhenti mendadak".into())))
}

// ---- alur ----

// ---- setup saat dibutuhkan ----

/// Yang dibutuhkan permintaan yang sedang berjalan (2026-12-04, usul pengguna: setup tidak harus lengkap di awal;
/// menu muncul saat prompt membutuhkannya). Ditawarkan oleh `Agent::offer`, dibuka UI seperti `/setup`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Need {
    /// Kunci tool internet menurut nama env-nya (`SCOPUS_API_KEY`, `OPENALEX_API_KEY`, ...).
    Key(&'static str),
    Telegram,
    Searxng,
    /// Mesin LaTeX llmy (`tectonic.rs`).
    Tectonic,
    /// Pembaca PDF (`pdf.rs`).
    Pdfium,
    /// Kontrol desktop lewat m0x (`desktop.rs`): tool `desktop` hanya ada bila m0x terpasang.
    M0x,
    /// Ekstensi Chrome (`chrome.rs`): daftarkan host, buka Web Store, tunggu tersambung.
    Chrome,
    /// Program `git` untuk perintah git dari `bash` (snapshot llmy sendiri tidak memerlukannya).
    Git,
    /// Kunci provider gratis (`setup::FREE` menurut nama), disimpan di profilnya tanpa mengubah provider bawaan.
    ProviderKey(&'static str),
    /// Izin mengirim gambar ke model vision di internet (tidak ada model vision lokal; 2026-12-06, usul pengguna).
    Vision,
    /// Versi llmy yang lebih baru (`update.rs`): ditawarkan, tidak dipasang diam-diam.
    Update,
    /// Skill katalog llm-y yang cocok dengan permintaan (`katalog::suggest`); "Jangan tanya lagi" berlaku untuk semua skill.
    Skill(&'static str),
}

/// Daftar yang tidak ditawarkan lagi ("Jangan tanya lagi"), di bagian `web` api.json.
const MUTED: &str = "LLMY_JANGAN_TANYA";

impl Need {
    pub fn id(self) -> &'static str {
        match self {
            Need::Key(v) => v,
            Need::Telegram => "TELEGRAM",
            Need::Searxng => "SEARXNG",
            Need::Tectonic => "TECTONIC",
            Need::Pdfium => "PDFIUM",
            Need::M0x => "M0X",
            Need::Chrome => "CHROME",
            Need::Git => "GIT",
            Need::Vision => "VISION",
            Need::Update => "UPDATE",
            Need::Skill(_) => "SKILL",
            Need::ProviderKey(p) => p,
        }
    }

    pub fn label(self) -> String {
        match self {
            Need::Key(v) => WEB.iter().find(|w| w.var == v).map_or(v.to_string(), |w| w.label.to_string()),
            Need::Telegram => "Bot Telegram".into(),
            Need::Searxng => "Pencarian web (SearXNG)".into(),
            Need::Tectonic => "LaTeX (Tectonic)".into(),
            Need::Pdfium => "Pembaca PDF (PDFium)".into(),
            Need::M0x => "Kontrol desktop (m0x)".into(),
            Need::Chrome => "Ekstensi Chrome llmy".into(),
            Need::Git => "git".into(),
            Need::Vision => "Membaca gambar".into(),
            Need::Update => "Pembaruan llmy".into(),
            Need::Skill(n) => format!("Skill {n}"),
            Need::ProviderKey(p) => find(p).map_or(p.to_string(), |f| format!("Kunci {}", f.label)),
        }
    }

    pub fn muted(self) -> bool {
        Config::load().web.get(MUTED).is_some_and(|l| l.split(',').any(|x| x == self.id()))
    }
}

/// "Jangan tanya lagi": simpan di daftar bungkam api.json.
fn mute(n: Need) -> Result<(), String> {
    let mut cfg = Config::load_strict()?;
    let mut l: Vec<String> = cfg.web.get(MUTED).map(|x| x.split(',').map(str::to_string).collect()).unwrap_or_default();
    if !l.iter().any(|x| x == n.id()) {
        l.push(n.id().into());
    }
    cfg.web.insert(MUTED.into(), l.join(","));
    cfg.save()
}

/// Hasil tawaran: tersimpan (berlaku sekarang), dan pesan untuk layar.
pub fn need(keys: Keys, n: Need, why: &str) -> Result<(bool, Option<String>), String> {
    let mut scr = Screen { out: std::io::stderr(), drawn: 0, keys };
    let r = need_menu(&mut scr, n, why);
    scr.draw(&[]);
    r
}

fn need_menu(scr: &mut Screen, n: Need, why: &str) -> Result<(bool, Option<String>), String> {
    if n == Need::Update {
        let it = |l: &str, n: &str| Item { label: format!("{l:<18}"), note: n.into() };
        let items = [it("Perbarui sekarang", "unduh, periksa checksum, ganti; berlaku saat llmy dibuka lagi"), it("Nanti", "ditanya lagi besok"),
                     it("Jangan tanya lagi", "tetap bisa lewat /update atau llmy update")];
        return match pick(scr, &format!("{}: {why}", n.label()), "↑↓ atau 1-3 pilih · Enter lanjut · Esc nanti", &items, false)? {
            Some(0) => {
                let tag = crate::update::latest(false)?;
                scr.draw(&[(DIM, format!("Mengunduh llmy {tag}…"))]);
                Ok(match crate::update::install(&tag) {
                    Ok(m) => (true, Some(format!("✓ {m}"))),
                    Err(e) => (false, Some(format!("✗ Pembaruan gagal: {e}"))),
                })
            }
            Some(2) => {
                mute(n)?;
                Ok((false, Some("Pembaruan tidak ditawarkan lagi; /update atau llmy update tetap bisa.".into())))
            }
            _ => Ok((false, None)),
        };
    }
    if let Need::Skill(name) = n {
        let cwd = std::env::current_dir().unwrap_or_default();
        let note = crate::katalog::cached().and_then(|c| c.iter().find(|e| e.name == name).map(|e| crate::katalog::short(e, 44))).unwrap_or_default();
        let it = |l: &str, n: String| Item { label: format!("{l:<22}"), note: n };
        let items = [it("Pasang di proyek ini", note), it("Nanti", "lanjut tanpa skill ini".into()),
                     it("Jangan tanya lagi", "skill tidak ditawarkan lagi; /skill tetap bisa".into())];
        return match pick(scr, &format!("{}: {why}", n.label()), "↑↓ atau 1-3 pilih · Enter lanjut · Esc nanti", &items, false)? {
            Some(0) => {
                scr.draw(&[(DIM, format!("Memasang skill {name}…"))]);
                let r = crate::katalog::fetch().and_then(|c| crate::katalog::install(&c, &[name.to_string()], &cwd, false, true));
                Ok(match r {
                    Ok(d) => (true, Some(format!("✓ {}", d.lines.join("\n  ")))),
                    Err(e) => (false, Some(format!("✗ Skill {name}: {e}"))),
                })
            }
            Some(2) => {
                mute(n)?;
                Ok((false, Some("Skill tidak ditawarkan lagi; /skill atau llmy skill tetap bisa.".into())))
            }
            _ => Ok((false, None)),
        };
    }
    if n == Need::Chrome {
        let it = |l: &str, n: &str| Item { label: format!("{l:<19}"), note: n.into() };
        let items = [it("Pasang/sambungkan", "daftarkan llmy, buka Chrome Web Store, lanjut begitu tersambung"), it("Nanti", "lanjut tanpa ini"),
                     it("Jangan tanya lagi", "tetap bisa lewat /chrome")];
        return match pick(scr, &format!("{} dibutuhkan: {why}", n.label()), "↑↓ atau 1-3 pilih · Enter lanjut · Esc nanti", &items, false)? {
            Some(0) => chrome(scr),
            Some(2) => {
                mute(n)?;
                Ok((false, Some("Ekstensi Chrome tidak ditawarkan lagi; /chrome tetap bisa.".into())))
            }
            _ => Ok((false, None)),
        };
    }
    if n == Need::Vision {
        let it = |l: &str, n: &str| Item { label: format!("{l:<26}"), note: n.into() };
        // Model utama tidak bisa melihat gambar dan tidak ada model vision lokal.
        let items = [it("Ya, untuk sesi ini", "tidak ada model vision lokal; gambar dikirim selama llmy ini jalan"), it("Ya, selalu", "disimpan; tidak ditanya lagi (/vision off mematikan)"),
                     it("Tidak, jangan tanya lagi", "gambar tidak dibaca; /vision auto mengubahnya")];
        return match pick(scr, &format!("{}: {why}", n.label()), "↑↓ atau 1-3 pilih · Enter lanjut · Esc tidak", &items, false)? {
            Some(0) => Ok((true, Some("Gambar dibaca model vision di internet untuk sesi ini.".into()))),
            Some(1) => {
                let mut cfg = Config::load_strict()?;
                cfg.vision = Some("auto".into());
                cfg.save()?;
                Ok((true, Some("Model vision di internet dipakai bila tidak ada model lokal; disimpan (/vision off mematikan).".into())))
            }
            Some(2) => {
                let mut cfg = Config::load_strict()?;
                cfg.vision = Some("lokal".into());
                cfg.save()?;
                Ok((false, Some("Gambar tidak dikirim ke internet; disimpan (/vision auto mengubahnya).".into())))
            }
            _ => Ok((false, None)),
        };
    }
    let how = match n {
        Need::Key(v) => WEB.iter().find(|w| w.var == v).map_or(String::new(), |w| format!("buat kunci di {}", w.url)),
        Need::Telegram => "token dari @BotFather, lalu kode 6 angka".into(),
        Need::Searxng => "pasang otomatis (±300 MB, tanpa admin) atau isi alamat".into(),
        Need::Tectonic => "unduh Tectonic (±20 MB, tanpa admin); paket LaTeX diunduh saat dipakai".into(),
        Need::Pdfium => "unduh PDFium dari pdfium-binaries (±8 MB, tanpa admin)".into(),
        Need::M0x => "unduh m0x terbaru (tanpa admin, cek sha256)".into(),
        Need::Vision | Need::Update | Need::Skill(_) | Need::Chrome => String::new(),
        Need::ProviderKey(p) => find(p).map_or(String::new(), |f| format!("buat kunci di {}", f.key_url)),
        Need::Git => match crate::git::install_plan() {
            Some((c, root)) => format!("{}{c}", if root && !crate::sys::is_root() { "sudo " } else { "" }),
            None => "tidak ada manajer paket yang dikenal: https://git-scm.com".into(),
        },
    };
    let it = |l: &str, n: String| Item { label: format!("{l:<18}"), note: n };
    let items = [it("Isi sekarang", how), it("Nanti", "lanjut tanpa ini".into()), it("Jangan tanya lagi", "tetap bisa diisi lewat /setup".into())];
    let title = format!("{} dibutuhkan: {why}", n.label());
    match pick(scr, &title, "↑↓ atau 1-3 pilih · Enter lanjut · Esc nanti", &items, false)? {
        Some(0) => {
            let r = match n {
                Need::Key(v) => match WEB.iter().find(|w| w.var == v) {
                    Some(w) => enter_key(scr, w)?,
                    None => None,
                },
                // Ditangani di awal fungsi.
                Need::Vision | Need::Update | Need::Skill(_) | Need::Chrome => None,
                Need::ProviderKey(p) => match find(p) {
                    Some(f) => {
                        let head = [(DIM, format!("{}: {}", f.label, f.key_url))];
                        match key_input(scr, &head, &format!("{} (kosong = batal): ", f.env.first().unwrap_or(&"KEY")))? {
                            Some(k) if !k.trim().is_empty() => {
                                let mut cfg = Config::load_strict()?;
                                let prof = cfg.providers.entry(p.to_string()).or_insert(crate::api::Profile {
                                    protocol: f.kind,
                                    url: None,
                                    key: None,
                                    model: f.models.first().map(|m| m.to_string()),
                                });
                                prof.key = Some(k.trim().to_string());
                                cfg.save()?;
                                Some((true, format!("✓ Kunci {} tersimpan (provider bawaan tidak berubah).", f.label)))
                            }
                            _ => None,
                        }
                    }
                    None => None,
                },
                Need::Telegram => telegram(scr, Use::Cli)?,
                Need::Searxng => searxng(scr)?,
                Need::Pdfium => {
                    scr.draw(&[(DIM, "Mengunduh PDFium…".to_string())]);
                    Some(match crate::pdf::install(&Cancel::default()) {
                        Ok(p) => (true, format!("✓ PDFium terpasang: {}", p.display())),
                        Err(e) => (false, format!("✗ PDFium: {e}")),
                    })
                }
                Need::Git => {
                    // Password sudo hanya diteruskan lewat stdin ke sudo, tidak disimpan.
                    let pw = if crate::git::needs_password() {
                        let head = [(DIM, "Memasang git butuh password sudo (hanya diteruskan ke sudo, tidak disimpan).".to_string())];
                        match input(scr, &head, "Password sudo: ", true)? {
                            Some(p) => Some(p),
                            None => return Ok((false, None)),
                        }
                    } else {
                        None
                    };
                    scr.draw(&[(DIM, "Memasang git…".to_string())]);
                    Some(match crate::git::install(pw.as_deref()) {
                        Ok(v) => (true, format!("✓ git terpasang: {v}")),
                        Err(e) => (false, format!("✗ git: {e}")),
                    })
                }
                Need::M0x => {
                    scr.draw(&[(DIM, "Mengunduh m0x terbaru…".to_string())]);
                    Some(match crate::desktop::install(&Cancel::default()) {
                        Ok((p, tag)) => (true, format!("✓ m0x {tag} terpasang: {}", p.display())),
                        Err(e) => (false, format!("✗ m0x: {e}")),
                    })
                }
                Need::Tectonic => {
                    scr.draw(&[(DIM, format!("Mengunduh Tectonic {}…", crate::tectonic::VERSION))]);
                    Some(match crate::tectonic::install(&Cancel::default()) {
                        Ok(p) => (true, format!("✓ Tectonic terpasang: {}", p.display())),
                        Err(e) => (false, format!("✗ Tectonic: {e}")),
                    })
                }
            };
            Ok(match r {
                Some((saved, msg)) => (saved, Some(msg)),
                None => (false, None),
            })
        }
        Some(2) => {
            mute(n)?;
            Ok((false, Some(format!("{} tidak ditawarkan lagi; isi kapan saja lewat /setup.", n.label()))))
        }
        _ => Ok((false, None)),
    }
}

/// Memasang ekstensi harus diklik pengguna di browser; llmy menunggu sampai tersambung (ekstensi menyambung sendiri, jeda <= 60 dtk).
fn chrome(scr: &mut Screen) -> Result<(bool, Option<String>), String> {
    const WAIT: u64 = 300;
    let url = crate::chrome::store_url();
    let opened = match crate::chrome::setup() {
        Ok(o) => o,
        Err(e) => return Ok((false, Some(format!("✗ Ekstensi Chrome: {e}")))),
    };
    let start = std::time::Instant::now();
    loop {
        if crate::chrome::connected() {
            return Ok((true, Some("✓ Ekstensi Chrome tersambung; tool browser siap dipakai.".into())));
        }
        let s = start.elapsed().as_secs();
        if s >= WAIT {
            break;
        }
        scr.draw(&[
            ("", if opened { "Klik \"Tambahkan ke Chrome\" di halaman yang baru dibuka:" } else { "Buka tautan ini di Chrome, lalu klik \"Tambahkan ke Chrome\":" }.into()),
            ("", format!("  {url}")),
            (DIM, "Sudah terpasang? Cukup buka browsernya.".into()),
            (DIM, format!("Menunggu ekstensi tersambung… {s} dtk · Esc lanjut tanpa menunggu")),
        ]);
        if let Some(Key::Esc) = scr.poll(Duration::from_secs(1))? {
            break;
        }
    }
    Ok((false, Some(format!("Ekstensi belum tersambung; llmy sudah terdaftar di browser. Pasang dari {url}, lalu ulangi permintaannya."))))
}

/// Dari mana menu dibuka.
#[derive(Clone, Copy, PartialEq)]
pub enum Use {
    /// `llmy setup`.
    Cli,
    /// `llmy` pertama kali, tanpa provider tersimpan dan tanpa Ollama: langsung jadi bawaan.
    First,
    /// `/setup` di dalam chat: model yang dipilih langsung dipakai sesi ini.
    Chat,
}

pub struct Done {
    pub msg: String,
    /// (profil, model) yang baru disimpan.
    pub profile: Option<(String, String)>,
}

/// Menu lengkap. Ok(None) = keluar tanpa menyimpan apa pun.
pub fn wizard(keys: Keys, how: Use) -> Result<Option<Done>, String> {
    let mut scr = Screen { out: std::io::stderr(), drawn: 0, keys };
    let r = run(&mut scr, how);
    // Menu yang ditinggalkan dihapus dari layar; yang berhasil sudah `keep`.
    scr.draw(&[]);
    r
}

/// Menu di terminal sendiri: `llmy setup` dan tawaran saat pertama kali. Kode keluar dan hasilnya.
pub fn term(how: Use) -> (i32, Option<Done>) {
    if !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal() {
        eprintln!("llmy setup butuh terminal. Tanpa terminal pakai: llmy api set <nama> --key ... --model ...");
        return (2, None);
    }
    if terminal::enable_raw_mode().is_err() {
        eprintln!("llmy setup: terminal tidak mendukung mode raw");
        return (2, None);
    }
    let _ = execute!(std::io::stderr(), event::EnableBracketedPaste);
    let r = wizard(
        Box::new(|t| match t {
            Some(t) if !event::poll(t).map_err(|e| e.to_string())? => Ok(None),
            _ => event::read().map(Some).map_err(|e| e.to_string()),
        }),
        how,
    );
    let _ = execute!(std::io::stderr(), event::DisableBracketedPaste);
    let _ = terminal::disable_raw_mode();
    match r {
        Ok(Some(d)) => {
            eprintln!("{}", d.msg);
            (0, Some(d))
        }
        Ok(None) if how == Use::First => {
            eprintln!("Tidak ada yang dipasang. Menu ini bisa dibuka lagi dengan `llmy setup`, atau /setup di dalam llmy.");
            (1, None)
        }
        Ok(None) => {
            eprintln!("Dibatalkan; tidak ada yang disimpan.");
            (1, None)
        }
        Err(e) => {
            eprintln!("\r\nllmy setup: {e}");
            (1, None)
        }
    }
}

pub fn cli() -> i32 {
    term(Use::Cli).0
}

fn run(scr: &mut Screen, how: Use) -> Result<Option<Done>, String> {
    let (mut web_saved, mut last) = (false, 0);
    loop {
        let cfg = Config::load_strict()?;
        let mut items: Vec<Item> = FREE
            .iter()
            .map(|f| {
                // Yang tersimpan didahulukan: catatan boleh terpotong di layar sempit.
                let saved = cfg.providers.get(f.name).map(|p| format!("[tersimpan{}] ", p.model.as_deref().map(|m| format!(": {m}")).unwrap_or_default())).unwrap_or_default();
                Item { label: format!("{:<26}", f.label), note: format!("{saved}{}", f.note) }
            })
            .collect();
        items.push(Item { label: format!("{:<26}", "Server sendiri (URL)…"), note: "Ollama di komputer lain/domain, Ollama Cloud, vLLM, LM Studio, ...".into() });
        let n = WEB.iter().filter(|w| cfg.web.contains_key(w.var)).count();
        let saved = if n > 0 { format!("[{n} tersimpan] ") } else { String::new() };
        items.push(Item { label: format!("{:<26}", "Kunci tool internet…"), note: format!("{saved}pencarian web: SearXNG, Tavily, Exa, Linkup, Firecrawl, ...") });
        let tg = if cfg.web.contains_key(crate::tele::CHAT) { "[terpasang] " } else { "" };
        items.push(Item { label: format!("{:<26}", "Bot Telegram…"), note: format!("{tg}laporan selesai, izin dengan tombol, kirim pesan dan file ke llmy") });
        let title = match how {
            Use::First => "Belum ada model yang siap. Pilih API gratis, atau server Ollama/OpenAI di alamat lain:",
            _ => "Pasang provider LLM gratis atau server sendiri",
        };
        let Some(i) = pick_at(scr, title, "↑↓ atau 1-9 pilih · Enter lanjut · Esc keluar", &items, false, last)? else {
            let file = api::file().map(|p| p.display().to_string()).unwrap_or_default();
            let when = if how == Use::Chat { "saat llmy dijalankan lagi" } else { "mulai llmy berikutnya" };
            return Ok(web_saved.then(|| Done { msg: format!("  Kunci tool internet/Telegram disimpan di {file}; berlaku {when}."), profile: None }));
        };
        last = i;
        if i == FREE.len() {
            if let Some(d) = server(scr, how)? {
                return Ok(Some(d));
            }
            continue;
        }
        if i == FREE.len() + 1 {
            web_saved |= web(scr, how)?;
            continue;
        }
        if i == FREE.len() + 2 {
            if let Some((saved, m)) = telegram(scr, how)? {
                web_saved |= saved;
                scr.draw(&[(if saved { GREEN } else { RED }, m)]);
                scr.keep();
            }
            continue;
        }
        if let Some(d) = provider(scr, &FREE[i], how)? {
            return Ok(Some(d));
        }
    }
}

/// `llmy` tanpa provider tersimpan, tanpa model pilihan, dan Ollama tidak menjawab: tawarkan menu
/// sebelum pesan pertama gagal. `LLMY_SETUP=off` mematikannya.
pub fn first_run(args: &[String]) -> bool {
    const PICKED: [&str; 11] = ["-m", "--model", "--url", "--api-key", "-p", "--print", "--sessions", "-h", "--help", "-V", "--version"];
    if args.iter().skip(1).any(|a| PICKED.contains(&a.as_str()))
        || crate::provider::env("LLMY_MODEL").is_some()
        || crate::provider::env("LLMY_SETUP").as_deref() == Some("off")
        || !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal() && std::io::stderr().is_terminal())
    {
        return false;
    }
    let cfg = Config::load();
    cfg.default.is_none() && cfg.providers.is_empty() && !reachable(&ollama_url())
}

pub fn ollama_url() -> String {
    crate::provider::env("LLMY_URL").unwrap_or_else(|| "http://localhost:11434".into())
}

/// Port server bisa disambung dalam 700 ms.
fn reachable(url: &str) -> bool {
    use std::net::{TcpStream, ToSocketAddrs};
    let (https, rest) = match url.split_once("://") {
        Some((s, r)) => (s.eq_ignore_ascii_case("https"), r),
        None => (false, url),
    };
    let host = rest.split('/').next().unwrap_or("");
    let addr = if host.rsplit_once(':').is_some_and(|(_, p)| p.parse::<u16>().is_ok()) {
        host.to_string()
    } else {
        format!("{host}:{}", if https { 443 } else { 80 })
    };
    let t = std::time::Duration::from_millis(700);
    addr.to_socket_addrs().is_ok_and(|mut it| it.any(|a| TcpStream::connect_timeout(&a, t).is_ok()))
}

// ---- /model: menu pilihan model ----

enum Pilih {
    Pakai(String),
    /// Ambil daftar lengkap dari server profil ini (spesifikasi provider untuk membuatnya).
    Muat(String, String),
}

fn daftar_server(spec: &str, url: Option<String>) -> Result<Vec<String>, String> {
    let p = crate::provider::Provider::with_options(spec, url, None, None, Default::default())?;
    let mut v = p.models(&Cancel::default())?;
    v.sort();
    Ok(v)
}

/// Provider gratis tanpa profil tersimpan yang kuncinya ada di env (atau tanpa kunci untuk `keyless`): model saran, lalu
/// "muat daftar lengkap" (label berakhiran `/…`). (spesifikasi, catatan).
fn env_free(saved: impl Fn(&str) -> bool, env: impl Fn(&str) -> Option<String>) -> Vec<(String, String)> {
    let mut out = vec![];
    for f in FREE.iter().filter(|f| !saved(f.name)) {
        let Some(var) = f.env.iter().find(|v| env(v).is_some()) else { continue };
        for m in f.models {
            out.push((format!("{}/{m}", f.name), format!("kunci dari {var} · {}", f.label)));
        }
        out.push((format!("{}/…", f.name), format!("kunci dari {var}; muat daftar lengkap dari server")));
    }
    out
}

/// Daftar dari server ditambah model gratis yang tidak dicantumkan server (Z.ai, BigModel: `unlisted`), di atas.
fn with_unlisted(name: &str, fetched: Vec<String>) -> (Vec<String>, Vec<Item>) {
    let mut v: Vec<String> = vec![];
    let mut items = vec![];
    if let Some(f) = find(name).filter(|f| f.unlisted) {
        for m in f.models.iter().filter(|m| !fetched.iter().any(|x| x == *m)) {
            v.push(m.to_string());
            items.push(Item { label: m.to_string(), note: "gratis; tidak dicantumkan server".into() });
        }
    }
    for m in fetched {
        items.push(Item { label: m.clone(), note: String::new() });
        v.push(m);
    }
    (v, items)
}

/// Menu pilihan umum dari agent (`/vision`, `/review`, `/mode`, `/api`): (label, keterangan), kursor awal `start`. None = Esc.
pub fn choose_menu(keys: Keys, title: &str, items: &[(String, String)], start: usize) -> Result<Option<usize>, String> {
    let w = items.iter().map(|(l, _)| l.chars().count()).max().unwrap_or(0);
    let items: Vec<Item> = items.iter().map(|(l, n)| Item { label: format!("{l:<w$}"), note: n.clone() }).collect();
    let mut scr = Screen { out: std::io::stderr(), drawn: 0, keys };
    let r = pick_at(&mut scr, title, "↑↓ pilih · Enter pakai · Esc batal", &items, items.len() > 12, start);
    scr.draw(&[]);
    r
}

/// Password untuk sudo (`askpass.rs`): tersamar, tombol 0,5 dtk pertama diabaikan (ketikan pesan tidak ikut masuk). None = Esc.
pub fn password_box(keys: Keys, head: &[(&str, String)], prompt: &str) -> Result<Option<String>, String> {
    let mut scr = Screen { out: std::io::stderr(), drawn: 0, keys };
    let (mut buf, shown) = (String::new(), std::time::Instant::now());
    let r = loop {
        let mut lines = head.to_vec();
        lines.push(("", format!("{prompt}{}▏", "•".repeat(buf.chars().count().min(40)))));
        lines.push((DIM, "Enter kirim ke sudo · Esc batal · Ctrl+U hapus".into()));
        scr.draw(&lines);
        let k = match scr.key() {
            Ok(k) => k,
            Err(e) => break Err(e),
        };
        if shown.elapsed() < Duration::from_millis(500) && !matches!(k, Key::Redraw) {
            continue;
        }
        match k {
            Key::Enter if !buf.is_empty() => break Ok(Some(std::mem::take(&mut buf))),
            Key::Esc => break Ok(None),
            Key::Back => {
                buf.pop();
            }
            Key::Paste(s) if s == "\u{15}" => buf.clear(),
            Key::Paste(s) => buf += s.trim_end_matches(['\r', '\n']),
            Key::Char(c) => buf.push(c),
            _ => {}
        }
    };
    scr.draw(&[]);
    r
}

/// Jawaban pertanyaan model (tool `ask`).
pub enum Reply {
    Pick(usize),
    Text(String),
}

/// Bungkus teks per kata ke lebar `w` (karakter), paling banyak `max` baris; baris terakhir diberi "…" bila terpotong.
fn fold(text: &str, w: usize, max: usize) -> Vec<String> {
    let w = w.max(10);
    let mut out: Vec<String> = vec![];
    let mut cur = String::new();
    for word in text.split_whitespace() {
        let n = cur.chars().count();
        if n > 0 && n + 1 + word.chars().count() > w {
            out.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur += word;
        while cur.chars().count() > w {
            let head: String = cur.chars().take(w).collect();
            cur = cur.chars().skip(w).collect();
            out.push(head);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    if out.len() > max {
        out.truncate(max);
        if let Some(l) = out.last_mut() {
            *l = format!("{}…", l.chars().take(w - 1).collect::<String>());
        }
    }
    out
}

/// Pertanyaan klarifikasi dari model (tool `ask`): pilihan bernomor dengan keterangan dibungkus di bawahnya, lalu "Jawab sendiri"
/// (mengetik huruf apa pun langsung menulis jawaban). Tombol 0,5 dtk pertama diabaikan, seperti menu izin: ketikan pesan
/// berikutnya tidak ikut memilih. None = Esc.
pub fn question_menu(keys: Keys, options: &[(String, String)]) -> Result<Option<Reply>, String> {
    let mut scr = Screen { out: std::io::stderr(), drawn: 0, keys };
    let r = question_loop(&mut scr, options);
    scr.draw(&[]);
    r
}

fn question_loop(scr: &mut Screen, options: &[(String, String)]) -> Result<Option<Reply>, String> {
    let n = options.len();
    let (mut sel, mut typing, mut buf) = (0usize, n == 0, String::new());
    let shown = std::time::Instant::now();
    loop {
        let w = Screen::width().saturating_sub(6);
        // Pertanyaannya sudah tercetak utuh tepat di atas (baris tool, tetap di riwayat); di sini hanya pilihan.
        let mut lines: Vec<(&str, String)> = vec![];
        for (i, (label, note)) in options.iter().enumerate() {
            let on = i == sel && !typing;
            lines.push((if on { BOLD } else { "" }, format!("{} {}. {label}", if on { "›" } else { " " }, i + 1)));
            for l in fold(note, w, 3) {
                lines.push((DIM, format!("     {l}")));
            }
        }
        let on = sel == n || typing;
        lines.push((if on { BOLD } else { "" }, format!("{} {}. Jawab sendiri", if on { "›" } else { " " }, n + 1)));
        if typing {
            lines.push((CYAN, format!("     {buf}▏")));
        } else {
            lines.push((DIM, "     ketik jawaban Anda".into()));
        }
        lines.push((DIM, if typing {
            "Enter kirim · Esc kembali ke pilihan · Ctrl+U hapus".into()
        } else {
            format!("↑↓ pilih · Enter jawab · 1-{} langsung · ketik untuk jawab sendiri · Esc lewati", n + 1)
        }));
        scr.draw(&lines);
        let k = scr.key()?;
        if shown.elapsed() < Duration::from_millis(500) && !matches!(k, Key::Redraw) {
            continue;
        }
        if typing {
            match k {
                Key::Enter if !buf.trim().is_empty() => return Ok(Some(Reply::Text(buf.trim().to_string()))),
                Key::Esc if n == 0 => return Ok(None),
                Key::Esc => (typing, buf) = (false, String::new()),
                Key::Up if n > 0 => (typing, sel) = (false, n - 1),
                Key::Back => {
                    buf.pop();
                }
                Key::Paste(s) if s == "\u{15}" => buf.clear(),
                Key::Paste(s) => buf += &s.replace(['\r', '\n'], " "),
                Key::Char(c) => buf.push(c),
                _ => {}
            }
            continue;
        }
        match k {
            Key::Up => sel = sel.saturating_sub(1),
            Key::Down => sel = (sel + 1).min(n),
            Key::Enter if sel == n => typing = true,
            Key::Enter => return Ok(Some(Reply::Pick(sel))),
            Key::Esc => return Ok(None),
            Key::Char(c @ '1'..='9') => {
                let i = c as usize - '1' as usize;
                if i < n {
                    return Ok(Some(Reply::Pick(i)));
                }
                if i == n {
                    (typing, sel) = (true, n);
                }
            }
            Key::Char(c) if c != ' ' => (typing, sel, buf) = (true, n, c.to_string()),
            Key::Paste(s) if s != "\u{15}" => (typing, sel, buf) = (true, n, s.replace(['\r', '\n'], " ")),
            _ => {}
        }
    }
}

/// `/effort` tanpa argumen: tingkat effort. Hasil: argumen untuk `/effort`.
pub fn effort_menu(keys: Keys, current: &str) -> Result<Option<String>, String> {
    const OPS: [(&str, &str); 7] = [
        ("auto", "bawaan: mulai low, naik saat uji/tool gagal"),
        ("low", "cepat, hemat token"),
        ("medium", "seimbang"),
        ("high", "berpikir lebih lama"),
        ("xhigh", "Claude dan OpenAI resmi; server lain = high"),
        ("max", "Claude saja; lainnya = tertinggi yang diterima"),
        ("off", "tidak diatur llmy, ikut bawaan server"),
    ];
    let mut scr = Screen { out: std::io::stderr(), drawn: 0, keys };
    let items: Vec<Item> = OPS
        .iter()
        .map(|(l, n)| Item { label: format!("{l:<6}"), note: if *l == current { format!("● aktif · {n}") } else { n.to_string() } })
        .collect();
    let at = OPS.iter().position(|(l, _)| *l == current).unwrap_or(0);
    let r = pick_at(&mut scr, "Tingkat effort (thinking ikut menyala)", "↑↓ pilih · Enter pakai · Esc batal", &items, false, at);
    scr.draw(&[]);
    Ok(r?.map(|i| OPS[i].0.to_string()))
}

/// Pilihan model dari semua provider yang terpasang: model aktif, Ollama lokal, profil tersimpan (model tersimpan,
/// saran untuk provider gratis, dan "muat daftar lengkap"), serta API resmi yang kuncinya ada di env. Daftar lengkap
/// dari server hanya diambil bila dipilih, agar menu cepat dan tidak memakan kuota. Hasil: spesifikasi untuk `/model`.
pub fn model_menu(keys: Keys, current: &str, base: &str) -> Result<Option<String>, String> {
    let mut scr = Screen { out: std::io::stderr(), drawn: 0, keys };
    let r = model_loop(&mut scr, current, base);
    scr.draw(&[]);
    r
}

fn model_loop(scr: &mut Screen, current: &str, base: &str) -> Result<Option<String>, String> {
    scr.draw(&[(DIM, "Memuat daftar model…".into())]);
    let mut menu: Vec<(Pilih, Item)> = vec![];
    let mut seen = std::collections::HashSet::new();
    let mut add = |menu: &mut Vec<(Pilih, Item)>, spec: String, note: &str| {
        if seen.insert(spec.clone()) {
            let n = if spec == current || spec.ends_with(&format!("/{current}")) && !current.contains('/') { format!("● aktif · {note}") } else { note.to_string() };
            menu.push((Pilih::Pakai(spec.clone()), Item { label: spec, note: n }));
        }
    };
    if !current.is_empty() {
        let spec = if current.contains('/') { current.to_string() } else { format!("ollama/{current}") };
        add(&mut menu, spec, "model saat ini");
    }
    // Ollama: dari server yang sedang dipakai bila model aktif dari Ollama (bisa --url, domain, atau cloud), selain
    // itu dari alamat bawaan (LLMY_URL, profil, localhost). Cepat, jadi diambil langsung.
    let ollama_url = (!current.contains('/') && !base.is_empty()).then(|| base.to_string());
    match daftar_server("ollama/_", ollama_url.clone()) {
        Ok(v) => v.into_iter().for_each(|m| add(&mut menu, format!("ollama/{m}"), "Ollama lokal")),
        Err(_) => menu.push((Pilih::Muat("ollama".into(), "ollama/_".into()), Item { label: "ollama/…".into(), note: "Ollama tidak menjawab; coba lagi".into() })),
    }
    let cfg = Config::load();
    for (name, p) in cfg.providers.iter().filter(|(n, _)| n.as_str() != "ollama") {
        if let Some(m) = &p.model {
            add(&mut menu, format!("{name}/{m}"), "tersimpan");
        }
        for m in find(name).map(|f| f.models).unwrap_or(&[]) {
            add(&mut menu, format!("{name}/{m}"), star(m).trim_start_matches("★ "));
        }
        let spec = format!("{name}/{}", p.model.clone().unwrap_or_else(|| "_".into()));
        menu.push((Pilih::Muat(name.clone(), spec), Item { label: format!("{name}/…"), note: "muat daftar lengkap dari server".into() }));
    }
    // Provider gratis yang kuncinya ada di env tetapi belum disimpan sebagai profil (laporan pengguna 2026-12-05: GLM Z.ai/BigModel
    // tampil di setup, tidak di /model).
    for (spec, note) in env_free(|n| cfg.providers.contains_key(n), crate::provider::env) {
        match spec.strip_suffix("/…") {
            Some(name) => menu.push((Pilih::Muat(name.into(), format!("{name}/_")), Item { label: spec, note })),
            None => add(&mut menu, spec, &note),
        }
    }
    for (name, var) in [("anthropic", "ANTHROPIC_API_KEY"), ("openai", "OPENAI_API_KEY")] {
        if !cfg.providers.contains_key(name) && crate::provider::env(var).is_some() {
            menu.push((Pilih::Muat(name.into(), format!("{name}/_")), Item { label: format!("{name}/…"), note: format!("kunci dari {var}; muat daftar") }));
        }
    }
    let mut flash = None::<String>;
    loop {
        let items: Vec<Item> = menu.iter().map(|(_, i)| Item { label: i.label.clone(), note: i.note.clone() }).collect();
        let title = flash.take().unwrap_or_else(|| "Pilih model".into());
        let Some(i) = pick(scr, &title, "ketik untuk menyaring · ↑↓ pilih · Enter pakai · Esc batal", &items, true)? else { return Ok(None) };
        match &menu[i].0 {
            Pilih::Pakai(spec) => return Ok(Some(spec.clone())),
            Pilih::Muat(name, spec) => {
                scr.draw(&[(DIM, format!("Mengambil daftar model {name}…"))]);
                match daftar_server(spec, if name == "ollama" { ollama_url.clone() } else { None }) {
                    Ok(v) if !v.is_empty() || find(name).is_some_and(|f| f.unlisted) => {
                        let (v, items) = with_unlisted(name, v);
                        let t = format!("{name} · {} model", v.len());
                        if let Some(j) = pick(scr, &t, "ketik untuk menyaring · ↑↓ pilih · Enter pakai · Esc kembali", &items, true)? {
                            return Ok(Some(format!("{name}/{}", v[j])));
                        }
                    }
                    Ok(_) => flash = Some(format!("✗ {name}: daftar model kosong")),
                    Err(e) => flash = Some(format!("✗ {name}: {}", e.chars().take(120).collect::<String>())),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn fold_membungkus_per_kata() {
        assert_eq!(fold("buat key ssh kedua untuk akun lain", 12, 9), vec!["buat key ssh", "kedua untuk", "akun lain"]);
        assert_eq!(fold("satu dua tiga empat lima enam tujuh", 10, 2), vec!["satu dua", "tiga empa…"]);
        assert_eq!(fold("abcdefghijklmnop", 10, 9), vec!["abcdefghij", "klmnop"]);
        assert!(fold("", 10, 3).is_empty());
    }

    use super::*;

    #[test]
    fn model_gratis_dari_env_dan_tak_tercantum() {
        let env = |v: &str| (v == "ZAI_API_KEY" || v == "GROQ_API_KEY").then(|| "k".to_string());
        let got = env_free(|n| n == "groq", env);
        let specs: Vec<&str> = got.iter().map(|g| g.0.as_str()).collect();
        assert!(specs.contains(&"zai/glm-4.5-flash") && specs.contains(&"zai/glm-4.7-flash") && specs.contains(&"zai/…"), "{specs:?}");
        assert!(!specs.iter().any(|s| s.starts_with("groq/")), "profil tersimpan tidak digandakan");
        assert!(!specs.iter().any(|s| s.starts_with("cerebras/")), "tanpa kunci tidak tampil");
        // Kunci Z.ai diterima BigModel (W09: kunci palsu 1000, kunci Z.ai 1305 "ramai"): keduanya Zhipu.
        assert!(specs.contains(&"bigmodel/glm-4.5-flash"), "{specs:?}");
        let (v, items) = with_unlisted("zai", vec!["glm-5".into(), "glm-4.7-flash".into()]);
        assert_eq!(v, ["glm-4.5-flash", "glm-4.6v-flash", "glm-5", "glm-4.7-flash"]);
        assert!(items[0].note.contains("gratis"));
        assert_eq!(with_unlisted("groq", vec!["a".into()]).0, ["a"]);
    }

    #[test]
    fn urutan_model() {
        let f = find("openrouter").unwrap();
        let got = vec!["a/b".to_string(), "x/y:free".into(), f.models[0].to_string()];
        let v: Vec<String> = order(f, &got).into_iter().map(|i| i.label).collect();
        // Disarankan yang tersedia dulu, lalu yang :free saja.
        assert_eq!(v, vec![f.models[0].to_string(), "x/y:free".into()]);
        let g = find("groq").unwrap();
        assert_eq!(order(g, &[]).len(), g.models.len());
    }

    #[test]
    fn glm_gratis_tampil_walau_tidak_di_daftar_server() {
        // /models Z.ai dan BigModel (2026-12-03) hanya memuat model berbayar.
        let got: Vec<String> = ["glm-4.7", "glm-5.3-flash", "glm-5.4"].iter().map(|s| s.to_string()).collect();
        for name in ["zai", "bigmodel"] {
            let v = order(find(name).unwrap(), &got);
            let l: Vec<(&str, &str)> = v.iter().map(|i| (i.label.as_str(), i.note.as_str())).collect();
            assert_eq!(&l[..4], &[("glm-4.5-flash", "★ gratis"), ("glm-4.7-flash", "★ gratis"), ("glm-4.6v-flash", "★ gratis"), ("glm-4.7", "berbayar")], "{name}");
        }
    }

    #[test]
    fn model_tanpa_tool_dibuang() {
        let v = serde_json::json!({"data": [
            {"id": "a:free", "supported_parameters": ["tools", "temperature"]},
            {"id": "b:free", "supported_parameters": ["temperature"]},
            {"id": "c", "capabilities": {"function_calling": false}},
            {"id": "d"}]});
        assert_eq!(ids(&v), vec!["a:free", "d"]);
        let c = serde_json::json!({"models": [{"name": "command-a-03-2025"}, {"name": "old", "is_deprecated": true}]});
        assert_eq!(ids(&c), vec!["command-a-03-2025"]);
        // Bentuk asli /ai/models/search (2026-12-01): id UUID, nama di `name`, sifat di `properties`.
        let fc = serde_json::json!({"property_id": "function_calling", "value": "true"});
        let paid = serde_json::json!({"property_id": "require_workers_paid", "value": "true"});
        let ctx = serde_json::json!({"property_id": "context_window", "value": "262144"});
        let cf = serde_json::json!({"success": true, "result": [
            {"id": "fd81c856-07a9-4965-9241-a124f369826c", "name": "@cf/qwen/qwen3.8-27b", "properties": [ctx, fc]},
            {"id": "0b0d4e2c-5f1a-4c3e-9a77-3d2f1e0c9b8a", "name": "@cf/meta/llama-guard-3-8b", "properties": [ctx]},
            {"id": "6c1e2f3a-8b9d-4e0f-a1b2-c3d4e5f6a7b8", "name": "@cf/zai-org/glm-5.3", "properties": [fc, paid]}]});
        assert_eq!(ids(&cf), vec!["@cf/qwen/qwen3.8-27b"]);
        // kenari.id (2026-12-11): `endpoints` dan `tool_call`; tanpa `endpoints` (kenari/auto) tetap.
        let k = serde_json::json!({"object": "list", "data": [
            {"id": "solar-mini-4-5:free", "endpoints": ["chat"], "tool_call": true, "pricing": {"free": true}},
            {"id": "gpt-image-2", "endpoints": ["images"], "tool_call": false},
            {"id": "whisper-1", "endpoints": ["audio_transcription"]},
            {"id": "lama-chat", "endpoints": ["chat"], "tool_call": false},
            {"id": "qwen3-8-max", "endpoints": ["chat"]},
            {"id": "kenari/auto"}]});
        assert_eq!(ids(&k), vec!["kenari/auto", "qwen3-8-max", "solar-mini-4-5:free"]);
        let f = find("kenari").unwrap();
        let items = order(f, &["glm-5:free".into(), "nemotron-3-ultra-550b-a55b:free".into(), "nemotron-3-5-super-vl:free".into(), "claude-sonnet-5-5".into()]);
        let got: Vec<(&str, &str)> = items.iter().map(|i| (i.label.as_str(), i.note.as_str())).collect();
        assert_eq!(got, vec![("nemotron-3-5-super-vl:free", "★ disarankan"),
            ("nemotron-3-ultra-550b-a55b:free", "pilihan; di sebagian akun 404"), ("glm-5:free", "gratis"), ("claude-sonnet-5-5", "")]);
    }

    #[test]
    fn account_cloudflare() {
        assert!(valid_account("0123456789abcdef0123456789ABCDEF"));
        assert!(!valid_account("123") && !valid_account("0123456789abcdef0123456789abcdeg"));
        let f = find("cloudflare").unwrap();
        assert_eq!(f.base.replace("{account}", "abc"), "https://api.cloudflare.com/client/v4/accounts/abc/ai/v1");
    }

    #[test]
    fn menu_web_memuat_semua_kunci_tool() {
        for (_, k) in crate::web::KEYS {
            assert!(WEB.iter().any(|w| w.var == k), "{k} tidak ada di menu");
        }
        assert!(WEB.iter().any(|w| w.then.is_some_and(|(z, _)| z == "BRIGHTDATA_ZONE")));
    }

    #[test]
    fn alibaba_alamat_dan_model_chat() {
        let f = find("alibaba").unwrap();
        let ids = ["qwen3.8-flash", "text-embedding-v4", "qwen3-tts-flash", "qwen-image-2.0", "qwen3.5-omni-flash-realtime", "qwen-mt-flash", "kimi-k3"];
        assert_eq!(chat_ids(f, ids.iter().map(|s| s.to_string()).collect()), ["qwen3.8-flash", "kimi-k3"]);
        assert_eq!(chat_ids(find("groq").unwrap(), vec!["whisper-large-v3".into()]), ["whisper-large-v3"]);
        // SAFETY: uji satu thread untuk env ini; nilai dikembalikan.
        let set = |v: Option<&str>| unsafe {
            match v {
                Some(v) => std::env::set_var("ALIBABA_BASE_URL", v),
                None => std::env::remove_var("ALIBABA_BASE_URL"),
            }
        };
        let old = std::env::var("ALIBABA_BASE_URL").ok();
        set(Some("https://ws-abc.ap-southeast-1.maas.aliyuncs.com/compatible-mode/v1/"));
        assert_eq!(alibaba_base().as_deref(), Some("https://ws-abc.ap-southeast-1.maas.aliyuncs.com/compatible-mode/v1"));
        for bad in ["http://ws-abc.maas.aliyuncs.com/v1", "https://aliyuncs.com.evil.example/v1", "https://.aliyuncs.com/v1", "https://evil.example/aliyuncs.com"] {
            set(Some(bad));
            assert_eq!(alibaba_base(), None, "{bad}");
        }
        set(old.as_deref());
    }

    #[test]
    fn nama_profil_sah() {
        for f in &FREE {
            assert!(api::valid_name(f.name), "{}", f.name);
            assert!(f.base.starts_with("https://") && !f.models.is_empty() && !f.env.is_empty());
        }
        let names: std::collections::HashSet<_> = FREE.iter().map(|f| f.name).collect();
        assert_eq!(names.len(), FREE.len());
    }
}
