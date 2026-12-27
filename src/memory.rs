//! Memori: bagian "## Memory" di AGENTS.md, satu fakta per baris. Tanpa database: file biasa
//! yang bisa dibaca, diedit, dan masuk git. Memori proyek ada di akar proyek; memori untuk
//! semua proyek di ~/.config/llmy/AGENTS.md, jadi ikut terbawa ke proyek lain.

use crate::rules;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

const HEAD: &str = "## Memory";
const MAX_ITEMS: usize = 40;
const MAX_CHARS: usize = 240;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Scope {
    Project,
    All,
}

/// File tujuan. Yang dipilih adalah file yang memang dibaca `rules`: membuat AGENTS.md di
/// samping CLAUDE.md akan membuat CLAUDE.md tidak terbaca lagi.
pub fn target(cwd: &Path, scope: Scope) -> Result<PathBuf, String> {
    target_in(cwd, scope, rules::global())
}

fn target_in(cwd: &Path, scope: Scope, global: Option<PathBuf>) -> Result<PathBuf, String> {
    if scope == Scope::All {
        let p = global.ok_or("folder konfigurasi tidak ditemukan")?;
        return Ok(fs::canonicalize(&p).unwrap_or(p));
    }
    let top = rules::top(cwd);
    for n in ["AGENTS.md", "CLAUDE.md"] {
        let p = top.join(n);
        if p.symlink_metadata().is_ok() {
            return match fs::canonicalize(&p) {
                Ok(r) if r.starts_with(top) => Ok(r),
                _ => Err(format!("{n} menunjuk ke luar proyek; memori tidak disimpan")),
            };
        }
    }
    Ok(top.join("AGENTS.md"))
}

/// (awal, akhir) bagian memori dalam byte, termasuk judulnya.
fn section(s: &str) -> Option<(usize, usize)> {
    let (mut pos, mut start, mut fence) = (0, None, false);
    for l in s.split_inclusive('\n') {
        let t = l.trim_end();
        if t.starts_with("```") {
            fence = !fence;
        }
        match start {
            None if !fence && t == HEAD => start = Some(pos),
            Some(a) if !fence && (t.starts_with("# ") || t.starts_with("## ")) => return Some((a, pos)),
            _ => {}
        }
        pos += l.len();
    }
    start.map(|a| (a, s.len()))
}

pub fn items(s: &str) -> Vec<String> {
    let Some((a, b)) = section(s) else { return vec![] };
    s[a..b].lines().filter_map(|l| l.strip_prefix("- ")).map(|l| l.trim().to_string()).collect()
}

/// Memori ditaruh di depan agar tidak ikut terpotong bila file terlalu panjang.
pub fn front(s: &str) -> String {
    match section(s) {
        Some((a, b)) if a > 0 && !items(s).is_empty() => {
            format!("{}\n\n{}{}", s[a..b].trim_end(), &s[..a], &s[b..]).trim_end().to_string()
        }
        _ => s.to_string(),
    }
}

fn key(s: &str) -> String {
    s.trim_end_matches('.').split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Setengah kata penting sama: kemungkinan besar fakta yang sama dengan nilai baru.
fn similar(a: &str, b: &str) -> bool {
    let words = |s: &str| -> HashSet<String> {
        s.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| w.chars().count() >= 3).map(String::from).collect()
    };
    let (a, b) = (words(a), words(b));
    let n = a.len().min(b.len());
    n > 0 && a.intersection(&b).count() * 2 >= n.max(2)
}

/// Memori masuk git dan dikirim ke model: jangan sampai memuat kunci atau sandi.
pub(crate) fn secret(s: &str) -> bool {
    let l = s.to_lowercase();
    if s.contains("-----BEGIN") {
        return true;
    }
    let long = |p: &str, n: usize| {
        s.match_indices(p).any(|(i, _)| {
            !s[..i].ends_with(|c: char| c.is_alphanumeric())
                && s[i + p.len()..].bytes().take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')).count() >= n
        })
    };
    if [("sk-", 16), ("ghp_", 16), ("github_pat_", 16), ("AKIA", 12), ("xox", 12), ("AIza", 20)].iter().any(|(p, n)| long(p, *n)) {
        return true;
    }
    ["password", "passwd", "kata sandi", "api key", "api_key", "apikey", "token", "secret"].iter().any(|w| {
        l.match_indices(w).any(|(i, _)| {
            let r = l[i + w.len()..].trim_start();
            r.strip_prefix([':', '=']).is_some_and(|v| v.trim().len() >= 6)
        })
    })
}

/// Isi file sesudah fakta ditambah dan/atau fakta lama diganti.
pub fn apply(src: &str, fact: &str, replaces: &str) -> Result<String, String> {
    if secret(fact) {
        return Err("fakta ini tampak memuat kunci atau sandi; tidak disimpan".into());
    }
    let fact = fact.split_whitespace().collect::<Vec<_>>().join(" ");
    let fact = fact.trim_start_matches(['-', '*', '#', ' ']).to_string();
    let both = key(replaces) == "none";
    let replaces = if both { "" } else { replaces };
    let old = key(replaces.trim_start_matches(['-', '*', ' ']));
    if fact.is_empty() && old.is_empty() {
        return Err("`fact` kosong".into());
    }
    if fact.chars().count() > MAX_CHARS {
        return Err(format!("fakta terlalu panjang; maksimal {MAX_CHARS} karakter, satu fakta per panggilan"));
    }
    let mut v = items(src);
    if !old.is_empty() {
        let exact = v.iter().position(|i| key(i) == old);
        let part: Vec<usize> = (0..v.len()).filter(|i| key(&v[*i]).contains(&old)).collect();
        let i = match (exact, part.as_slice()) {
            (Some(i), _) => i,
            (None, [i]) => *i,
            (None, []) => return Err(format!("`replaces` tidak cocok dengan memori mana pun. Isinya:\n{}", list(&v))),
            _ => return Err(format!("`replaces` cocok dengan beberapa memori; salin satu baris utuh:\n{}", list(&v))),
        };
        v.remove(i);
    }
    if !fact.is_empty() {
        if old.is_empty()
            && !both
            && let Some(i) = v.iter().find(|i| key(i) != key(&fact) && similar(i, &fact))
        {
            return Err(format!("memori mirip sudah ada: \"{i}\". Bila fakta baru menggantikannya, panggil lagi dengan replaces berisi baris itu; bila keduanya tetap benar, pakai replaces \"none\""));
        }
        if v.iter().any(|i| key(i) == key(&fact)) {
            if old.is_empty() {
                return Err("sudah ada di memori".into());
            }
        } else {
            v.push(fact);
        }
    }
    if v.len() > MAX_ITEMS {
        return Err(format!("memori penuh ({MAX_ITEMS}); gabungkan atau ganti yang usang lewat `replaces`:\n{}", list(&v[..MAX_ITEMS])));
    }
    let nl = if src.contains("\r\n") { "\r\n" } else { "\n" };
    let body = format!("{HEAD}{nl}{nl}{}", v.iter().map(|i| format!("- {i}{nl}")).collect::<String>());
    Ok(match section(src) {
        Some((a, b)) => {
            // Catatan lain di bagian ini milik pengguna: pertahankan.
            let keep: Vec<&str> = src[a..b].lines().skip(1).filter(|l| !l.starts_with("- ")).map(str::trim_end).collect();
            let keep = keep.join(nl);
            let keep = keep.trim();
            let mid = if keep.is_empty() { body } else { body.replacen(HEAD, &format!("{HEAD}{nl}{nl}{keep}"), 1) };
            let after = &src[b..];
            format!("{}{mid}{}{after}", &src[..a], if after.is_empty() { "" } else { nl })
        }
        None if src.trim().is_empty() => body,
        None => format!("{}{nl}{nl}{body}", src.trim_end()),
    })
}

/// Permintaan mengingat yang jelas dari pengguna: (cakupan, kalimatnya sendiri).
pub fn wish(msg: &str) -> Option<(&'static str, String)> {
    let l = msg.trim().to_lowercase();
    if l.ends_with('?') || l.contains('\n') || l.chars().count() > MAX_CHARS {
        return None;
    }
    let skip = ["tolong", "please", "ok", "oke"];
    let first = l.split(|c: char| !c.is_alphanumeric()).find(|w| !w.is_empty() && !skip.contains(w));
    let trigger = matches!(first, Some("ingat" | "ingatlah" | "remember" | "memorize"));
    if !trigger && !["mulai sekarang", "untuk seterusnya", "from now on"].iter().any(|w| l.starts_with(w)) {
        return None;
    }
    // "Ingat untuk semua proyek: jawab singkat" -> "jawab singkat"
    let fact = match msg.split_once(':') {
        Some((p, f)) if trigger && p.split_whitespace().count() <= 5 && f.split_whitespace().count() >= 2 => f,
        _ => msg,
    };
    let all = ["semua proyek", "setiap proyek", "all project", "every project"].iter().any(|w| l.contains(w));
    Some((if all { "all" } else { "project" }, fact.trim().to_string()))
}

// ---- pembaruan memori saat /exit (2026-12-04, usul pengguna) ----

/// Model hanya mengusulkan operasi; kode yang menulis dan menjaga file tetap padat.
pub const EXIT_SYS: &str = "You maintain a project's memory file for an AI coding assistant. From the session below, keep only what will \
matter in future sessions: decisions, conventions, preferences the user stated, project facts (names, paths, commands, versions), \
and unfinished work. Not: chit-chat, step-by-step history, things already in memory, or details any file already shows. Each fact \
is one concrete line of at most 120 characters, in the user's language. When a fact updates an existing one, REPLACE it instead of \
adding; DROP facts this session showed to be wrong or obsolete. At most 5 operations. Reply only with lines of this form:\n\
ADD: <fact>\nREPLACE <n>: <fact>\nDROP <n>\nSESSION: <one line, at most 140 characters: what this session was about and where it stopped>\n\
If nothing is worth keeping, reply NONE (a SESSION line may still be given).";

/// Fakta dari pembaruan otomatis lebih pendek dari batas `remember` (hemat token di setiap sesi).
const AUTO_CHARS: usize = 160;
const SESSION_HEAD: &str = "## Sesi terakhir";
const SESSION_KEEP: usize = 5;

#[derive(Debug, PartialEq)]
pub enum Op {
    Add(String),
    Replace(usize, String),
    Drop(usize),
}

/// Operasi dan baris sesi dari balasan model. Baris lain diabaikan; paling banyak 5 operasi.
pub fn parse_ops(text: &str) -> (Vec<Op>, Option<String>) {
    let t = text.rfind("</think>").map_or(text, |i| &text[i + 8..]);
    let (mut ops, mut session) = (vec![], None);
    for l in t.lines().map(|l| l.trim().trim_start_matches(['-', '*', ' '])) {
        let up = l.to_uppercase();
        let num = |r: &str| r.trim().split(|c: char| !c.is_ascii_digit()).next().and_then(|n| n.parse::<usize>().ok());
        if let Some(r) = up.strip_prefix("ADD:").map(|_| &l[4..]) {
            ops.push(Op::Add(r.trim().to_string()));
        } else if up.starts_with("REPLACE")
            && let Some((h, f)) = l.split_once(':')
            && let Some(n) = num(&h[7..])
        {
            ops.push(Op::Replace(n, f.trim().to_string()));
        } else if up.starts_with("DROP") && let Some(n) = num(&l[4..]) {
            ops.push(Op::Drop(n));
        } else if up.starts_with("SESSION:") {
            session = Some(l[8..].trim().to_string()).filter(|x| !x.is_empty());
        }
    }
    ops.truncate(5);
    (ops, session)
}

fn content_words(s: &str) -> Vec<String> {
    const STOP: [&str; 20] = ["yang", "dengan", "untuk", "dari", "pada", "dalam", "atau", "this", "that", "with", "from", "have",
        "will", "user", "pengguna", "proyek", "project", "sesi", "session", "ini"];
    s.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| w.chars().count() >= 4 && !STOP.contains(w)).map(String::from).collect()
}

/// Fakta berdasar percakapan: separuh kata isinya (minimal 2) ada di teks sesi. Ringkasan model kecil bisa mengarang.
fn grounded(fact: &str, session: &str) -> bool {
    let w = content_words(fact);
    let hit = w.iter().filter(|x| session.contains(x.as_str())).count();
    !w.is_empty() && hit >= 2.min(w.len()) && hit * 2 >= w.len()
}

/// (awal, akhir) bagian dengan judul `head`.
fn section_of(s: &str, head: &str) -> Option<(usize, usize)> {
    let (mut pos, mut start, mut fence) = (0, None, false);
    for l in s.split_inclusive('\n') {
        let t = l.trim_end();
        if t.starts_with("```") {
            fence = !fence;
        }
        match start {
            None if !fence && t == head => start = Some(pos),
            Some(a) if !fence && (t.starts_with("# ") || t.starts_with("## ")) => return Some((a, pos)),
            _ => {}
        }
        pos += l.len();
    }
    start.map(|a| (a, s.len()))
}

/// Terapkan operasi ke isi AGENTS.md. `session_text`: teks sesi (huruf kecil) untuk memeriksa dasar fakta.
/// Hasil: isi baru dan daftar perubahan untuk layar ("+ fakta", "~ fakta", "- fakta", "sesi: ...").
pub fn apply_exit(src: &str, ops: &[Op], session_line: Option<&str>, date: &str, session_text: &str) -> (String, Vec<String>) {
    let mut v = items(src);
    let numbered = v.clone();
    let mut notes = vec![];
    let clean = |f: &str| f.split_whitespace().collect::<Vec<_>>().join(" ").trim_start_matches(['-', '*', '#', ' ']).trim_end_matches('.').to_string();
    let ok = |f: &str| !f.is_empty() && f.chars().count() <= AUTO_CHARS && !secret(f) && grounded(f, session_text);
    let mut drop: Vec<String> = vec![];
    for op in ops {
        match op {
            Op::Drop(n) => {
                if let Some(old) = numbered.get(n.wrapping_sub(1)) {
                    drop.push(old.clone());
                }
            }
            Op::Replace(n, f) => {
                let f = clean(f);
                if let (Some(old), true) = (numbered.get(n.wrapping_sub(1)), ok(&f))
                    && let Some(i) = v.iter().position(|x| x == old)
                {
                    v[i] = f.clone();
                    notes.push(format!("~ {f}"));
                }
            }
            Op::Add(f) => {
                let f = clean(f);
                if !ok(&f) || v.iter().any(|x| key(x) == key(&f)) {
                    continue;
                }
                // Mirip fakta lama: menggantikannya, bukan menumpuk.
                if let Some(i) = v.iter().position(|x| similar(x, &f)) {
                    v[i] = f.clone();
                    notes.push(format!("~ {f}"));
                } else if v.len() < MAX_ITEMS {
                    v.push(f.clone());
                    notes.push(format!("+ {f}"));
                }
            }
        }
    }
    for d in &drop {
        if let Some(i) = v.iter().position(|x| x == d) {
            v.remove(i);
            notes.push(format!("- {d}"));
        }
    }
    let nl = if src.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = src.to_string();
    if v != items(src) {
        // `apply` dengan fakta kosong dan tanpa pengganti menolak; susun bagian memori langsung.
        let body = format!("{HEAD}{nl}{nl}{}", v.iter().map(|i| format!("- {i}{nl}")).collect::<String>());
        out = match section(&out) {
            Some((a, b)) => {
                let keep: Vec<&str> = out[a..b].lines().skip(1).filter(|l| !l.starts_with("- ")).map(str::trim_end).collect();
                let keep = keep.join(nl);
                let keep = keep.trim();
                let mid = if keep.is_empty() { body } else { body.replacen(HEAD, &format!("{HEAD}{nl}{nl}{keep}"), 1) };
                let after = out[b..].to_string();
                format!("{}{mid}{}{after}", &out[..a], if after.is_empty() { "" } else { nl })
            }
            None if out.trim().is_empty() => body,
            None => format!("{}{nl}{nl}{body}", out.trim_end()),
        };
    }
    if let Some(line) = session_line.map(clean).filter(|l| !l.is_empty() && !secret(l)) {
        let line: String = line.chars().take(AUTO_CHARS).collect();
        let entry = format!("{date}: {line}");
        let (old, a, b) = match section_of(&out, SESSION_HEAD) {
            Some((a, b)) => (out[a..b].lines().filter_map(|l| l.strip_prefix("- ")).map(String::from).collect::<Vec<_>>(), a, b),
            None => (vec![], out.len(), out.len()),
        };
        let mut lines = old;
        lines.push(entry.clone());
        let skip = lines.len().saturating_sub(SESSION_KEEP);
        let body = format!("{SESSION_HEAD}{nl}{nl}{}", lines[skip..].iter().map(|l| format!("- {l}{nl}")).collect::<String>());
        let after = out[b..].to_string();
        let before = out[..a].trim_end().to_string();
        let sep = if before.is_empty() { String::new() } else { format!("{nl}{nl}") };
        out = format!("{before}{sep}{body}{}{after}", if after.is_empty() { "" } else { nl });
        notes.push(format!("sesi: {entry}"));
    }
    (out, notes)
}

fn list(v: &[String]) -> String {
    v.iter().map(|i| format!("- {i}")).collect::<Vec<_>>().join("\n")
}

/// Untuk perintah /memory.
pub fn show(cwd: &Path) -> String {
    let mut out = vec![];
    for (name, scope) in [("Proyek ini", Scope::Project), ("Semua proyek", Scope::All)] {
        let Ok(p) = target(cwd, scope) else { continue };
        let v = items(&fs::read_to_string(&p).unwrap_or_default());
        let body = if v.is_empty() { "(kosong)".into() } else { list(&v) };
        out.push(format!("{name}: {}\n{body}", p.display()));
    }
    out.join("\n\n")
}

#[cfg(test)]
mod tests {
    #[test]
    fn pembaruan_saat_keluar_padat_dan_berdasar() {
        let src = "# Proyek\n\n## Memory\n\n- render audio pakai ffmpeg 6\n- jawab singkat\n";
        let sesi = "kita ada tema baru: sandiwara radio dengan narator dan beberapa aktor. render pakai ffmpeg 7 sekarang. file naskah di naskah/sandiwara.md".to_lowercase();
        let (ops, line) = parse_ops("<think>x</think>\nADD: Tema baru sandiwara radio: narator dan beberapa aktor\nREPLACE 1: render audio pakai ffmpeg 7\n\
            ADD: Pengguna suka kopi hitam di pagi hari\nDROP 9\nSESSION: mulai tema sandiwara radio, naskah di naskah/sandiwara.md\nADD: a\nADD: b\nADD: c");
        assert_eq!(ops.len(), 5, "maks 5 operasi");
        let (out, notes) = apply_exit(src, &ops, line.as_deref(), "2026-12-04", &sesi);
        assert!(out.contains("- Tema baru sandiwara radio: narator dan beberapa aktor\n"), "{out}");
        assert!(out.contains("- render audio pakai ffmpeg 7\n") && !out.contains("ffmpeg 6"), "{out}");
        assert!(!out.contains("kopi"), "fakta tanpa dasar di percakapan dibuang: {out}");
        assert!(out.contains("## Sesi terakhir\n\n- 2026-12-04: mulai tema sandiwara radio, naskah di naskah/sandiwara.md\n"), "{out}");
        assert!(out.starts_with("# Proyek\n\n## Memory") && notes.len() == 3, "{notes:?}");
        // Mirip fakta lama -> menggantikan; sesi hanya 5 baris terakhir.
        let mut o = out.clone();
        for i in 0..7 {
            o = apply_exit(&o, &[], Some(&format!("sesi ke {i} sandiwara")), "2026-12-05", &sesi).0;
        }
        assert_eq!(o.matches("2026-12-05: sesi ke").count(), 5);
        assert!(o.contains("sesi ke 6") && !o.contains("sesi ke 1 "), "{o}");
        let (o2, n2) = apply_exit(&out, &[Op::Add("render audio sekarang pakai ffmpeg 7 untuk sandiwara".into())], None, "x", &sesi);
        assert!(n2[0].starts_with("~ ") && o2.matches("ffmpeg").count() == 1, "{o2}");
        // Kunci tidak pernah masuk; DROP bekerja.
        let (o3, _) = apply_exit(&out, &[Op::Add("token: sk-abcdefghijklmnopqrstuvwx naskah sandiwara".into()), Op::Drop(2)], None, "x", &sesi);
        assert!(!o3.contains("sk-") && !o3.contains("jawab singkat"), "{o3}");
        assert_eq!(parse_ops("NONE"), (vec![], None));
    }

    use super::*;

    #[test]
    fn tambah_ganti_hapus() {
        let a = apply("", "Pakai pnpm", "").unwrap();
        assert_eq!(a, "## Memory\n\n- Pakai pnpm\n");
        assert!(apply(&a, " pakai  PNPM. ", "").is_err());
        let b = apply(&a, "- Jawab singkat\n# palsu", "").unwrap();
        assert_eq!(items(&b), ["Pakai pnpm", "Jawab singkat # palsu"]);
        assert!(apply(&b, "Pakai bun, bukan pnpm", "").unwrap_err().contains("Pakai pnpm"));
        assert_eq!(items(&apply(&b, "Pakai bun, bukan pnpm", "none").unwrap()).len(), 3);
        let c = apply(&b, "Pakai bun", "pnpm").unwrap();
        assert_eq!(items(&c), ["Jawab singkat # palsu", "Pakai bun"]);
        assert_eq!(items(&apply(&c, "", "Pakai bun").unwrap()), ["Jawab singkat # palsu"]);
        assert!(apply(&c, "x", "tidak ada").unwrap_err().contains("Pakai bun"));
        assert!(apply(&c, "", "").is_err());
        assert!(apply("## Memory\n- ab\n- abc\n", "x", "b").unwrap_err().contains("beberapa"));
        assert_eq!(items(&apply("## Memory\n- ab\n- abc\n", "x", "ab").unwrap()), ["abc", "x"]);
    }

    #[test]
    fn isi_lain_tetap() {
        let s = "# Proyek\r\n\r\n```\r\n## Memory\r\n```\r\n\r\n## Memory\r\ncatatan saya\r\n- lama\r\n\r\n## Lain\r\nisi\r\n";
        let r = apply(s, "baru", "").unwrap();
        assert_eq!(r, "# Proyek\r\n\r\n```\r\n## Memory\r\n```\r\n\r\n## Memory\r\n\r\ncatatan saya\r\n\r\n- lama\r\n- baru\r\n\r\n## Lain\r\nisi\r\n");
        assert_eq!(apply("# A\nisi", "baru", "").unwrap(), "# A\nisi\n\n## Memory\n\n- baru\n");
        assert!(front(s).starts_with("## Memory\r\ncatatan") && front(s).ends_with("## Lain\r\nisi"));
        assert_eq!(front("# A\n"), "# A\n");
    }

    #[test]
    fn batas_dan_rahasia() {
        let mut s = String::new();
        for i in 0..MAX_ITEMS {
            s = apply(&s, &format!("fakta {i}"), "none").unwrap();
        }
        assert!(apply(&s, "satu lagi", "none").unwrap_err().contains("penuh"));
        assert!(apply(&s, "pengganti", "fakta 0").is_ok());
        assert!(apply("", &"x".repeat(MAX_CHARS + 1), "").is_err());
        for x in ["kunci sk-abcdefghijklmnopqrst", "password: hunter22", "API_KEY = abcdef123", "-----BEGIN RSA"] {
            assert!(apply("", x, "").is_err(), "{x}");
        }
        for x in ["token disimpan di env OPENAI_API_KEY", "pakai risk-based-testing-approach", "password diambil dari pass"] {
            assert!(apply("", x, "").is_ok(), "{x}");
        }
    }

    #[test]
    fn permintaan_mengingat() {
        let w = |x| wish(x).map(|(s, f)| format!("{s}|{f}")).unwrap_or_default();
        assert_eq!(w("Ingat: pakai bun"), "project|pakai bun");
        assert_eq!(w("tolong ingat untuk semua proyek: jawab singkat"), "all|jawab singkat");
        assert_eq!(w("Ingat rilis: jumat"), "project|Ingat rilis: jumat");
        assert_eq!(w("Mulai sekarang jawab singkat"), "project|Mulai sekarang jawab singkat");
        for x in ["apa kamu ingat?", "Ingat tidak fungsi itu?", "perbaiki pemakaian memory", "ingat\nfoo"] {
            assert_eq!(w(x), "", "{x}");
        }
    }

    #[test]
    fn file_tujuan() {
        let d = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test/memory");
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("p/.git")).unwrap();
        fs::create_dir_all(d.join("p/sub")).unwrap();
        let p = fs::canonicalize(d.join("p")).unwrap();
        let sub = p.join("sub");
        assert_eq!(target_in(&sub, Scope::Project, None).unwrap(), p.join("AGENTS.md"));
        fs::write(p.join("CLAUDE.md"), "x").unwrap();
        assert_eq!(target_in(&sub, Scope::Project, None).unwrap(), p.join("CLAUDE.md"));
        assert_eq!(target_in(&sub, Scope::All, Some(d.join("g/AGENTS.md"))).unwrap(), d.join("g/AGENTS.md"));
        assert!(target_in(&sub, Scope::All, None).is_err());
        #[cfg(unix)]
        {
            fs::write(d.join("luar.md"), "x").unwrap();
            std::os::unix::fs::symlink(d.join("luar.md"), p.join("AGENTS.md")).unwrap();
            assert!(target_in(&sub, Scope::Project, None).is_err());
        }
    }
}
