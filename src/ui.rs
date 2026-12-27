//! Antarmuka inline: teks selesai dicetak biasa (scroll & salin terminal tetap
//! jalan), hanya area bawah yang digambar ulang, dan hanya bila isinya berubah.

use crate::agent::{Cmd, Ev};
use crate::cancel::Cancel;
use crate::editor::Editor;
use crate::perm::Answer;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::{event, execute, terminal};
use std::collections::VecDeque;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};
use unicode_width::UnicodeWidthChar;

const RST: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";
const RED: &str = "\x1b[31m";
const GREEN: &str = "\x1b[32m";
const YELLOW: &str = "\x1b[33m";
const CYAN: &str = "\x1b[36m";
const SPIN: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
/// Tombol diabaikan sejenak saat menu izin muncul, agar ketikan yang sedang
/// berjalan tidak ikut menyetujui.
const ASK_GUARD: Duration = Duration::from_millis(500);

const COMMANDS: [(&str, &str); 27] = [
    ("/help", "bantuan"),
    ("/model", "pilih model dari menu, atau /model <nama>"),
    ("/api", "pilih, jadikan bawaan, atau hapus profil API provider"),
    ("/setup", "menu: pasang provider dan kunci tool internet"),
    ("/searxng", "pasang pencarian web SearXNG sekarang (gratis, tanpa kunci, tanpa admin)"),
    ("/tectonic", "pasang Tectonic (LaTeX ringan) sekarang, tanpa admin"),
    ("/pdf", "pasang pembaca PDF (PDFium, ±8 MB) sekarang, tanpa admin"),
    ("/m0x", "pasang/perbarui m0x (mouse, keyboard, layar, jiggle) sekarang, tanpa admin"),
    ("/chrome", "pasang ekstensi Chrome llmy: model memakai browser Anda, hanya di grup tab llmy"),
    ("/skill", "pasang skill: menu, /skill <nama> (katalog), /skill <folder|zip> (privat lokal), -g untuk semua proyek, /skill hapus <nama>; buatan llmy: /skill belajar [petunjuk|on|auto|off], buatan, kembalikan|kunci|buka <nama>"),
    ("/think", "aktif/nonaktifkan thinking"),
    ("/effort", "tingkat usaha model: low…max, atau auto (naik saat kesulitan)"),
    ("/auto", "mode auto: setujui semua tanpa tanya (juga Shift+Tab)"),
    ("/mode", "alur kerja: loop (satu model) atau bdi (perencana + pekerja)"),
    ("/review", "peninjau: model lain memeriksa jawaban akhir"),
    ("/vision", "model vision pembantu untuk model teks"),
    ("/proxy", "proxy koneksi llmy: URnetwork per negara, alamat sendiri, off"),
    ("/loop", "periksa berkala: /loop [30m] <permintaan>; tanpa interval model memilih jedanya; /loop stop"),
    ("/undo", "kembalikan file yang diubah giliran terakhir"),
    ("/compact", "ringkas percakapan untuk menghemat context"),
    ("/remember", "simpan fakta: /remember <fakta> atau /remember all <fakta>"),
    ("/memory", "lihat memori proyek dan semua proyek"),
    ("/clear", "mulai percakapan baru"),
    ("/copy", "salin jawaban terakhir (OSC 52)"),
    ("/update", "periksa dan pasang versi terbaru llmy"),
    ("/lapor", "laporan bug giliran terakhir, siap kirim ke @buglaporbot: /lapor [catatan]"),
    ("/exit", "keluar"),
];

/// Buang karakter kontrol dan pembalik arah teks: isi dari model, file, atau
/// perintah tidak boleh mengendalikan terminal.
pub fn sanitize(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\n' => o.push(c),
            '\t' => o.push_str("    "),
            '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => o.push('\u{fffd}'),
            c if c.is_control() => {}
            c => o.push(c),
        }
    }
    o
}

fn cw(c: char) -> usize {
    c.width().unwrap_or(0)
}

fn sw(s: &str) -> usize {
    s.chars().map(cw).sum()
}

#[derive(Clone, PartialEq, Default)]
struct Row {
    s: String,
    w: usize,
}

impl Row {
    fn new(style: &str, text: &str, max: usize) -> Row {
        let (mut t, mut w) = (String::new(), 0);
        for c in text.chars() {
            if w + cw(c) > max {
                break;
            }
            t.push(c);
            w += cw(c);
        }
        let s = if style.is_empty() { t } else { format!("{style}{t}{RST}") };
        Row { s, w }
    }
}

type Span = (&'static str, String);

/// Bungkus per kata. Teks span harus sudah bersih dari karakter kontrol.
fn wrap(spans: &[Span], width: usize, first: Span, rest: &str) -> Vec<Row> {
    let indent = sw(&first.1).max(sw(rest));
    let max = width.saturating_sub(indent).max(4);
    let cells: Vec<(char, &'static str)> =
        spans.iter().flat_map(|(st, t)| t.chars().map(move |c| (c, *st))).collect();
    let mut rows = vec![];
    let mut i = 0;
    loop {
        let (mut j, mut w, mut brk) = (i, 0, None);
        while j < cells.len() && w + cw(cells[j].0) <= max {
            w += cw(cells[j].0);
            j += 1;
            if cells[j - 1].0 == ' ' {
                brk = Some(j);
            }
        }
        if j < cells.len() {
            if cells[j].0 != ' '
                && let Some(b) = brk
            {
                j = b;
            }
            j = j.max(i + 1);
        }
        let mut s = if rows.is_empty() {
            if first.0.is_empty() { first.1.clone() } else { format!("{}{}{RST}", first.0, first.1) }
        } else {
            rest.to_string()
        };
        let mut w = if rows.is_empty() { sw(&first.1) } else { sw(rest) };
        let mut style = "";
        for (c, st) in &cells[i..j] {
            if *st != style {
                if !style.is_empty() {
                    s.push_str(RST);
                }
                s.push_str(st);
                style = st;
            }
            s.push(*c);
            w += cw(*c);
        }
        if !style.is_empty() {
            s.push_str(RST);
        }
        rows.push(Row { s, w });
        i = j;
        if i < cells.len() && cells[i].0 == ' ' {
            i += 1;
        }
        if i >= cells.len() {
            return rows;
        }
    }
}

/// Markdown ringan per baris: judul, pagar kode (jadi garis berlabel bahasa), daftar (•), kutipan (│), garis pemisah, `kode`,
/// **tebal**. Tabel ditangani `table` (perlu semua barisnya).
fn markdown(line: &str, in_code: &mut bool) -> Vec<Span> {
    let t = line.trim_start();
    let lead = &line[..line.len() - t.len()];
    if t.starts_with("```") {
        *in_code = !*in_code;
        let lang = t.trim_start_matches('`').trim();
        let bar = if *in_code && !lang.is_empty() { format!("{lead}── {lang} ──") } else { format!("{lead}────") };
        return vec![(DIM, bar)];
    }
    if *in_code {
        return vec![(CYAN, line.into())];
    }
    if t.starts_with('#') && t.trim_start_matches('#').starts_with(' ') {
        return vec![(BOLD, t.trim_start_matches('#').trim().into())];
    }
    if t.len() >= 3 && ["-", "*", "_"].iter().any(|m| t.chars().all(|c| c.to_string() == *m)) {
        return vec![(DIM, "─".repeat(24))];
    }
    if let Some(r) = t.strip_prefix("> ").or((t == ">").then_some("")) {
        let mut v = vec![(DIM, format!("{lead}│ "))];
        v.extend(inline(r));
        return v;
    }
    for m in ["- ", "* ", "+ "] {
        if let Some(r) = t.strip_prefix(m) {
            let mut v = vec![("", format!("{lead}• "))];
            v.extend(inline(r));
            return v;
        }
    }
    inline(line)
}

/// `kode` dan **tebal** di dalam satu baris.
fn inline(line: &str) -> Vec<Span> {
    let mut v: Vec<Span> = vec![];
    let mut rest = line;
    while let Some(i) = rest.find(['`', '*']) {
        let (mark, style) = if rest[i..].starts_with("**") {
            ("**", BOLD)
        } else if rest[i..].starts_with('`') {
            ("`", CYAN)
        } else {
            ("", "")
        };
        let close = if mark.is_empty() { None } else { rest[i + mark.len()..].find(mark).filter(|n| *n > 0) };
        match close {
            Some(n) => {
                v.push(("", rest[..i].into()));
                let a = i + mark.len();
                v.push((style, rest[a..a + n].into()));
                rest = &rest[a + n + mark.len()..];
            }
            None => {
                v.push(("", rest[..i + mark.len().max(1)].into()));
                rest = &rest[i + mark.len().max(1)..];
            }
        }
    }
    v.push(("", rest.into()));
    v
}

/// Baris tabel Markdown (`| a | b |`).
fn table_line(l: &str) -> bool {
    let t = l.trim();
    t.len() > 1 && t.starts_with('|') && t[1..].contains('|')
}

/// Sel satu baris tabel: `|` di dalam `kode` atau `\|` bukan pemisah.
fn cells(l: &str) -> Vec<String> {
    let t = l.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let t = if t.ends_with('|') && !t.ends_with("\\|") { &t[..t.len() - 1] } else { t };
    let (mut out, mut cur, mut code, mut esc) = (vec![], String::new(), false, false);
    for c in t.chars() {
        if esc {
            if c != '|' {
                cur.push('\\');
            }
            cur.push(c);
            esc = false;
            continue;
        }
        match c {
            '\\' => esc = true,
            '`' => {
                code = !code;
                cur.push(c);
            }
            '|' if !code => out.push(std::mem::take(&mut cur).trim().to_string()),
            _ => cur.push(c),
        }
    }
    if esc {
        cur.push('\\');
    }
    out.push(cur.trim().to_string());
    out
}

/// Sel baris pemisah (`---`, `:--`, `--:`, `:-:`): 0 kiri, 1 tengah, 2 kanan.
fn sep_cell(c: &str) -> Option<u8> {
    let core = c.trim_start_matches(':').trim_end_matches(':');
    (!core.is_empty() && core.chars().all(|x| x == '-'))
        .then_some(match (c.starts_with(':'), c.ends_with(':')) {
            (true, true) => 1,
            (false, true) => 2,
            _ => 0,
        })
}

/// Tabel Markdown dengan garis kotak (permintaan pengguna 2026-12-06: tabel tampil mentah). Kolom selebar isinya; bila melebihi
/// `width`, kolom terlebar disempitkan dan selnya dibungkus. None: bukan tabel (baris kedua bukan pemisah) atau terlalu sempit
/// (kolom < 4): dicetak sebagai teks biasa. Baris pertama memakai `first` (penanda "● "), lainnya `rest`.
fn table(lines: &[String], width: usize, first: &str, rest: &str) -> Option<Vec<Row>> {
    let rows: Vec<Vec<String>> = lines.iter().map(|l| cells(l)).collect();
    let align: Vec<u8> = rows.get(1)?.iter().map(|c| sep_cell(c)).collect::<Option<_>>()?;
    let data: Vec<&Vec<String>> = rows.iter().skip(2).filter(|r| !r.iter().all(|c| sep_cell(c).is_some())).collect();
    let all: Vec<&Vec<String>> = std::iter::once(&rows[0]).chain(data.iter().copied()).collect();
    let n = all.iter().map(|r| r.len()).max()?.max(align.len());
    let plain = |c: &str| sw(&inline(c).into_iter().map(|x| x.1).collect::<String>());
    let mut w: Vec<usize> = (0..n).map(|j| all.iter().map(|r| r.get(j).map_or(0, |c| plain(c))).max().unwrap_or(0).max(1)).collect();
    let avail = width.saturating_sub(sw(rest) + 3 * n + 1);
    while w.iter().sum::<usize>() > avail {
        let (j, m) = w.iter().copied().enumerate().max_by_key(|x| x.1)?;
        if m <= 4 {
            return None;
        }
        w[j] = m - 1;
    }
    let border = |l: &str, m: &str, r: &str| -> String { format!("{DIM}{l}{}{r}{RST}", w.iter().map(|x| "─".repeat(x + 2)).collect::<Vec<_>>().join(m)) };
    let total = sw(rest) + w.iter().sum::<usize>() + 3 * n + 1;
    let mut out = vec![Row { s: format!("{first}{}", border("┌", "┬", "┐")), w: total }];
    for (i, r) in all.iter().enumerate() {
        let wrapped: Vec<Vec<Row>> = (0..n)
            .map(|j| {
                let mut sp = inline(r.get(j).map_or("", String::as_str));
                if i == 0 {
                    sp.iter_mut().filter(|x| x.0.is_empty()).for_each(|x| x.0 = BOLD);
                }
                if sp.iter().all(|x| x.1.is_empty()) { vec![Row::default()] } else { wrap(&sp, w[j], ("", String::new()), "") }
            })
            .collect();
        let h = wrapped.iter().map(Vec::len).max().unwrap_or(1);
        for k in 0..h {
            let mut s = format!("{rest}{DIM}│{RST}");
            for j in 0..n {
                let c = wrapped[j].get(k).cloned().unwrap_or_default();
                let pad = w[j].saturating_sub(c.w);
                let (a, b) = match align.get(j).copied().unwrap_or(0) {
                    1 => (pad / 2, pad - pad / 2),
                    2 => (pad, 0),
                    _ => (0, pad),
                };
                s += &format!(" {}{}{} {DIM}│{RST}", " ".repeat(a), c.s, " ".repeat(b));
            }
            out.push(Row { s, w: total });
        }
        if i == 0 {
            out.push(Row { s: format!("{rest}{}", border("├", "┼", "┤")), w: total });
        }
    }
    out.push(Row { s: format!("{rest}{}", border("└", "┴", "┘")), w: total });
    Some(out)
}

/// Sebagian pengelola sesi (mis. `s`) melaporkan 0x0 sebelum klien tersambung.
pub fn size((w, h): (u16, u16)) -> (usize, usize) {
    let or = |n: u16, d: usize| if n == 0 { d } else { n as usize };
    (or(w, 80).max(20), or(h, 24).max(10))
}

struct Ask {
    question: String,
    always: Option<&'static str>,
    reply: Sender<Answer>,
    sel: usize,
    since: Instant,
    /// Nomor izin untuk tombol Telegram.
    n: u64,
    guarded: bool,
}

/// Keadaan bot Telegram di UI (`tele.rs`).
struct Tele {
    out: Sender<crate::tele::Out>,
    /// Nomor izin terakhir; izin yang sudah dikirim ke Telegram.
    n: u64,
    sent: Option<u64>,
    /// Ada pesan atau file dari Telegram sejak notifikasi terakhir: giliran berikutnya selalu dilaporkan.
    active: bool,
    /// Catatan file dari Telegram untuk pesan berikutnya.
    note: Option<String>,
    /// Tool terakhir (judul dan perintah) untuk pesan izin.
    last_tool: String,
    error: Option<String>,
    /// Giliran ini menghasilkan jawaban (cuplikan diambil dari `last_answer`).
    answered: bool,
    /// Laporkan giliran yang lebih lama dari `min`; kirim izin yang belum dijawab sesudah `wait`.
    min: Duration,
    wait: Duration,
}

impl Tele {
    fn new(out: Sender<crate::tele::Out>) -> Tele {
        let secs = |k: &str, d: u64| Duration::from_secs(crate::provider::env(k).and_then(|v| v.parse().ok()).unwrap_or(d));
        Tele {
            out, n: 0, sent: None, active: false, note: None, last_tool: String::new(), error: None, answered: false,
            min: secs("LLMY_TELEGRAM_MIN", 30), wait: secs("LLMY_TELEGRAM_WAIT", 20),
        }
    }

    fn send(&self, o: crate::tele::Out) {
        let _ = self.out.send(o);
    }
}

fn label(a: Answer) -> &'static str {
    match a {
        Answer::Yes => "Ya",
        Answer::Always => "Ya, selalu",
        Answer::No => "Tidak",
    }
}

fn dur(d: Duration) -> String {
    let s = d.as_secs();
    if s < 60 { format!("{s} dtk") } else { format!("{}m {}d", s / 60, s % 60) }
}

impl Ask {
    fn options(&self) -> Vec<(Answer, &'static str)> {
        let mut v = vec![(Answer::Yes, "Ya")];
        if let Some(a) = self.always {
            v.push((Answer::Always, a));
        }
        v.push((Answer::No, "Tidak, beri arahan lain"));
        v
    }
}

struct Ui {
    w: usize,
    h: usize,
    live: Vec<Row>,
    /// Baris yang sudah dicetak permanen (2000 terakhir): digambar ulang saat ukuran layar berubah atau Ctrl+L.
    hist: std::collections::VecDeque<String>,
    cur: (usize, usize),
    drawn: bool,
    out: String,

    ed: Editor,
    busy: bool,
    started: Instant,
    queue: VecDeque<String>,
    ask: Option<Ask>,
    popup: Vec<(String, String)>,
    popup_sel: usize,
    popup_off: bool,
    files: Option<Vec<String>>,
    exit_hint: Option<Instant>,

    partial: String,
    in_text: bool,
    in_code: bool,
    /// Baris tabel Markdown yang sedang mengalir: dicetak sekaligus saat tabel selesai (lebar kolom butuh semua baris).
    table: Vec<String>,
    answer: String,
    last_answer: String,
    thought: usize,
    tool: Option<String>,
    status: (u64, u64, String, bool),

    cwd: PathBuf,
    cancel: Arc<Cancel>,
    cmd: Sender<Cmd>,
    auto: Arc<AtomicBool>,
    quit: bool,
    /// `/setup` diminta: menu dibuka oleh `main_loop`, yang memegang antrean event.
    setup: bool,
    /// Ringkasan permintaan yang sedang dikerjakan, dan judul terminal terakhir yang ditulis (None = mati).
    task: String,
    title: Option<String>,
    /// `/model` tanpa argumen: menu dibuka oleh `main_loop`.
    model_menu: bool,
    effort_menu: bool,
    /// Menu pilihan dari agent (`Agent::choose`).
    #[allow(clippy::type_complexity)]
    choose: Option<(String, Vec<(String, String)>, usize, std::sync::mpsc::Sender<Option<Option<usize>>>)>,
    secret: Option<(String, String, u32, std::sync::mpsc::Sender<Option<String>>)>,
    /// Pilihan dari pertanyaan teks model (`Ev::Choices`); `offer` = giliran selesai, tampilkan menunya.
    choices: Option<Vec<(String, String)>>,
    offer_choices: bool,
    /// Usulan skill (`belajar.rs`) siap: ditampilkan saat diam dan kotak ketik kosong. `learning`: menunya sedang diminta.
    learned: bool,
    learning: bool,
    #[allow(clippy::type_complexity)]
    question: Option<(String, Vec<(String, String)>, std::sync::mpsc::Sender<Option<Option<crate::setup::Reply>>>)>,
    /// Effort dari agent ("" = bawaan server, "auto:low", "high").
    effort: String,
    /// Alamat server model yang sedang dipakai (untuk daftar Ollama di menu `/model`).
    base: String,
    tele: Option<Tele>,
    /// Agent menunggu menu `setup::need` (kunci/bot/SearXNG yang dibutuhkan permintaan ini).
    need: Option<(crate::setup::Need, String, std::sync::mpsc::Sender<bool>)>,
    /// `/exit` sedang memperbarui memori; keluar saat agent selesai.
    exiting: bool,
    /// Sudah ada permintaan pengguna di sesi ini (syarat pembaruan memori saat `/exit`).
    asked: bool,
    /// Giliran yang sedang jalan adalah pemeriksaan `/loop` (`pantau.rs`); giliran ini berakhir galat.
    looping: bool,
    turn_err: bool,
}

/// Tombol untuk menu (`/setup`, `/model`) dari antrean event UI; event agent yang datang ditahan di `later`.
fn menu_keys<'a>(rx: &'a Receiver<Ev>, later: &'a mut Vec<Ev>) -> crate::setup::Keys<'a> {
    Box::new(move |t| loop {
        let r = match t {
            Some(t) => match rx.recv_timeout(t) {
                Err(RecvTimeoutError::Timeout) => return Ok(None),
                r => r.map_err(|_| ()),
            },
            None => rx.recv().map_err(|_| ()),
        };
        match r {
            Ok(Ev::Term(e)) => return Ok(Some(e)),
            Ok(Ev::TermClosed) | Err(_) => {
                later.push(Ev::TermClosed);
                return Err("terminal tertutup".into());
            }
            Ok(e) => later.push(e),
        }
    })
}

/// Lama dalam satu format: "45 dtk", "2:13", "1:02:13".
fn clock(secs: u64) -> String {
    match secs {
        s if s < 60 => format!("{s} dtk"),
        s if s < 3600 => format!("{}:{:02}", s / 60, s % 60),
        s => format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60),
    }
}

/// Baris panel aktivitas (sub-agent + job) paling banyak; sisanya "+N lagi".
const PANEL_MAX: usize = 6;

/// Ikon judul terminal saat bekerja, berganti tiap 250 ms (sama dengan spinner).
const FRAMES: [&str; 8] = ["✢", "✳", "✶", "✻", "✽", "✻", "✶", "✳"];

fn title_on() -> bool {
    crate::provider::env("LLMY_TITLE").as_deref() != Some("off")
}

/// Saran memasang pencarian web bila belum ada, paling sering sekali sehari (berkas penanda di folder state).
fn search_hint() -> Option<String> {
    if crate::web::search_tool().is_some() || crate::provider::env("LLMY_SEARCH_HINT").as_deref() == Some("off") {
        return None;
    }
    let f = crate::sys::state_dir()?.join("saran-cari");
    let age = std::fs::metadata(&f).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
    if age.is_some_and(|a| a < Duration::from_secs(20 * 3600)) {
        return None;
    }
    std::fs::create_dir_all(f.parent()?).ok()?;
    std::fs::write(&f, "").ok()?;
    Some(format!(
        "Pencarian web belum aktif: model tidak bisa mencari info terbaru di internet. Aktifkan gratis, tanpa kunci: {}. \
         Sembunyikan: LLMY_SEARCH_HINT=off",
        crate::web::HOW_TO_SEARCH
    ))
}

/// Konsol Windows tidak punya bracketed paste (crossterm membaca `ReadConsoleInput`): teks yang ditempel datang sebagai
/// ketikan, dan tiap baris baru sebagai tombol Enter, sehingga tempelan 33 baris terkirim sebagai 33 pesan (laporan pengguna
/// 2026-12-11). Bawaan hanya di Windows; `LLMY_PASTE_BURST=on|off`.
fn paste_burst_on() -> bool {
    match std::env::var("LLMY_PASTE_BURST").as_deref() {
        Ok("on") => true,
        Ok("off") => false,
        _ => cfg!(windows),
    }
}

/// Selisih maksimum antarketikan dalam satu rentetan. Ketikan manusia (juga tombol yang ditahan, ±30 ms) lebih lambat.
const BURST_GAP: Duration = Duration::from_millis(8);

/// Membaca ketikan yang langsung menyusul `first`, lalu menyatukannya bila itu tempelan (`paste_burst`).
fn burst_read(first: Event) -> Vec<Event> {
    let mut evs = vec![first];
    while evs.len() < 400_000 && event::poll(BURST_GAP).unwrap_or(false) {
        match event::read() {
            Ok(e) => evs.push(e),
            Err(_) => break,
        }
    }
    paste_burst(evs)
}

/// Rentetan tombol yang semuanya teks (huruf, Enter, Tab) dan memuat baris baru sebelum ketikan terakhirnya dianggap tempelan:
/// jadi satu `Event::Paste`, Enter menjadi baris baru, tidak mengirim. Enter yang hanya di ujung (ketikan otomatis `teks\r`)
/// tetap Enter. Rentetan berisi tombol lain (panah, Ctrl+...) dikembalikan apa adanya.
fn paste_burst(evs: Vec<Event>) -> Vec<Event> {
    let mut text = String::new();
    for e in &evs {
        let Event::Key(k) = e else { return evs };
        if k.kind == KeyEventKind::Release {
            continue;
        }
        let (ctrl, alt) = (k.modifiers.contains(KeyModifiers::CONTROL), k.modifiers.contains(KeyModifiers::ALT));
        match k.code {
            // Enter = `\r`; `\n` sesudahnya (CRLF dari clipboard Windows) bukan baris kedua.
            KeyCode::Enter if !alt && !ctrl => text.push('\r'),
            KeyCode::Tab => text.push('\t'),
            // Ctrl+J = baris baru di editor. AltGr di Windows = Ctrl+Alt: hurufnya teks biasa.
            KeyCode::Char('j') if ctrl && !alt => text.push('\n'),
            KeyCode::Char(c) if ctrl == alt => text.push(c),
            _ => return evs,
        }
    }
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let body = text.trim_end_matches('\n');
    if text.chars().count() < 2 || !body.contains('\n') {
        return evs;
    }
    vec![Event::Paste(text)]
}

pub fn restore() {
    let _ = execute!(io::stdout(), event::DisableBracketedPaste);
    let _ = terminal::disable_raw_mode();
    if title_on() {
        // Judul asli dipulihkan (XTWINOPS pop); di Windows dikosongkan agar kembali ke judul bawaan.
        if cfg!(windows) {
            let _ = execute!(io::stdout(), terminal::SetTitle(""));
        } else {
            print!("\x1b[23;0t");
        }
    }
    print!("{RST}\x1b[?25h\r\n");
    let _ = io::stdout().flush();
}

pub fn run(cwd: PathBuf, cancel: Arc<Cancel>, tx: Sender<Ev>, rx: Receiver<Ev>, cmd: Sender<Cmd>, auto: Arc<AtomicBool>) -> io::Result<()> {
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |i| {
        restore();
        hook(i);
    }));
    terminal::enable_raw_mode()?;
    // Di konsol Windows lama bisa tidak didukung; tempel tetap jalan sebagai ketikan.
    let _ = execute!(io::stdout(), event::EnableBracketedPaste);
    let tele = crate::tele::configured().map(|(bot, chat)| {
        crate::tele::listen(bot.clone(), chat, cwd.clone(), tx.clone());
        Tele::new(crate::tele::outbox(bot, chat))
    });
    std::thread::spawn(move || {
        let burst = paste_burst_on();
        while let Ok(e) = event::read() {
            let evs = if burst && matches!(e, Event::Key(_)) { burst_read(e) } else { vec![e] };
            for e in evs {
                if tx.send(Ev::Term(e)).is_err() {
                    return;
                }
            }
        }
        let _ = tx.send(Ev::TermClosed);
    });
    let (w, h) = size(terminal::size().unwrap_or((0, 0)));
    let mut ui = Ui {
        w, h, live: vec![], hist: Default::default(), cur: (0, 0), drawn: false, out: String::new(),
        ed: Editor::default(), busy: false, started: Instant::now(), queue: VecDeque::new(), ask: None,
        popup: vec![], popup_sel: 0, popup_off: false, files: None, exit_hint: None,
        partial: String::new(), in_text: false, in_code: false, table: vec![], answer: String::new(), last_answer: String::new(),
        thought: 0, tool: None, status: (0, 1, String::new(), false),
        cwd, cancel: cancel.clone(), cmd, auto, quit: false, setup: false, task: String::new(),
        title: title_on().then(String::new), model_menu: false, effort_menu: false, choose: None, question: None, secret: None, choices: None, offer_choices: false, learned: false, learning: false, effort: String::new(), base: String::new(), tele, need: None, exiting: false, asked: false, looping: false, turn_err: false,
    };
    if ui.title.is_some() && !cfg!(windows) {
        // Simpan judul asli (XTWINOPS push) agar bisa dipulihkan saat keluar.
        print!("\x1b[22;0t");
    }
    ui.intro();
    let r = ui.main_loop(rx);
    cancel.cancel();
    // Terminal yang tidak lagi dibaca (server `s` mati, master pty bocor ke llmy) membuat tulisan penutup tertahan
    // selamanya; jalur sinyal sudah dibatasi 0,5 dtk, jalur keluar biasa juga: sesudah 1 dtk keluar paksa.
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(1));
        crate::job::stop_all();
        crate::desktop::stop_jiggle();
        std::process::exit(0);
    });
    ui.erase();
    let r = r.and(ui.flush());
    restore();
    r
}

impl Ui {
    fn main_loop(&mut self, rx: Receiver<Ev>) -> io::Result<()> {
        self.render()?;
        while !self.quit {
            // Spinner sekali per detik: `s` mencatat setiap byte ke log, dan ekor log diputar ulang saat menempel lagi
            // (4x per detik = 3,2 KB/dtk saat bekerja, 2026-12-04).
            let mut tick = if self.busy || self.exit_hint.is_some() { 1000 } else { 3_600_000 };
            // `/loop`: bangun saat jatuh tempo; hitung mundur di footer per menit.
            if !self.busy && let Some(l) = crate::pantau::left() {
                tick = tick.min(l.as_millis() as u64 + 20).min(60_000);
            }
            match rx.recv_timeout(Duration::from_millis(tick)) {
                Ok(e) => {
                    self.event(e);
                    while let Ok(e) = rx.try_recv() {
                        self.event(e);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            self.tele_tick();
            if std::mem::take(&mut self.setup) {
                self.run_setup(&rx)?;
            }
            if std::mem::take(&mut self.model_menu) {
                self.run_model_menu(&rx)?;
            }
            if std::mem::take(&mut self.effort_menu) {
                self.run_effort_menu(&rx)?;
            }
            if let Some(n) = self.need.take() {
                self.run_need(&rx, n)?;
            }
            if let Some(c) = self.choose.take() {
                self.run_choose(&rx, c)?;
            }
            if let Some(q) = self.question.take() {
                self.run_question(&rx, q)?;
            }
            if let Some(p) = self.secret.take() {
                self.run_secret(&rx, p)?;
            }
            if std::mem::take(&mut self.offer_choices)
                && let Some(o) = self.choices.take()
            {
                self.run_choices(&rx, o)?;
            }
            if self.learned && !self.busy && !self.exiting && !self.quit && self.choices.is_none() && self.ed.buf.is_empty()
                && !self.tele.as_ref().is_some_and(|t| t.active)
            {
                self.learned = false;
                self.start(Cmd::Learned);
                self.learning = true;
            }
            if self.exit_hint.is_some_and(|t| t.elapsed() > Duration::from_secs(2)) {
                self.exit_hint = None;
            }
            self.loop_tick();
            self.render()?;
            self.set_title();
        }
        Ok(())
    }

    /// Judul tab terminal: ikon beranimasi dan apa yang sedang dikerjakan; ditulis hanya bila berubah.
    fn set_title(&mut self) {
        let Some(last) = &self.title else { return };
        let folder = self.cwd.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        let t = if self.ask.is_some() {
            "✋ llmy · menunggu izin".to_string()
        } else if self.busy {
            let i = self.started.elapsed().as_secs() as usize % FRAMES.len();
            let what = self.tool.clone().filter(|t| !t.is_empty()).unwrap_or_else(|| self.task.clone());
            format!("{} llmy · {}", FRAMES[i], what)
        } else {
            format!("llmy · {folder}")
        };
        let t: String = sanitize(&t).replace(['\n', '\r', '\x07'], " ").chars().take(80).collect();
        if *last != t {
            let _ = execute!(io::stdout(), terminal::SetTitle(&t));
            self.title = Some(t);
        }
    }

    // ---- gambar ----

    /// Hapus area bawah; setelah ini kursor di kolom 0 tempat area itu mulai.
    fn erase(&mut self) {
        if !self.drawn {
            return;
        }
        // Setelah terminal menyempit, baris lama bisa membungkus jadi beberapa baris.
        let up: usize = self.live[..self.cur.0].iter().map(|r| r.w.saturating_sub(1) / self.w).sum::<usize>()
            + self.cur.0 + self.cur.1 / self.w;
        self.out.push('\r');
        if up > 0 {
            self.out += &format!("\x1b[{up}A");
        }
        self.out += "\x1b[J";
        self.drawn = false;
    }

    /// Cetak permanen ke atas area bawah.
    fn print(&mut self, rows: Vec<Row>) {
        self.erase();
        for r in rows {
            self.out += &r.s;
            self.out += "\r\n";
            if self.hist.len() >= 2000 {
                self.hist.pop_front();
            }
            self.hist.push_back(r.s);
        }
    }

    /// Bersihkan layar dan gambar ulang baris terakhir yang muat, lalu area bawah (ukuran berubah, Ctrl+L, menempel lagi ke `s`).
    fn repaint(&mut self) {
        self.out += "\x1b[2J\x1b[H";
        let keep = self.h.saturating_sub(self.live.len().max(4) + 1);
        let from = self.hist.len().saturating_sub(keep);
        let rows: Vec<String> = self.hist.iter().skip(from).cloned().collect();
        for r in rows {
            self.out += &r;
            self.out += "\r\n";
        }
        self.drawn = false;
    }

    fn blank(&mut self) {
        self.print(vec![Row::default()]);
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.out.is_empty() {
            return Ok(());
        }
        let s = format!("\x1b[?2026h{}\x1b[?2026l", self.out);
        self.out.clear();
        let mut o = io::stdout().lock();
        o.write_all(s.as_bytes())?;
        o.flush()
    }

    fn render(&mut self) -> io::Result<()> {
        let (rows, cur) = self.compose();
        if self.drawn && rows == self.live && cur == self.cur {
            return self.flush();
        }
        // Hanya satu baris berubah (spinner, detik): tulis ulang baris itu saja, tanpa baris baru di log `s`.
        if self.drawn && cur == self.cur && rows.len() == self.live.len() {
            let diff: Vec<usize> = (0..rows.len()).filter(|i| rows[*i] != self.live[*i]).collect();
            if let [i] = diff[..]
                && rows[i].w < self.w
                && self.live[i].w < self.w
            {
                let d = i as isize - cur.0 as isize;
                self.out.push('\r');
                match d.cmp(&0) {
                    std::cmp::Ordering::Less => self.out += &format!("\x1b[{}A", -d),
                    std::cmp::Ordering::Greater => self.out += &format!("\x1b[{d}B"),
                    std::cmp::Ordering::Equal => {}
                }
                self.out += "\x1b[2K";
                self.out += &rows[i].s;
                self.out.push('\r');
                match d.cmp(&0) {
                    std::cmp::Ordering::Less => self.out += &format!("\x1b[{}B", -d),
                    std::cmp::Ordering::Greater => self.out += &format!("\x1b[{d}A"),
                    std::cmp::Ordering::Equal => {}
                }
                if cur.1 > 0 {
                    self.out += &format!("\x1b[{}C", cur.1);
                }
                self.live = rows;
                return self.flush();
            }
        }
        self.erase();
        for (i, r) in rows.iter().enumerate() {
            if i > 0 {
                self.out += "\r\n";
            }
            self.out += &r.s;
        }
        let up = rows.len() - 1 - cur.0;
        self.out.push('\r');
        if up > 0 {
            self.out += &format!("\x1b[{up}A");
        }
        if cur.1 > 0 {
            self.out += &format!("\x1b[{}C", cur.1);
        }
        self.live = rows;
        self.cur = cur;
        self.drawn = true;
        self.flush()
    }

    fn compose(&self) -> (Vec<Row>, (usize, usize)) {
        let w = self.w - 1;
        let mut top: Vec<Row> = vec![];
        // Tabel yang belum selesai tampil apa adanya (redup) di area bawah sampai bisa digambar.
        for l in &self.table {
            top.extend(wrap(&[(DIM, l.clone())], w, ("", "  ".into()), "  "));
        }
        if !self.partial.is_empty() {
            let mut code = self.in_code;
            let first = if self.in_text { "  " } else { "● " };
            top.extend(wrap(&markdown(&self.partial, &mut code), w, ("", first.into()), "  "));
        }
        if self.busy && self.ask.is_none() {
            top.push(Row::default());
            // Panel aktivitas (pengguna 2026-12-22): sub-agent yang bekerja dan job shell latar, satu baris masing-masing.
            let (subs, jobs) = (crate::aktif::subs(), crate::job::overview());
            for r in crate::aktif::rows(&subs, &jobs, PANEL_MAX) {
                top.push(Row::new(CYAN, &sanitize(&r), w));
            }
            let many = crate::aktif::counts(subs.len(), jobs.len());
            let t = self.started.elapsed();
            let spin = SPIN[t.as_secs() as usize % SPIN.len()];
            // Perintah yang berjalan lama: lama berjalan di samping namanya dan baris keluaran terakhirnya (progres render,
            // build); total giliran diberi label agar tidak tertukar (2026-12-04, permintaan pengguna).
            let live = self.tool.as_ref().and(crate::job::live()).filter(|(secs, _)| *secs >= 5);
            let what = match &self.tool {
                Some(t) => match &live {
                    Some((secs, line)) if line.is_empty() => format!("{t} {}", clock(*secs)),
                    Some((secs, line)) => format!("{t} {} · {}", clock(*secs), sanitize(line)),
                    None => t.clone(),
                },
                // Server model diam: siapa yang ditunggu, berapa lama, percobaan ke berapa (bisa dilaporkan).
                None if crate::http::idle_secs() >= 10 && crate::provider::waiting().is_some() => {
                    let (m, a) = crate::provider::waiting().unwrap_or_default();
                    let n = if a > 0 { format!(" · percobaan {}/{}", a + 1, crate::provider::RETRIES + 1) } else { String::new() };
                    format!("Menunggu {m}: {} tanpa balasan{n}", clock(crate::http::idle_secs()))
                }
                None if self.thought > 0 && self.answer.is_empty() => format!("Berpikir ({} token)", self.thought),
                None if crate::provider::waiting().is_some() => "Model menulis".into(),
                None => "Bekerja".into(),
            };
            let line = if live.is_some() {
                format!("{spin} {what} · total {}{many} · Esc untuk berhenti", clock(t.as_secs()))
            } else {
                format!("{spin} {what}… {}{many} · Esc untuk berhenti", clock(t.as_secs()))
            };
            top.push(Row::new(YELLOW, &line, w));
        }
        for q in self.queue.iter().take(3) {
            top.push(Row::new(DIM, &format!("  antre: {}", q.replace('\n', " ")), w));
        }

        let (mut bottom, cur) = if let Some(a) = &self.ask {
            let mut v = vec![Row::default()];
            v.extend(wrap(&[(BOLD, sanitize(&a.question))], w, ("", "  ".into()), "  "));
            let mut at = 0;
            for (i, (_, l)) in a.options().iter().enumerate() {
                let on = i == a.sel;
                if on {
                    at = v.len();
                }
                let m = if on { "›" } else { " " };
                v.push(Row::new(if on { CYAN } else { "" }, &format!("  {m} {}. {l}", i + 1), w));
            }
            v.push(Row::new(DIM, "  ↑/↓ pilih · Enter · Esc = tidak", w));
            (v, (at, 2))
        } else {
            let (mut v, cur) = self.input_box(w);
            if self.popup.is_empty() {
                v.push(self.footer(w));
            } else {
                let from = self.popup_sel.saturating_sub(7);
                for (i, (k, d)) in self.popup.iter().enumerate().skip(from).take(COMMANDS.len()) {
                    let on = i == self.popup_sel;
                    let m = if on { "›" } else { " " };
                    v.push(Row::new(if on { CYAN } else { DIM }, &format!(" {m} {k}  {d}"), w));
                }
            }
            (v, cur)
        };

        // Area bawah tak boleh melebihi layar: baris yang tergulung tak bisa dihapus.
        let room = (self.h - 1).saturating_sub(bottom.len());
        if top.len() > room {
            top.drain(..top.len() - room);
        }
        let n = top.len();
        top.append(&mut bottom);
        (top, (cur.0 + n, cur.1))
    }

    fn input_box(&self, w: usize) -> (Vec<Row>, (usize, usize)) {
        let inner = w - 6;
        // Pecah jadi baris visual sambil melacak kursor.
        let mut lines = vec![(String::new(), 0usize)];
        let mut cur = (0, 0);
        for (i, &c) in self.ed.buf.iter().enumerate() {
            if c != '\n' && lines.last().unwrap().1 + cw(c) > inner {
                lines.push((String::new(), 0));
            }
            if i == self.ed.cur {
                cur = (lines.len() - 1, lines.last().unwrap().1);
            }
            if c == '\n' {
                lines.push((String::new(), 0));
            } else {
                let l = lines.last_mut().unwrap();
                l.0.push(c);
                l.1 += cw(c);
            }
        }
        if self.ed.cur == self.ed.buf.len() {
            cur = (lines.len() - 1, lines.last().unwrap().1);
        }
        let vis = 8.min(self.h.saturating_sub(6)).max(1);
        let from = (cur.0 + 1).saturating_sub(vis);
        let mut v = vec![Row::new(DIM, &format!("╭{}╮", "─".repeat(w - 2)), w)];
        for (i, (l, lw)) in lines.iter().enumerate().skip(from).take(vis) {
            let p = if i == 0 { "›" } else { " " };
            let pad = " ".repeat(inner - lw.min(&inner) + 1);
            v.push(Row { s: format!("{DIM}│{RST} {p} {l}{pad}{DIM}│{RST}"), w });
        }
        v.push(Row::new(DIM, &format!("╰{}╯", "─".repeat(w - 2)), w));
        (v, (1 + cur.0 - from, 4 + cur.1))
    }

    fn footer(&self, w: usize) -> Row {
        if self.exit_hint.is_some() {
            return Row::new(YELLOW, "  Ctrl-C sekali lagi untuk keluar", w);
        }
        let k = |n: u64| if n < 1000 { n.to_string() } else { format!("{:.1}k", n as f64 / 1000.0) };
        let (t, c, m, th) = &self.status;
        let th = match (*th, self.effort.as_str()) {
            (_, e) if e.starts_with("auto") => format!(" · effort {e}"),
            (true, "") => " · thinking".to_string(),
            (true, e) => format!(" · thinking · effort {e}"),
            (false, "") => String::new(),
            (false, e) => format!(" · effort {e}"),
        };
        // Job shell yang masih jalan di latar sesudah giliran selesai tetap terlihat.
        let jobs = if self.busy { 0 } else { crate::job::running().len() };
        let lp = if jobs > 0 { format!(" · {jobs} job latar") } else { String::new() };
        let lp = lp + &match crate::pantau::left() {
            Some(_) if self.busy && self.looping => " · ⟳ memeriksa".to_string(),
            Some(l) => format!(" · ⟳ {}", crate::pantau::eta(l)),
            None => String::new(),
        };
        if self.auto.load(Ordering::Relaxed) {
            return Row::new(YELLOW, &sanitize(&format!("  {m}{th} · {}/{}{lp} · auto (Shift+Tab) · /help", k(*t), k(*c))), w);
        }
        Row::new(DIM, &sanitize(&format!("  {m}{th} · {}/{}{lp} · /help", k(*t), k(*c))), w)
    }

    // ---- isi ----

    fn intro(&mut self) {
        let w = self.w - 1;
        let v = crate::VERSION;
        // `\\?\` dari canonicalize di Windows tidak berguna bagi pembaca.
        let dir = sanitize(self.cwd.display().to_string().trim_start_matches(r"\\?\"));
        self.print(vec![
            Row::default(),
            Row::new(BOLD, &format!("  llmy {v}"), w),
            Row::new(DIM, &format!("  {dir}"), w),
        ]);
        self.blank();
        if let Some(h) = search_hint() {
            self.lines(YELLOW, "  ", &h);
        }
        match crate::proxy::summary() {
            Some(Ok(p)) => self.lines(DIM, "  ", &sanitize(&p)),
            Some(Err(e)) => self.lines(YELLOW, "  ", &sanitize(&e)),
            None => {}
        }
        if self.tele.is_some() {
            self.lines(DIM, "  ", "Telegram aktif: laporan giliran dan izin dikirim ke bot; pesan dan file dari bot diterima di sini.");
        }
    }

    fn folder(&self) -> String {
        self.cwd.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()
    }

    /// Izin yang belum dijawab di terminal dikirim ke Telegram (langsung bila pengguna sedang memakai Telegram).
    fn tele_tick(&mut self) {
        let folder = self.folder();
        let (Some(t), Some(a)) = (&mut self.tele, &self.ask) else { return };
        if t.sent == Some(a.n) || (!t.active && a.since.elapsed() < t.wait) {
            return;
        }
        t.sent = Some(a.n);
        let mut text = format!("✋ llmy · {folder} · menunggu izin\n{}", a.question);
        if !t.last_tool.is_empty() {
            text += &format!("\n\n{}", t.last_tool);
        }
        if a.guarded {
            text += "\n\nPath yang dijaga: jawab di terminal.";
        }
        t.send(crate::tele::Out::Ask { n: a.n, text, buttons: crate::tele::ask_buttons(a.n, a.always, a.guarded) });
    }

    /// Laporan akhir giliran ke Telegram: selalu bila pengguna memakai Telegram, selain itu bila giliran lama.
    fn tele_done(&mut self) {
        let (folder, took, task) = (self.folder(), self.started.elapsed(), self.task.clone());
        let Some(t) = &mut self.tele else { return };
        if !t.active && took < t.min {
            t.error = None;
            return;
        }
        t.active = false;
        let text = match t.error.take() {
            Some(e) => format!("⚠ llmy · {folder} · berhenti ({})\n› {task}\n\n{e}", dur(took)),
            None => {
                let a = if t.answered { self.last_answer.trim() } else { "" };
                let mut snip: String = a.chars().take(500).collect();
                if a.chars().count() > 500 {
                    snip += "…";
                }
                format!("✅ llmy · {folder} · selesai ({})\n› {task}{}", dur(took), if snip.is_empty() { String::new() } else { format!("\n\n{snip}") })
            }
        };
        t.send(crate::tele::Out::Text(text));
    }

    /// `/loop`: kirim pemeriksaan yang jatuh tempo bila llmy diam (tidak bekerja, tidak ada izin/menu yang menunggu).
    fn loop_tick(&mut self) {
        if self.busy || self.exiting || self.quit || self.ask.is_some() {
            return;
        }
        let Some((n, msg)) = crate::pantau::fire() else { return };
        let prompt = crate::pantau::info().map(|i| i.1).unwrap_or_default();
        let first: String = prompt.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim().chars().take(60).collect();
        self.lines(CYAN, "⟳ ", &format!("/loop #{n}: {first}"));
        self.start(Cmd::User(msg));
        self.looping = true;
        self.task = format!("/loop #{n}");
    }

    /// Sesudah pemeriksaan `/loop`: jadwal berikutnya, atau berakhir (dikabarkan juga ke Telegram bila bot terpasang).
    /// Laporan Telegram per giliran (`tele_done`) tidak dikirim untuk pemeriksaan: model yang mengabari bila ada kabar.
    fn loop_done(&mut self) {
        use crate::pantau::After;
        match crate::pantau::after_turn(self.turn_err) {
            Some(After::Next(d)) => self.lines(DIM, "⟳ ", &format!("pemeriksaan berikutnya dalam {} · /loop stop untuk berhenti", crate::pantau::human(d))),
            Some(After::Ended(r)) => {
                self.lines(YELLOW, "⟳ ", &format!("/loop berakhir: {r}"));
                let a = self.last_answer.trim();
                let mut snip: String = a.chars().take(500).collect();
                if a.chars().count() > 500 {
                    snip += "…";
                }
                let text = format!("⟳ llmy · {} · /loop berakhir: {r}{}", self.folder(), if snip.is_empty() { String::new() } else { format!("\n\n{snip}") });
                self.tsend(crate::tele::Out::Text(text));
            }
            None => {}
        }
    }

    /// `/loop [interval] <permintaan>`, `/loop` (status), `/loop stop`.
    fn loop_command(&mut self, arg: &str) {
        use crate::pantau;
        let a = arg.trim();
        if a.is_empty() {
            let m = match (pantau::info(), pantau::left()) {
                (Some((every, prompt, n)), Some(l)) => format!(
                    "/loop aktif: {} · {n} pemeriksaan · berikutnya dalam {}\n› {}\n/loop stop untuk berhenti",
                    every.map_or("jeda dipilih model".into(), |e| format!("tiap {}", pantau::human(e))),
                    pantau::eta(l),
                    prompt.chars().take(200).collect::<String>()
                ),
                _ => "Tidak ada /loop yang berjalan. Pakai: /loop [interval] <permintaan>, mis. /loop 30m cek build, kabari kalau selesai".into(),
            };
            return self.lines(DIM, "  ", &m);
        }
        if matches!(a, "stop" | "off" | "berhenti" | "henti") {
            let m = if pantau::stop().is_some() { "/loop dihentikan." } else { "Tidak ada /loop yang berjalan." };
            return self.lines(DIM, "⟳ ", m);
        }
        match pantau::parse(a) {
            Ok((every, prompt)) => {
                let again = pantau::active();
                pantau::start(prompt, every);
                let how = every.map_or("jeda berikutnya dipilih model (bawaan 20 mnt)".into(), |e| format!("tiap {}", pantau::human(Duration::from_secs(e))));
                let m = format!("/loop {}: pemeriksaan pertama sekarang, lalu {how}. Selama llmy terbuka; /loop stop untuk berhenti.", if again { "diganti" } else { "aktif" });
                self.lines(CYAN, "⟳ ", &m);
            }
            Err(e) => self.lines(DIM, "  ", &e),
        }
    }

    fn tsend(&self, o: crate::tele::Out) {
        if let Some(t) = &self.tele {
            t.send(o);
        }
    }

    fn tele_event(&mut self, i: crate::tele::In) {
        use crate::tele::{In, Out};
        let Some(t) = &mut self.tele else { return };
        match i {
            In::Answer(n, a, cb) => {
                if self.ask.as_ref().is_some_and(|q| q.n == n && !q.guarded) {
                    t.sent = None;
                    self.tsend(Out::Callback { id: cb, text: "Diterima".into() });
                    self.tsend(Out::Resolve { n, text: format!("Izin dijawab lewat Telegram: {}", label(a)) });
                    self.lines(DIM, "  ", &format!("Izin dijawab lewat Telegram: {}", label(a)));
                    self.answer_ask(a);
                } else {
                    self.tsend(Out::Callback { id: cb, text: "Sudah tidak berlaku".into() });
                }
            }
            In::Text(s) if s.starts_with('/') => {
                self.tsend(Out::Text("Perintah / hanya dari terminal. Kirim /stop untuk menghentikan giliran.".into()));
            }
            In::Text(s) => {
                t.active = true;
                if self.busy {
                    self.tsend(Out::Text("Diantrekan: dikerjakan sesudah giliran ini.".into()));
                }
                self.lines(DIM, "  ", "Pesan dari Telegram:");
                self.submit(s);
            }
            In::File { path, caption } => {
                t.active = true;
                let note = format!("(File dari Telegram: {path})");
                t.note = Some(match t.note.take() {
                    Some(n) => format!("{n}\n{note}"),
                    None => note,
                });
                if caption.is_empty() {
                    self.tsend(Out::Text(format!("Tersimpan di {path}. Kirim pesan untuk memakainya.")));
                    self.lines(DIM, "  ", &format!("File dari Telegram: {path} (disertakan ke pesan berikutnya)"));
                } else {
                    self.lines(DIM, "  ", &format!("File dari Telegram: {path}"));
                    self.submit(caption);
                }
            }
            In::Stop if self.busy => {
                self.tsend(Out::Text("Dihentikan.".into()));
                self.stop();
            }
            In::Stop => self.tsend(Out::Text("Tidak ada giliran yang berjalan.".into())),
            In::Note(s) => self.lines(YELLOW, "  ", &s),
        }
    }

    fn lines(&mut self, style: &'static str, first: &str, text: &str) {
        let mut rows = vec![];
        for (i, l) in sanitize(text).lines().enumerate() {
            let f = if i == 0 { first.to_string() } else { " ".repeat(sw(first)) };
            rows.extend(wrap(&[(style, l.into())], self.w - 1, (style, f), &" ".repeat(sw(first))));
        }
        self.print(rows);
        self.blank();
    }

    fn text(&mut self, s: &str) {
        self.answer.push_str(s);
        self.partial.push_str(&sanitize(s));
        if !self.in_text {
            let t = self.partial.trim_start().to_string();
            self.partial = t;
        }
        while let Some(i) = self.partial.find('\n') {
            let l: String = self.partial.drain(..=i).collect();
            self.commit(l.trim_end());
        }
    }

    fn commit(&mut self, l: &str) {
        if !self.in_code && table_line(l) {
            self.table.push(l.to_string());
            return;
        }
        self.flush_table();
        self.commit_line(l);
    }

    /// Tabel yang tertahan: digambar dengan garis kotak, atau sebagai baris biasa bila bukan tabel / terlalu sempit.
    fn flush_table(&mut self) {
        if self.table.is_empty() {
            return;
        }
        let lines = std::mem::take(&mut self.table);
        let first = if self.in_text { "  " } else { "● " };
        match table(&lines, self.w - 1, first, "  ") {
            Some(rows) => {
                self.in_text = true;
                self.print(rows);
            }
            None => lines.iter().for_each(|l| self.commit_line(l)),
        }
    }

    fn commit_line(&mut self, l: &str) {
        let first = if self.in_text { "  " } else { "● " };
        self.in_text = true;
        let spans = markdown(l, &mut self.in_code);
        let rows = wrap(&spans, self.w - 1, ("", first.into()), "  ");
        self.print(rows);
    }

    fn end_text(&mut self) {
        let l = std::mem::take(&mut self.partial);
        if !l.trim().is_empty() {
            self.commit(l.trim_end());
        }
        self.flush_table();
        if self.in_text {
            self.blank();
        }
        if !self.answer.trim().is_empty() {
            self.last_answer = std::mem::take(&mut self.answer);
            if let Some(t) = &mut self.tele {
                t.answered = true;
            }
        }
        self.answer.clear();
        self.in_text = false;
        self.in_code = false;
        self.thought = 0;
    }

    fn event(&mut self, e: Ev) {
        match e {
            Ev::Term(Event::Key(k)) if k.kind != KeyEventKind::Release => self.key(k),
            Ev::Term(Event::Paste(s)) if self.ask.is_none() => {
                self.ed.insert(&s);
                self.refresh_popup();
            }
            Ev::Term(Event::Resize(w, h)) => {
                (self.w, self.h) = size((w, h));
                self.repaint();
            }
            Ev::Term(_) => {}
            Ev::TermClosed => self.quit = true,
            Ev::Text(s) => self.text(&s),
            Ev::Think(n) => self.thought = n,
            Ev::User(s) => self.lines(DIM, "› ", &s),
            Ev::EndText => self.end_text(),
            Ev::Work(s) => self.tool = Some(s.into()),
            Ev::Tool { title, detail } => {
                self.end_text();
                if let Some(t) = &mut self.tele {
                    let cmd: Vec<&str> = detail.iter().filter(|d| d.0 == '$').map(|d| d.2.as_str()).collect();
                    t.last_tool = format!("{title}\n{}", cmd.join("\n")).trim().chars().take(1500).collect();
                }
                let title = sanitize(&title);
                let w = self.w - 1;
                let mut rows = wrap(&[(BOLD, title.clone())], w, (CYAN, "● ".into()), "  ");
                for (c, n, l) in detail {
                    let st = match c {
                        '-' => RED,
                        '+' => GREEN,
                        '$' => "",
                        _ => DIM,
                    };
                    let f = if n > 0 { format!("  {n:>4} {c} ") } else { format!("  {c} ") };
                    let rest = " ".repeat(sw(&f));
                    rows.extend(wrap(&[(st, sanitize(&l))], w, (DIM, f), &rest));
                }
                self.print(rows);
                self.tool = Some(title);
                self.files = None;
            }
            Ev::ToolDone { ok, summary } => {
                self.tool = None;
                let st = if ok { DIM } else { RED };
                let first = if ok { "  └ " } else { "  ✗ " };
                self.lines(st, first, &summary);
            }
            Ev::Ask { question, always, guarded, reply } => {
                let n = self.tele.as_mut().map_or(0, |t| {
                    t.n += 1;
                    t.n
                });
                self.ask = Some(Ask { question, always, reply, sel: 0, since: Instant::now(), n, guarded });
            }
            Ev::Status { tokens, ctx, model, think, base, effort } => {
                self.status = (tokens, ctx, model, think);
                (self.base, self.effort) = (base, effort);
            }
            Ev::Info(s) => {
                self.end_text();
                self.tool = None;
                self.lines(DIM, "  ", &s);
            }
            Ev::Report { text, url, asked } => {
                self.end_text();
                self.tool = None;
                let bot = crate::lapor::bot();
                if asked {
                    self.lines(DIM, "  ", &format!("Laporan untuk @{bot}:\n{text}"));
                }
                // Tautan OSC 8 (label pendek bisa diklik); URL utuh terlalu panjang untuk dibungkus baris.
                self.erase();
                self.out += &format!("  \x1b]8;;{url}\x1b\\{BOLD}→ Kirim laporan ke @{bot}{RST}\x1b]8;;\x1b\\\r\n");
                let mut how = if asked {
                    // Terminal tanpa OSC 8: URL juga disalin ke clipboard.
                    self.out += &format!("\x1b]52;c;{}\x07", base64(url.as_bytes()));
                    "Klik tautan di atas (Ctrl+klik), atau tempel dari clipboard ke browser.".to_string()
                } else {
                    "Ada masalah? Klik tautan di atas untuk melapor; isinya terisi di Telegram dan Anda yang menekan kirim. /lapor <catatan> menambah keterangan.".to_string()
                };
                if let Some(t) = &self.tele {
                    t.send(crate::tele::Out::Link { text: format!("Laporan bug llmy siap dikirim:\n\n{text}"), label: format!("Kirim ke @{bot}"), url: url.clone() });
                    how += " Juga dikirim ke Telegram Anda sebagai tombol.";
                }
                self.lines(DIM, "  ", &how);
            }
            Ev::Error(s) => {
                self.end_text();
                self.turn_err = true;
                if let Some(t) = &mut self.tele
                    && self.busy
                {
                    t.error = Some(s.chars().take(1000).collect());
                }
                self.lines(RED, "✗ ", &s);
            }
            Ev::Need { need, why, reply } => self.need = Some((need, why, reply)),
            Ev::Choose { title, items, start, reply } => self.choose = Some((title, items, start, reply)),
            Ev::Choices(o) => self.choices = Some(o),
            Ev::Learned => self.learned = true,
            Ev::Secret { prompt, cmd, attempt, reply } => self.secret = Some((prompt, cmd, attempt, reply)),
            Ev::Question { question, options, reply } => self.question = Some((question, options, reply)),
            Ev::OpenSetup => self.setup = true,
            Ev::Tele(i) => self.tele_event(i),
            Ev::Done if self.exiting => {
                self.end_text();
                self.busy = false;
                self.quit = true;
            }
            // Hanya untuk -p (agent tidak mengirimnya di mode interaktif).
            Ev::Summary(_) => {}
            Ev::Done => {
                self.end_text();
                if !std::mem::take(&mut self.looping) {
                    self.tele_done();
                } else {
                    self.loop_done();
                }
                self.busy = false;
                self.tool = None;
                if let Some(q) = self.queue.pop_front() {
                    self.choices = None;
                    self.submit(q);
                } else if self.choices.is_some() && !self.tele.as_ref().is_some_and(|t| t.active) && self.ed.buf.is_empty() {
                    self.offer_choices = true;
                } else {
                    self.choices = None;
                }
            }
        }
    }

    // ---- input ----

    fn start(&mut self, c: Cmd) {
        if matches!(c, Cmd::User(_)) {
            self.asked = true;
        }
        self.task = match &c {
            Cmd::User(t) => t.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim().chars().take(48).collect(),
            _ => "perintah".into(),
        };
        if let Some(t) = &mut self.tele {
            t.error = None;
            t.answered = false;
        }
        self.looping = false;
        self.learning = false;
        self.turn_err = false;
        // Reset di sini, bukan di thread agent, supaya Esc tepat setelah Enter tidak hilang.
        self.cancel.reset();
        self.busy = true;
        self.started = Instant::now();
        let _ = self.cmd.send(c);
    }

    /// Berlaku seketika, juga di tengah giliran: agent membaca saklar yang sama.
    fn toggle_auto(&mut self) {
        let on = !self.auto.load(Ordering::Relaxed);
        self.auto.store(on, Ordering::Relaxed);
        // Saat bekerja, footer saja yang berubah agar teks yang sedang mengalir tidak terpotong.
        if !self.busy {
            let m = if on {
                "Mode auto aktif: semua disetujui tanpa tanya, kecuali path di luar folder kerja, di .git, atau file rahasia."
            } else {
                "Mode auto nonaktif: izin ditanya lagi."
            };
            self.lines(if on { YELLOW } else { DIM }, "  ", m);
        }
    }

    fn submit(&mut self, s: String) {
        let t = s.trim().to_string();
        if t.is_empty() {
            return;
        }
        if t == "/auto" {
            if !self.busy {
                self.lines(DIM, "› ", &t);
            }
            return self.toggle_auto();
        }
        if self.busy {
            return self.queue.push_back(t);
        }
        let shown = if t.starts_with("/api ") { crate::api::mask_command_display(&t) } else { t.clone() };
        self.lines(DIM, "› ", &shown);
        // Hanya kata tanpa '/' kedua dianggap perintah, jadi path absolut tetap pesan biasa.
        let (name, arg) = t.split_once(char::is_whitespace).unwrap_or((&t, ""));
        if !name.starts_with('/') || name[1..].contains('/') {
            let t = match self.tele.as_mut().and_then(|x| x.note.take()) {
                Some(n) => format!("{t}\n\n{n}"),
                None => t,
            };
            return self.start(Cmd::User(t));
        }
        match name {
            // Memori proyek diperbarui dari sesi ini dulu (agent), lalu keluar saat `Done`. Sibuk: langsung keluar.
            // Sibuk, atau belum ada permintaan di sesi ini (tidak ada yang perlu diingat): langsung keluar.
            "/exit" | "/quit" if self.busy || !self.asked => self.quit = true,
            "/exit" | "/quit" => {
                self.exiting = true;
                self.start(Cmd::Exit);
            }
            "/loop" => self.loop_command(arg),
            "/clear" => self.start(Cmd::Clear),
            "/compact" => self.start(Cmd::Compact),
            "/undo" => self.start(Cmd::Undo),
            "/lapor" => self.start(Cmd::Lapor(arg.trim().into())),
            "/searxng" => self.start(Cmd::Searxng),
            "/update" => self.start(Cmd::Update(None)),
            "/tectonic" => self.start(Cmd::Tectonic),
            "/pdf" => self.start(Cmd::Pdfium),
            "/m0x" => self.start(Cmd::M0x),
            "/chrome" => self.start(Cmd::Chrome),
            "/skill" | "/skills" => self.start(Cmd::Skill(arg.trim().into())),
            "/think" => self.start(Cmd::Think),
            "/remember" if arg.trim().is_empty() => self.lines(DIM, "  ", "Pakai: /remember <fakta> (proyek ini) atau /remember all <fakta> (semua proyek)"),
            "/remember" => self.start(Cmd::Remember(arg.trim().into())),
            "/memory" => self.start(Cmd::Memory),
            "/model" if arg.trim().is_empty() => self.model_menu = true,
            "/effort" if arg.trim().is_empty() => self.effort_menu = true,
            "/effort" => self.start(Cmd::Effort(Some(arg.trim().to_string()))),
            "/model" => self.start(Cmd::Model(Some(arg.trim().to_string()))),
            "/api" => self.start(Cmd::Api(arg.trim().into())),
            "/setup" => self.setup = true,
            "/review" => {
                let a = arg.trim();
                self.start(Cmd::Review((!a.is_empty()).then(|| a.to_string())));
            }
            "/proxy" => self.start(Cmd::Proxy(arg.trim().into())),
            "/vision" => {
                let a = arg.trim();
                self.start(Cmd::Vision((!a.is_empty()).then(|| a.to_string())));
            }
            "/mode" => {
                let a = arg.trim();
                self.start(Cmd::Flow((!a.is_empty()).then(|| a.to_string())));
            }
            "/copy" => {
                let b = base64(self.last_answer.trim().as_bytes());
                self.erase();
                self.out += &format!("\x1b]52;c;{b}\x07");
                self.lines(DIM, "  ", "Jawaban terakhir dikirim ke clipboard terminal.");
            }
            "/help" => {
                let mut h = String::new();
                for (k, d) in COMMANDS {
                    h += &format!("{k:<10} {d}\n");
                }
                h += "\n@        sebut file\nEnter    kirim (saat bekerja: antre)\nAlt+Enter, Ctrl+J, atau \\ lalu Enter: baris baru\nShift+Tab mode auto (setujui semua tanpa tanya)\nEsc      hentikan giliran\nCtrl-C   hentikan; dua kali untuk keluar\nCtrl-L   gambar ulang layar";
                self.lines(DIM, "  ", &h);
            }
            // Skill yang bisa diketik (`/aidlc ...`): agent yang memuat isinya.
            _ if crate::skills::typed(&t).is_some() => self.start(Cmd::User(t)),
            _ => self.lines(RED, "✗ ", &format!("Perintah {name} tidak ada. Lihat /help")),
        }
    }

    /// Menu `llmy setup` di tengah chat. Tombol datang dari thread pembaca terminal lewat `rx`; event
    /// agent yang datang sementara itu ditahan lalu diputar sesudahnya.
    /// `/model` tanpa argumen: menu pilihan model; tombol dari antrean event seperti `/setup`.
    fn run_model_menu(&mut self, rx: &Receiver<Ev>) -> io::Result<()> {
        self.erase();
        self.flush()?;
        let mut later = vec![];
        let r = crate::setup::model_menu(menu_keys(rx, &mut later), &self.status.2, &self.base);
        (self.w, self.h) = size(terminal::size().unwrap_or((0, 0)));
        match r {
            Ok(Some(spec)) => self.start(Cmd::Model(Some(spec))),
            Ok(None) => {}
            Err(e) => self.lines(RED, "✗ ", &e),
        }
        for e in later {
            self.event(e);
        }
        Ok(())
    }

    /// `/effort` tanpa argumen: menu tingkat effort.
    fn run_effort_menu(&mut self, rx: &Receiver<Ev>) -> io::Result<()> {
        self.erase();
        self.flush()?;
        let mut later = vec![];
        let now = if self.effort.starts_with("auto") { "auto" } else if self.effort.is_empty() { "off" } else { self.effort.as_str() };
        let r = crate::setup::effort_menu(menu_keys(rx, &mut later), now);
        (self.w, self.h) = size(terminal::size().unwrap_or((0, 0)));
        match r {
            Ok(Some(e)) => self.start(Cmd::Effort(Some(e))),
            Ok(None) => {}
            Err(e) => self.lines(RED, "✗ ", &e),
        }
        for e in later {
            self.event(e);
        }
        Ok(())
    }

    /// Menu pilihan dari agent. Pengguna yang sedang di Telegram: tanpa menu (agent menampilkan teks seperti dulu).
    #[allow(clippy::type_complexity)]
    fn run_choose(&mut self, rx: &Receiver<Ev>, (title, items, start, reply): (String, Vec<(String, String)>, usize, std::sync::mpsc::Sender<Option<Option<usize>>>)) -> io::Result<()> {
        self.end_text();
        if self.tele.as_ref().is_some_and(|t| t.active) {
            let _ = reply.send(None);
            return Ok(());
        }
        self.erase();
        self.flush()?;
        let mut later = vec![];
        // Menu usulan skill muncul sendiri: tombol 0,8 dtk pertama diabaikan, dan huruf berarti pengguna mulai mengetik pesan
        // (menu ditutup, huruf masuk ke kotak ketik, usulan ditunda).
        let typed = std::cell::RefCell::new(String::new());
        let r = if self.learning {
            let (mut inner, since, typed) = (menu_keys(rx, &mut later), Instant::now(), &typed);
            crate::setup::choose_menu(Box::new(move |t| loop {
                let e = inner(t)?;
                let Some(crossterm::event::Event::Key(k)) = &e else { return Ok(e) };
                match k.code {
                    KeyCode::Char(c) if !c.is_ascii_digit() && !k.modifiers.contains(KeyModifiers::CONTROL) => {
                        typed.borrow_mut().push(c);
                        return Ok(Some(crossterm::event::Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))));
                    }
                    _ if since.elapsed() < Duration::from_millis(800) => {}
                    _ => return Ok(e),
                }
            }), &title, &items, start)
        } else {
            crate::setup::choose_menu(menu_keys(rx, &mut later), &title, &items, start)
        };
        self.ed.insert(&typed.into_inner());
        (self.w, self.h) = size(terminal::size().unwrap_or((0, 0)));
        let _ = reply.send(Some(match r {
            Ok(i) => i,
            Err(e) => {
                self.lines(RED, "✗ ", &e);
                None
            }
        }));
        for e in later {
            self.event(e);
        }
        Ok(())
    }

    /// Password sudo dari `bash` (`askpass.rs`). Pengguna di Telegram: dibatalkan dan diberi tahu (password tidak diketik lewat chat).
    fn run_secret(&mut self, rx: &Receiver<Ev>, (prompt, cmd, attempt, reply): (String, String, u32, std::sync::mpsc::Sender<Option<String>>)) -> io::Result<()> {
        self.end_text();
        let cmd: String = sanitize(&cmd).chars().take(200).collect();
        if let Some(t) = &self.tele
            && t.active
        {
            t.send(crate::tele::Out::Text(format!("sudo meminta password untuk: {cmd}\nPassword tidak diketik lewat Telegram; perintah ini dibatalkan.")));
            self.lines(DIM, "  ", &format!("sudo meminta password ({cmd}); dibatalkan karena Anda di Telegram."));
            let _ = reply.send(None);
            return Ok(());
        }
        self.erase();
        self.flush()?;
        let again = if attempt > 1 { format!(" · percobaan ke-{attempt}: password tadi salah") } else { String::new() };
        let head = vec![
            (BOLD, format!("🔒 sudo meminta password{again}")),
            (DIM, format!("  akan dijalankan sebagai root: {cmd}")),
            (DIM, "  Password hanya diteruskan ke sudo: tidak ke model, riwayat, atau disk.".to_string()),
        ];
        let prompt = if prompt.trim().is_empty() { "Password: ".to_string() } else { format!("{} ", sanitize(prompt.trim())) };
        let mut later = vec![];
        let r = crate::setup::password_box(menu_keys(rx, &mut later), &head, &prompt);
        (self.w, self.h) = size(terminal::size().unwrap_or((0, 0)));
        let ok = matches!(r, Ok(Some(_)));
        let _ = reply.send(r.unwrap_or(None));
        self.lines(DIM, "  ", if ok { "🔒 password diteruskan ke sudo" } else { "🔒 password sudo dibatalkan" });
        for e in later {
            self.event(e);
        }
        Ok(())
    }

    /// Pertanyaan pilihan yang ditulis model sebagai teks (`tanya.rs`): menu sesudah giliran; pilihan jadi pesan berikutnya, Esc = ketik sendiri.
    fn run_choices(&mut self, rx: &Receiver<Ev>, options: Vec<(String, String)>) -> io::Result<()> {
        self.erase();
        self.flush()?;
        let mut later = vec![];
        let r = crate::setup::question_menu(menu_keys(rx, &mut later), &options);
        (self.w, self.h) = size(terminal::size().unwrap_or((0, 0)));
        let msg = match r {
            Ok(Some(crate::setup::Reply::Pick(i))) => Some(format!("{}. {}", i + 1, options[i].0)),
            Ok(Some(crate::setup::Reply::Text(t))) => Some(t),
            Ok(None) => None,
            Err(e) => {
                self.lines(RED, "✗ ", &e);
                None
            }
        };
        for e in later {
            self.event(e);
        }
        if let Some(m) = msg {
            self.submit(m);
        }
        Ok(())
    }

    /// Pertanyaan klarifikasi dari model (tool `ask`). Pengguna yang sedang di Telegram: tanpa menu (model menulisnya sebagai jawaban).
    #[allow(clippy::type_complexity)]
    fn run_question(&mut self, rx: &Receiver<Ev>, (_question, options, reply): (String, Vec<(String, String)>, std::sync::mpsc::Sender<Option<Option<crate::setup::Reply>>>)) -> io::Result<()> {
        self.end_text();
        if self.tele.as_ref().is_some_and(|t| t.active) {
            let _ = reply.send(None);
            return Ok(());
        }
        self.erase();
        self.flush()?;
        let mut later = vec![];
        let r = crate::setup::question_menu(menu_keys(rx, &mut later), &options);
        (self.w, self.h) = size(terminal::size().unwrap_or((0, 0)));
        let _ = reply.send(Some(match r {
            Ok(a) => a,
            Err(e) => {
                self.lines(RED, "✗ ", &e);
                None
            }
        }));
        for e in later {
            self.event(e);
        }
        Ok(())
    }

    /// Menu kebutuhan dari agent (`Agent::offer`). Pengguna yang sedang di Telegram diberi tahu saja: kunci tidak
    /// diketik lewat chat.
    fn run_need(&mut self, rx: &Receiver<Ev>, (n, why, reply): (crate::setup::Need, String, std::sync::mpsc::Sender<bool>)) -> io::Result<()> {
        self.end_text();
        if let Some(t) = &self.tele
            && t.active
        {
            t.send(crate::tele::Out::Text(format!("llmy butuh {}: {why}. Isi di terminal dengan /setup; permintaan ini dilanjutkan tanpa itu.", n.label())));
            self.lines(DIM, "  ", &format!("{} dibutuhkan ({why}); isi lewat /setup.", n.label()));
            let _ = reply.send(false);
            return Ok(());
        }
        self.erase();
        self.flush()?;
        let mut later = vec![];
        let r = crate::setup::need(menu_keys(rx, &mut later), n, &why);
        (self.w, self.h) = size(terminal::size().unwrap_or((0, 0)));
        let saved = match r {
            Ok((saved, msg)) => {
                if let Some(m) = msg {
                    self.lines(DIM, "  ", &m);
                }
                saved
            }
            Err(e) => {
                self.lines(RED, "✗ ", &e);
                false
            }
        };
        let _ = reply.send(saved);
        for e in later {
            self.event(e);
        }
        Ok(())
    }

    fn run_setup(&mut self, rx: &Receiver<Ev>) -> io::Result<()> {
        self.erase();
        self.flush()?;
        let mut later = vec![];
        let r = crate::setup::wizard(
            menu_keys(rx, &mut later),
            crate::setup::Use::Chat,
        );
        (self.w, self.h) = size(terminal::size().unwrap_or((0, 0)));
        match r {
            Ok(Some(d)) => {
                self.lines(DIM, "", &d.msg);
                if let Some((name, model)) = d.profile {
                    self.start(Cmd::Api(format!("use {name} {model}")));
                }
            }
            Ok(None) => self.lines(DIM, "  ", "Menu ditutup; tidak ada yang disimpan."),
            Err(e) => self.lines(RED, "✗ ", &e),
        }
        for e in later {
            self.event(e);
        }
        Ok(())
    }

    fn stop(&mut self) {
        // Pesan antre dikembalikan ke input, bukan langsung dijalankan.
        if !self.queue.is_empty() {
            let mut all: Vec<String> = self.queue.drain(..).collect();
            let cur = self.ed.text();
            if !cur.trim().is_empty() {
                all.push(cur);
            }
            self.ed.set(&all.join("\n"));
        }
        self.cancel.cancel();
    }

    fn answer_ask(&mut self, a: Answer) {
        if let Some(q) = self.ask.take() {
            if let Some(t) = &mut self.tele
                && t.sent.take() == Some(q.n)
            {
                t.send(crate::tele::Out::Resolve { n: q.n, text: format!("Izin dijawab di terminal: {}", label(a)) });
            }
            if a == Answer::No {
                self.stop();
            }
            let _ = q.reply.send(a);
        }
    }

    fn key(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        if let Some(a) = &mut self.ask {
            let is_stop = k.code == KeyCode::Esc || (ctrl && k.code == KeyCode::Char('c'));
            if a.since.elapsed() < ASK_GUARD && !is_stop {
                return;
            }
            let opts = a.options();
            match k.code {
                _ if is_stop => self.answer_ask(Answer::No),
                KeyCode::Up => a.sel = a.sel.saturating_sub(1),
                KeyCode::Down => a.sel = (a.sel + 1).min(opts.len() - 1),
                KeyCode::Enter => {
                    let r = opts[a.sel].0;
                    self.answer_ask(r);
                }
                KeyCode::Char(c @ '1'..='9') => {
                    if let Some(o) = opts.get(c as usize - '1' as usize) {
                        self.answer_ask(o.0);
                    }
                }
                _ => {}
            }
            return;
        }
        if !(ctrl && k.code == KeyCode::Char('c')) {
            self.exit_hint = None;
        }
        let popup = !self.popup.is_empty();
        match k.code {
            KeyCode::Char('c') if ctrl => {
                // Sibuk: Ctrl+C pertama menghentikan giliran, kedua (dalam 2 dtk) keluar walau giliran belum berhenti
                // (laporan pengguna 2026-12-04: model mengulang render terus dan llmy tidak bisa ditinggalkan).
                if self.busy && self.exit_hint.is_some() {
                    self.quit = true;
                } else if self.busy {
                    self.stop();
                    self.exit_hint = Some(Instant::now());
                } else if !self.ed.buf.is_empty() {
                    self.ed.clear();
                } else if self.exit_hint.is_some() {
                    self.quit = true;
                } else {
                    self.exit_hint = Some(Instant::now());
                }
            }
            KeyCode::Char('l') if ctrl => self.repaint(),
            KeyCode::Char('d') if ctrl => {
                if self.ed.buf.is_empty() {
                    self.quit = !self.busy;
                } else {
                    self.ed.delete();
                }
            }
            KeyCode::Esc if popup => {
                self.popup.clear();
                self.popup_off = true;
                return;
            }
            KeyCode::Esc => {
                if self.busy {
                    self.stop();
                }
            }
            KeyCode::Up if popup => {
                self.popup_sel = self.popup_sel.saturating_sub(1);
                return;
            }
            KeyCode::Down if popup => {
                self.popup_sel = (self.popup_sel + 1).min(self.popup.len() - 1);
                return;
            }
            KeyCode::Tab if popup => self.accept(),
            KeyCode::BackTab => self.toggle_auto(),
            // Teks persis nama perintah: perintah itu yang dijalankan, bukan item pertama popup (`/mode` vs `/model`).
            KeyCode::Enter if popup && !alt && self.ed.text() != "/remember" && COMMANDS.iter().any(|(k, _)| *k == self.ed.text()) => {
                let s = self.ed.take();
                self.submit(s);
            }
            KeyCode::Enter if popup && !alt => {
                let (pick, whole) = (self.popup[self.popup_sel].0.clone(), self.ed.text());
                self.accept();
                // Perintah tanpa argumen langsung dijalankan.
                if pick != "/remember" && COMMANDS.iter().any(|(k, _)| *k == pick) || whole == pick {
                    let s = self.ed.take();
                    self.submit(s);
                }
            }
            KeyCode::Enter if alt => self.ed.insert("\n"),
            KeyCode::Char('j') if ctrl => self.ed.insert("\n"),
            KeyCode::Enter => {
                if self.ed.cur > 0 && self.ed.buf[self.ed.cur - 1] == '\\' {
                    self.ed.backspace();
                    self.ed.insert("\n");
                } else {
                    let s = self.ed.take();
                    self.submit(s);
                }
            }
            KeyCode::Char('a') if ctrl => self.ed.home(),
            KeyCode::Char('e') if ctrl => self.ed.end(),
            KeyCode::Char('u') if ctrl => self.ed.kill(Editor::home),
            KeyCode::Char('k') if ctrl => self.ed.kill(Editor::end),
            KeyCode::Char('w') if ctrl => self.ed.kill(Editor::word_left),
            KeyCode::Backspace if alt => self.ed.kill(Editor::word_left),
            KeyCode::Backspace => self.ed.backspace(),
            KeyCode::Delete => self.ed.delete(),
            KeyCode::Left if ctrl || alt => self.ed.word_left(),
            KeyCode::Right if ctrl || alt => self.ed.word_right(),
            KeyCode::Left => self.ed.left(),
            KeyCode::Right => self.ed.right(),
            KeyCode::Home => self.ed.home(),
            KeyCode::End => self.ed.end(),
            KeyCode::Up => self.ed.up(),
            KeyCode::Down => self.ed.down(),
            KeyCode::Char(c) if !ctrl && !alt => self.ed.insert(c.encode_utf8(&mut [0; 4])),
            _ => return,
        }
        self.popup_off = false;
        self.refresh_popup();
    }

    fn accept(&mut self) {
        let pick = self.popup[self.popup_sel].0.clone();
        let tail = if pick.starts_with('@') || pick == "/remember" || !COMMANDS.iter().any(|(k, _)| *k == pick) { " " } else { "" };
        self.ed.replace_token(&format!("{pick}{tail}"));
        self.popup.clear();
    }

    fn refresh_popup(&mut self) {
        self.popup.clear();
        self.popup_sel = 0;
        if self.popup_off {
            return;
        }
        let (at, tok) = self.ed.token();
        if at == 0 && tok.starts_with('/') && self.ed.cur == self.ed.buf.len() {
            for (k, d) in COMMANDS {
                if k.starts_with(&tok) {
                    self.popup.push((k.into(), d.into()));
                }
            }
            if tok.len() > 1 {
                for s in crate::skills::list().into_iter().filter(|s| s.typed) {
                    let k = format!("/{}", s.name);
                    if k.starts_with(&tok) && !COMMANDS.iter().any(|(c, _)| *c == k) {
                        self.popup.push((k, s.description.chars().take(60).collect()));
                    }
                }
            }
        } else if let Some(q) = tok.strip_prefix('@') {
            let cwd = self.cwd.clone();
            let q = q.to_lowercase();
            let files = self.files.get_or_insert_with(|| walk(&cwd));
            let mut hits: Vec<&String> = files.iter().filter(|f| f.to_lowercase().contains(&q)).collect();
            // Cocok di nama file didahulukan, lalu path terpendek.
            hits.sort_by_key(|f| {
                let name = f.rsplit('/').next().unwrap_or(f).to_lowercase();
                (!name.starts_with(&q), !name.contains(&q), f.len())
            });
            self.popup = hits.into_iter().take(30).map(|f| (format!("@{f}"), String::new())).collect();
        }
    }
}

/// Daftar file relatif, dibatasi agar tetap cepat di folder besar.
fn walk(root: &Path) -> Vec<String> {
    let mut v = vec![];
    let mut dirs = VecDeque::from([root.to_path_buf()]);
    let mut seen = 0;
    while let Some(d) = dirs.pop_front() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            seen += 1;
            if seen > 20_000 || v.len() >= 5_000 {
                return v;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            // Nama dengan spasi atau karakter kontrol tak bisa ditulis sebagai @token.
            if name.contains(|c: char| c.is_whitespace() || c.is_control()) {
                continue;
            }
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() {
                if !name.starts_with('.') && !matches!(name.as_str(), "target" | "node_modules" | "__pycache__") {
                    dirs.push_back(e.path());
                }
            } else if let Ok(r) = e.path().strip_prefix(root) {
                let p = r.display().to_string();
                v.push(sanitize(&if cfg!(windows) { p.replace('\\', "/") } else { p }));
            }
        }
    }
    v
}

fn base64(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            s.push(if i <= c.len() { T[(n >> (18 - 6 * i)) as usize & 63] as char } else { '=' });
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jam_satu_format() {
        assert_eq!((clock(45), clock(133), clock(3733)), ("45 dtk".into(), "2:13".into(), "1:02:13".into()));
    }

    fn plain(rows: &[Row]) -> Vec<String> {
        rows.iter().map(|r| {
            let mut s = r.s.clone();
            for c in [RST, BOLD, DIM, RED, GREEN, YELLOW, CYAN] {
                s = s.replace(c, "");
            }
            assert_eq!(sw(&s), r.w, "lebar salah: {s:?}");
            s
        }).collect()
    }

    #[test]
    fn bungkus() {
        let w = |t: &str, n| plain(&wrap(&[("", t.into())], n, ("", "● ".into()), "  "));
        assert_eq!(w("halo dunia ini", 12), ["● halo dunia", "  ini"]);
        assert_eq!(w("", 12), ["● "]);
        assert_eq!(w("abcdefghijkl", 8), ["● abcdef", "  ghijkl"]);
        for r in wrap(&[(BOLD, "日本語のテキスト é x".into())], 9, ("", "● ".into()), "  ") {
            assert!(r.w <= 9);
        }
    }

    #[test]
    fn kontrol_dibuang() {
        assert_eq!(sanitize("a\x1b[2Jb\r\x07\u{9b}c\u{202e}"), "a[2Jbc\u{fffd}");
    }

    #[test]
    fn markdown_tidak_kehilangan_teks() {
        for (s, want) in [("a **b** `c`", "a b c"), ("2 * 3 ** x", "2 * 3 ** x"), ("`tak tutup", "`tak tutup"), ("**", "**"), ("é*", "é*")] {
            let t: String = markdown(s, &mut false).into_iter().map(|x| x.1).collect();
            assert_eq!(t, want);
        }
    }

    fn polos(rows: &[Row]) -> Vec<String> {
        let re = regex_lite::Regex::new("\x1b\\[[0-9;]*m").unwrap();
        rows.iter().map(|r| re.replace_all(&r.s, "").into_owned()).collect()
    }

    #[test]
    fn tempelan_windows_jadi_satu() {
        use crossterm::event::KeyEvent;
        let key = |c, m| Event::Key(KeyEvent::new(c, m));
        let up = |c| Event::Key(KeyEvent::new_with_kind(c, KeyModifiers::NONE, KeyEventKind::Release));
        let ketik = |s: &str| -> Vec<Event> {
            s.chars()
                .flat_map(|c| {
                    let code = if c == '\r' { KeyCode::Enter } else { KeyCode::Char(c) };
                    let m = if c.is_uppercase() { KeyModifiers::SHIFT } else { KeyModifiers::NONE };
                    [key(code, m), up(code)]
                })
                .collect()
        };
        let paste = |e: Vec<Event>| match paste_burst(e).as_slice() {
            [Event::Paste(s)] => Some(s.clone()),
            _ => None,
        };
        // Tempelan multi-baris: satu Paste, CRLF jadi satu baris baru, Enter terakhir ikut sebagai baris baru.
        assert_eq!(paste(ketik("Baris satu\rdua\r\ntiga\r")).as_deref(), Some("Baris satu\ndua\ntiga\n"));
        // AltGr (Ctrl+Alt) menghasilkan huruf biasa.
        let mut e = ketik("a\rb");
        e.push(key(KeyCode::Char('@'), KeyModifiers::CONTROL | KeyModifiers::ALT));
        assert_eq!(paste(e).as_deref(), Some("a\nb@"));
        // Teks + Enter di ujung (satu baris): tetap Enter yang mengirim.
        assert_eq!(paste_burst(ketik("halo\r")).len(), 10);
        assert_eq!(paste(ketik("halo\r")), None);
        // Ada tombol bukan teks: apa adanya.
        let mut e = ketik("a\rb");
        e.push(key(KeyCode::Char('c'), KeyModifiers::CONTROL));
        assert_eq!(paste(e), None);
        let mut e = ketik("a\rb");
        e.push(key(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(paste(e), None);
        assert_eq!(paste(vec![key(KeyCode::Enter, KeyModifiers::NONE)]), None);
    }

    #[test]
    fn tabel_markdown_digambar() {
        let l = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let t = table(&l(&["| Nama | Jumlah | Ket |", "|:---|---:|:-:|", "| apel | 3 | `a|b` |", "| jeruk \\| bali | 12 | **x** |"]), 80, "● ", "  ").unwrap();
        let p = polos(&t);
        for x in &p {
            println!("{x}");
        }
        assert_eq!(p[0], "● ┌──────────────┬────────┬─────┐");
        assert_eq!(p[1], "  │ Nama         │ Jumlah │ Ket │");
        assert_eq!(p[2], "  ├──────────────┼────────┼─────┤");
        // Rata kanan (---:) dan tengah (:-:); `|` di dalam kode dan \| bukan pemisah kolom.
        assert_eq!(p[3], "  │ apel         │      3 │ a|b │");
        assert_eq!(p[4], "  │ jeruk | bali │     12 │  x  │");
        assert_eq!(p[5], "  └──────────────┴────────┴─────┘");
        assert!(t.iter().all(|r| r.w == sw(&polos(std::slice::from_ref(r))[0])), "lebar Row = lebar tampil");
        // Terlalu lebar: kolom terlebar disempitkan, selnya dibungkus; tidak ada baris melebihi lebar.
        let t = table(&l(&["| a | b |", "|---|---|", "| satu dua tiga empat lima enam tujuh delapan | x |"]), 30, "  ", "  ").unwrap();
        let p = polos(&t);
        for x in &p {
            println!("{x}");
        }
        assert!(p.len() > 5 && p.iter().all(|x| sw(x) <= 30), "{p:?}");
        assert!(p.join(" ").contains("delapan"));
        // Bukan tabel (tanpa baris pemisah), atau terlalu sempit: None.
        assert!(table(&l(&["| a | b |", "| c | d |"]), 80, "", "").is_none());
        assert!(table(&l(&["| a | b | c | d | e |", "|---|---|---|---|---|", "| xxxxx | xxxxx | xxxxx | xxxxx | xxxxx |"]), 20, "", "").is_none());
    }

    #[test]
    fn markdown_blok() {
        let t = |s: &str, code: &mut bool| markdown(s, code).into_iter().map(|x| x.1).collect::<String>();
        let mut c = false;
        assert_eq!(t("```rust", &mut c), "── rust ──");
        assert!(c);
        assert_eq!(t("let a = 1;", &mut c), "let a = 1;");
        assert_eq!(t("```", &mut c), "────");
        assert!(!c);
        assert_eq!(t("  - butir **penting**", &mut c), "  • butir penting");
        assert_eq!(t("> kutipan", &mut c), "│ kutipan");
        assert_eq!(t("---", &mut c), "─".repeat(24));
        assert_eq!(t("2 * 3", &mut c), "2 * 3");
    }

    #[test]
    fn b64() {
        assert_eq!([base64(b"M"), base64(b"Ma"), base64(b"Man"), base64(b"")], ["TQ==", "TWE=", "TWFu", ""]);
    }
}
