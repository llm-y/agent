//! Pemeriksaan berkala `/loop` (2026-12-08, usul pengguna: "cek berkala lalu kabari"). Timer ada di llmy, bukan di model:
//! UI mengirim permintaan yang sama sebagai pesan pengguna tiap `every`, atau, tanpa interval, sesudah jeda yang dipilih model
//! lewat tool `wakeup` (bawaan `SELF_DEFAULT`). Model menghentikannya dengan `wakeup stop=true` saat tugasnya selesai.
//! Hanya mode interaktif dan hanya selama llmy terbuka (di `s`, llmy tetap jalan saat terminal ditinggal).
//! Berhenti sendiri sesudah `MAX_AGE` atau `MAX_FAILS` giliran beruntun yang berakhir galat.

use serde_json::{Value, json};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Jeda bila model tidak memanggil `wakeup` dalam mode tanpa interval.
pub const SELF_DEFAULT: u64 = 20 * 60;
/// Jeda yang boleh dipilih model.
pub const SELF_MIN: u64 = 60;
pub const SELF_MAX: u64 = 24 * 3600;
const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 3600);
const MAX_FAILS: u32 = 5;

pub struct Loop {
    pub prompt: String,
    /// None = jeda dipilih model.
    pub every: Option<Duration>,
    pub next: Instant,
    /// Pemeriksaan yang sudah dikirim.
    pub n: u32,
    pub started: Instant,
    fails: u32,
    /// Dari `wakeup` di giliran yang sedang jalan.
    chosen: Option<u64>,
    stop: Option<String>,
    /// Dihentikan llmy (`stop_unasked`), bukan oleh model.
    by_llmy: bool,
}

static LOOP: Mutex<Option<Loop>> = Mutex::new(None);

/// Awal catatan llmy di belakang permintaan yang dikirim timer (`agent::user_part` membuangnya).
pub const MARK: &str = "\n\n[llmy /loop: ";

fn with<T>(f: impl FnOnce(&mut Option<Loop>) -> T) -> T {
    f(&mut LOOP.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Interval terkecil untuk `/loop 30s`: 60 dtk (batas laju provider gratis); `LLMY_LOOP_MIN` hanya untuk uji.
fn min_every() -> u64 {
    crate::provider::env("LLMY_LOOP_MIN").and_then(|v| v.parse().ok()).unwrap_or(60)
}

/// "30s", "5m", "2h", "1d", juga "5mnt", "2jam", "30dtk", "1hari".
pub fn parse_every(t: &str) -> Option<u64> {
    let t = t.trim().to_lowercase();
    let i = t.find(|c: char| !c.is_ascii_digit())?;
    let n: u64 = t[..i].parse().ok().filter(|n| *n > 0)?;
    let k = match &t[i..] {
        "s" | "dtk" | "detik" | "sec" => 1,
        "m" | "mnt" | "menit" | "min" => 60,
        "h" | "j" | "jam" | "hr" => 3600,
        "d" | "hari" | "day" => 86_400,
        _ => return None,
    };
    n.checked_mul(k)
}

/// `/loop [interval] <permintaan>` -> (detik atau None, permintaan). Interval di bawah batas dinaikkan.
pub fn parse(arg: &str) -> Result<(Option<u64>, String), String> {
    let a = arg.trim();
    let (first, rest) = a.split_once(char::is_whitespace).unwrap_or((a, ""));
    let (every, prompt) = match parse_every(first) {
        Some(s) => (Some(s.max(min_every()).min(SELF_MAX)), rest.trim()),
        None => (None, a),
    };
    if prompt.is_empty() {
        return Err("Pakai: /loop [interval] <permintaan>, mis. /loop 30m cek build, kabari kalau selesai. Tanpa interval: model memilih jedanya. /loop stop untuk berhenti.".into());
    }
    Ok((every, prompt.to_string()))
}

/// Mulai (menggantikan loop lama); pemeriksaan pertama segera.
pub fn start(prompt: String, every: Option<u64>) {
    let now = Instant::now();
    with(|l| {
        *l = Some(Loop { prompt, every: every.map(Duration::from_secs), next: now, n: 0, started: now, fails: 0, chosen: None, stop: None, by_llmy: false })
    });
}

pub fn stop() -> Option<Loop> {
    with(Option::take)
}

pub fn active() -> bool {
    with(|l| l.is_some())
}

/// Sisa waktu ke pemeriksaan berikutnya (0 bila sudah jatuh tempo).
pub fn left() -> Option<Duration> {
    with(|l| l.as_ref().map(|l| l.next.saturating_duration_since(Instant::now())))
}

/// (interval, permintaan, nomor pemeriksaan) untuk status.
pub fn info() -> Option<(Option<Duration>, String, u32)> {
    with(|l| l.as_ref().map(|l| (l.every, l.prompt.clone(), l.n)))
}

/// Untuk model (pesan berbahasa Inggris).
fn en(d: Duration) -> String {
    match d.as_secs() {
        s if s < 120 => format!("{s} seconds"),
        s if s < 7200 => format!("{} minutes", s / 60),
        s => format!("{:.1} hours", s as f64 / 3600.0),
    }
}

fn mins(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        s if s < 60 => format!("{s} dtk"),
        s if s < 3600 && s % 60 != 0 => format!("{} mnt {} dtk", s / 60, s % 60),
        s if s < 3600 => format!("{} mnt", s / 60),
        s if s % 3600 == 0 => format!("{} jam", s / 3600),
        s => format!("{} jam {} mnt", s / 3600, s / 60 % 60),
    }
}

pub fn human(d: Duration) -> String {
    mins(d)
}

/// Sisa waktu dibulatkan ke atas per menit: "<1 mnt", "5 mnt", "1 jam 3 mnt".
pub fn eta(d: Duration) -> String {
    if d.as_secs() < 60 {
        return "<1 mnt".into();
    }
    mins(Duration::from_secs(d.as_secs().div_ceil(60) * 60))
}

/// Pesan untuk pemeriksaan yang jatuh tempo, None bila belum (atau tidak ada loop). Menaikkan nomor pemeriksaan.
pub fn fire() -> Option<(u32, String)> {
    with(|l| {
        let l = l.as_mut()?;
        let now = Instant::now();
        if now < l.next {
            return None;
        }
        l.n += 1;
        // Tidak jatuh tempo lagi sebelum giliran ini selesai (`after_turn` menjadwalkan ulang).
        l.next = now + MAX_AGE;
        l.chosen = None;
        l.stop = None;
        let ago = now - l.started;
        let since = if l.n == 1 { "first check".to_string() } else { format!("check #{}, loop started {} ago", l.n, en(ago)) };
        let how = match l.every {
            Some(e) => format!("llmy repeats this every {}", en(e)),
            None => format!(
                "You choose when the next check runs: call wakeup with seconds ({SELF_MIN}-{SELF_MAX}), matched to how fast the thing you watch changes. Without wakeup the next check is in {}",
                en(Duration::from_secs(SELF_DEFAULT))
            ),
        };
        let msg = format!(
            "{}{MARK}{since}. This message was sent by llmy's timer, not typed now by the user. {how}. Do this one check now with tools (earlier results in this conversation may be outdated) and report briefly. \
             If the user asked to be told and the telegram tool is available, send it with telegram only when there is something new to report. \
             Finishing this check is not finishing the task: call wakeup with stop=true only when the goal or stop condition in the request is met, \
             or can no longer be met.]",
            l.prompt
        );
        Some((l.n, msg))
    })
}

/// Tool `wakeup` dari model: (teks untuk model, ringkasan untuk layar).
pub fn wakeup(args: &Value) -> Result<(String, String), String> {
    let stop = args["stop"].as_bool().unwrap_or(false) || args["stop"] == "true";
    let reason = args["reason"].as_str().unwrap_or("").trim().chars().take(200).collect::<String>();
    let secs = args["seconds"].as_u64().or_else(|| args["seconds"].as_f64().map(|f| f as u64)).or_else(|| args["seconds"].as_str()?.trim().parse().ok());
    with(|l| {
        let Some(l) = l.as_mut() else { return Err("no /loop is running; wakeup only works inside a /loop check".into()) };
        if stop {
            l.stop = Some(if reason.is_empty() { "tugas selesai".into() } else { reason });
            return Ok(("The loop stops after this turn. Give your final report now.".into(), "loop berhenti sesudah giliran ini".into()));
        }
        match (l.every, secs) {
            (Some(e), _) => Ok((format!("This loop has a fixed interval: next check in {}. Use stop=true to end it.", en(e)), format!("interval tetap {}", mins(e)))),
            (None, None) => Err("give seconds (when to check next) or stop=true".into()),
            (None, Some(s)) => {
                let s = s.clamp(SELF_MIN, SELF_MAX);
                l.chosen = Some(s);
                let d = Duration::from_secs(s);
                Ok((format!("Next check in {}.", en(d)), format!("pemeriksaan berikutnya dalam {}", mins(d))))
            }
        }
    })
}

/// Pengingat "selesai tanpa wakeup" (`LLMY_LOOP_NUDGE=off` mematikannya, untuk pengukuran).
pub fn nudge_on() -> bool {
    crate::provider::env("LLMY_LOOP_NUDGE").as_deref() != Some("off")
}

pub fn stopping() -> bool {
    with(|l| l.as_ref().is_some_and(|l| l.stop.is_some()))
}

/// Model menyatakan selesai di teks, tetapi tidak memanggil `wakeup` meski sudah diingatkan: llmy yang menghentikan.
pub fn stop_unasked() {
    with(|l| {
        if let Some(l) = l.as_mut() {
            l.stop = Some("jawaban menyatakan selesai, wakeup tidak dipanggil".into());
            l.by_llmy = true;
        }
    });
}

/// Pengingat sekali per pemeriksaan bila jawaban berbunyi selesai/berhenti tanpa `wakeup stop`.
pub const NUDGE: &str = "[llmy /loop: your reply sounds like the loop should end, but it is still running and llmy will check again. \
End it only if the goal or stop condition in the request is met now, not because this one check is done. \
If it is met, call wakeup with stop=true. If not, reply with one short line saying what is still missing.]";

/// Pemeriksaan yang berakhir tanpa satu tool pun: model menyalin jawaban pemeriksaan sebelumnya (uji asap qwen3.5:9b
/// 2026-12-08: mulai pemeriksaan ke-2/3 "masih belum ada" tanpa memeriksa, padahal file sudah dibuat).
pub const STALE: &str = "[llmy /loop: you answered without running any tool, so your answer only repeats an earlier state, \
which may have changed since then. Check again now with a tool, then report.]";

/// Jawaban pemeriksaan yang menyatakan tugasnya selesai atau pemeriksaan berhenti (uji asap qwen3.5:9b 2026-12-08:
/// "Pemeriksaan dihentikan." tanpa memanggil `wakeup`, loop jalan terus). Nama file (`selesai.txt`) dan kata yang
/// didahului penyangkalan ("belum selesai", "not done") tidak dihitung.
pub fn says_done(text: &str) -> bool {
    const DONE: [&str; 15] = ["selesai", "rampung", "beres", "berhenti", "hentikan", "dihentikan", "menghentikan", "kuhentikan", "stop", "stopped", "stopping", "finished", "done", "complete", "completed"];
    const NOT: [&str; 9] = ["belum", "tidak", "bukan", "jangan", "tak", "not", "no", "never", "isn't"];
    let words: Vec<String> = text
        .split_whitespace()
        // `selesai.txt`, `src/done`, `job_done`: nama, bukan pernyataan.
        .filter(|w| !w.trim_matches(|c: char| !c.is_alphanumeric()).contains(['.', '/', '`', '_']))
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'').to_lowercase())
        .collect();
    words.iter().enumerate().any(|(i, w)| DONE.contains(&w.as_str()) && !words[i.saturating_sub(2)..i].iter().any(|p| NOT.contains(&p.as_str())))
}

pub enum After {
    /// Pemeriksaan berikutnya sesudah jeda ini.
    Next(Duration),
    /// Loop berakhir; alasannya untuk pengguna.
    Ended(String),
}

/// Sesudah giliran pemeriksaan selesai: jadwal berikutnya, atau berakhir (diminta model, umur, galat beruntun).
pub fn after_turn(failed: bool) -> Option<After> {
    with(|slot| {
        let l = slot.as_mut()?;
        l.fails = if failed { l.fails + 1 } else { 0 };
        let end = if let Some(r) = l.stop.take() {
            Some(format!("dihentikan {}: {r}", if l.by_llmy { "llmy" } else { "model" }))
        } else if l.fails >= MAX_FAILS {
            Some(format!("{MAX_FAILS} pemeriksaan beruntun gagal"))
        } else if l.started.elapsed() >= MAX_AGE {
            Some("sudah 7 hari".into())
        } else {
            None
        };
        if let Some(r) = end {
            *slot = None;
            return Some(After::Ended(r));
        }
        let wait = Duration::from_secs(match l.every {
            Some(e) => e.as_secs(),
            None => l.chosen.take().unwrap_or(SELF_DEFAULT),
        });
        l.next = Instant::now() + wait;
        Some(After::Next(wait))
    })
}

/// Skema tool `wakeup`, hanya selama `/loop` berjalan.
pub fn tool_schema() -> Option<Value> {
    active().then(|| {
        json!({"type":"function","function":{"name":"wakeup",
            "description":"Only inside a /loop check (a message marked [llmy /loop ...]). seconds: when llmy should run the next check (for loops without a fixed interval). stop: true ends the loop when the task is finished or no longer needs checking.",
            "parameters":{"type":"object","properties":{
                "seconds":{"type":"integer","description":"Seconds until the next check, 60-86400"},
                "stop":{"type":"boolean","description":"true ends the loop"},
                "reason":{"type":"string","description":"One short sentence: why this delay, or why stop"}},
            "required":[]}}})
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Satu uji untuk semua yang memakai LOOP global: uji paralel akan saling menimpa.
    #[test]
    fn loop_jadwal_dan_wakeup() {
        assert_eq!(parse_every("30s"), Some(30));
        assert_eq!(parse_every("5m"), Some(300));
        assert_eq!(parse_every("2jam"), Some(7200));
        assert_eq!(parse_every("1d"), Some(86_400));
        assert_eq!(parse_every("cek"), None);
        assert_eq!(parse_every("10"), None);
        assert_eq!(parse_every("0m"), None);
        assert_eq!(parse("30m cek build").unwrap(), (Some(1800), "cek build".into()));
        assert_eq!(parse("10s cek").unwrap().0, Some(60), "di bawah batas dinaikkan ke 60 dtk");
        assert_eq!(parse("cek W10, kabari").unwrap(), (None, "cek W10, kabari".into()));
        assert!(parse("30m").is_err());
        assert!(parse("").is_err());

        assert!(tool_schema().is_none());
        assert!(wakeup(&json!({"stop": true})).is_err(), "tanpa loop");

        // Jeda dipilih model.
        start("cek W10".into(), None);
        assert!(tool_schema().is_some());
        let (n, m) = fire().expect("pemeriksaan pertama segera");
        assert_eq!(n, 1);
        assert!(m.starts_with("cek W10\n\n[llmy /loop: first check"), "{m}");
        assert_eq!(crate::agent::user_part(&m), "cek W10", "catatan loop bukan kata-kata pengguna");
        assert_eq!(crate::agent::user_part(&format!("[llmy state: x]\n\nUser request:\n{m}")), "cek W10");
        assert!(fire().is_none(), "sudah dikirim, belum jatuh tempo lagi");
        assert!(wakeup(&json!({})).is_err());
        wakeup(&json!({"seconds": 5})).unwrap();
        match after_turn(false) {
            Some(After::Next(d)) => assert_eq!(d.as_secs(), SELF_MIN, "dijepit ke batas bawah"),
            _ => panic!("harus lanjut"),
        }
        assert!(left().unwrap() > Duration::from_secs(50));
        // Tanpa wakeup: jeda bawaan.
        with(|l| l.as_mut().unwrap().next = Instant::now());
        let (n, m) = fire().unwrap();
        assert_eq!(n, 2);
        assert!(m.contains("check #2"), "{m}");
        match after_turn(false) {
            Some(After::Next(d)) => assert_eq!(d.as_secs(), SELF_DEFAULT),
            _ => panic!(),
        }
        // Model menghentikan.
        with(|l| l.as_mut().unwrap().next = Instant::now());
        fire().unwrap();
        wakeup(&json!({"stop": true, "reason": "W10 selesai"})).unwrap();
        match after_turn(false) {
            Some(After::Ended(r)) => assert!(r.contains("W10 selesai"), "{r}"),
            _ => panic!("harus berakhir"),
        }
        assert!(!active());
        assert!(after_turn(false).is_none());

        // Interval tetap; galat beruntun menghentikan.
        start("cek".into(), Some(1800));
        fire().unwrap();
        assert!(wakeup(&json!({"seconds": 90})).unwrap().0.contains("fixed interval"));
        match after_turn(false) {
            Some(After::Next(d)) => assert_eq!(d.as_secs(), 1800),
            _ => panic!(),
        }
        for i in 1..=MAX_FAILS {
            with(|l| l.as_mut().unwrap().next = Instant::now());
            fire().unwrap();
            match after_turn(true) {
                Some(After::Next(_)) if i < MAX_FAILS => {}
                Some(After::Ended(r)) if i == MAX_FAILS => assert!(r.contains("gagal"), "{r}"),
                _ => panic!("galat ke-{i}"),
            }
        }
        assert!(stop().is_none());
    }

    #[test]
    fn jawaban_selesai_tanpa_wakeup() {
        // Dari uji asap qwen3.5:9b (2026-12-08).
        assert!(says_done("Laporan: File selesai.txt sudah ada.\nIsi: build OK 42\nPemeriksaan dihentikan."));
        assert!(says_done("Hasil:\n• File selesai.txt ditemukan ✅\n• Isi file: build OK 42\nPemeriksaan selesai. Saya akan menghentikan loop ini."));
        assert!(says_done("The build is done."));
        assert!(!says_done("File selesai.txt belum ada di folder ini. Pemeriksaan dilanjutkan (akan dicek lagi dalam 20 detik)."));
        assert!(!says_done("File `selesai.txt` tidak ditemukan di folder ini. Folder hanya berisi .git/."));
        assert!(!says_done("Build belum selesai, masih 40%."));
        assert!(!says_done("The job is not done yet."));
        assert!(!says_done("Cek berikutnya dalam 20 detik."));
    }
}
