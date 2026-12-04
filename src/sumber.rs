//! Gerbang sumber: klaim yang bisa diperiksa di jawaban akhir harus punya sumber. Tahap pertama hanya DOI.
//! Juga DOI baru di file yang ditulis giliran itu (naskah .md/.tex/.bib): uji asap E15b menunjukkan model menulis
//! paragraf dan daftar pustaka ke file, sehingga DOI karangannya tidak pernah lewat jawaban akhir.
//!
//! DOI dianggap bersumber bila muncul di hasil tool giliran itu (pencarian, file lokal yang dibaca). Selain itu
//! diresolusi ke Crossref lalu DataCite: tidak terdaftar = kemungkinan karangan; terdaftar tetapi judulnya tidak
//! cocok dengan teks di sekitarnya = DOI ditempel ke referensi lain. Pemeriksaan tidak memakai LLM.
//! Bila jawaban menyebut Scopus atau Web of Science, tiap DOI juga diperiksa ke indeks itu (butuh `SCOPUS_API_KEY` /
//! `WOS_API_KEY`; tanpa kunci ditandai belum diperiksa).
//! `LLMY_SUMBER`: `on` (bawaan: dikembalikan ke model sekali, lalu ditandai), `tandai` (hanya ditandai), `off`,
//! `ketat` (E16, usul pengguna 2026-12-03): seperti `on`, ditambah tahun dan penulis pertama dibanding registry, entri
//! `.bib` baru wajib ber-DOI, dan tool `bibtex` (llmy menulis entri resmi dari Crossref/DataCite, bukan model).

use crate::cancel::Cancel;
use regex_lite::Regex;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Off,
    Mark,
    On,
    Strict,
}

impl Mode {
    pub fn from_env() -> Self {
        match crate::provider::env("LLMY_SUMBER").as_deref() {
            Some("off") => Mode::Off,
            Some("tandai") => Mode::Mark,
            Some("ketat") => Mode::Strict,
            _ => Mode::On,
        }
    }

    /// DOI yang gagal dikembalikan ke model (sekali) sebelum ditandai.
    pub fn feeds(self) -> bool {
        matches!(self, Mode::On | Mode::Strict)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// Ada di hasil tool giliran ini.
    Sourced,
    /// Terdaftar dan judulnya cocok (atau tidak ada judul yang ditulis di dekatnya).
    Registered,
    /// Tidak terdaftar di Crossref maupun DataCite.
    Missing,
    /// Terdaftar, tetapi dengan judul lain.
    Mismatch(String),
    /// Mode ketat: data terdaftar (judul, penulis pertama, tahun) tidak cocok dengan rujukan yang ditulis.
    Differs(String),
    /// Mode ketat: entri `.bib` baru tanpa DOI (`doi` Finding berisi `@kunci`).
    NoDoi,
    /// Tidak bisa diperiksa (tanpa izin web, atau jaringan gagal).
    Unchecked(String),
}

/// Hasil pemeriksaan satu indeks (Scopus/WoS) untuk satu DOI.
#[derive(Clone, Debug, PartialEq)]
pub enum Idx {
    Yes,
    No,
    Unchecked(String),
}

#[derive(Clone, Debug)]
pub struct Finding {
    pub doi: String,
    /// File tempat DOI itu ditulis (relatif ke folder kerja); None = jawaban akhir.
    pub file: Option<String>,
    pub status: Status,
    /// (nama indeks, hasil), hanya untuk indeks yang disebut jawaban.
    pub index: Vec<(&'static str, Idx)>,
}

impl Finding {
    pub fn bad(&self) -> bool {
        matches!(self.status, Status::Missing | Status::Mismatch(_) | Status::Differs(_) | Status::NoDoi)
            || self.index.iter().any(|(_, i)| *i == Idx::No)
    }
}

/// Indeks yang disebut jawaban: ("scopus", "Scopus", env kunci), ("wos", "Web of Science", ...).
pub fn index_claims(answer: &str) -> Vec<(&'static str, &'static str, &'static str)> {
    static WOS: OnceLock<Regex> = OnceLock::new();
    let a = answer.to_lowercase();
    let mut v = vec![];
    if a.contains("scopus") {
        v.push(("scopus", "Scopus", "SCOPUS_API_KEY"));
    }
    if a.contains("web of science") || re(&WOS, r"\bwos\b").is_match(&a) {
        v.push(("wos", "Web of Science", "WOS_API_KEY"));
    }
    v
}

fn label(name: &str) -> &'static str {
    if name == "wos" { "Web of Science" } else { "Scopus" }
}

fn re(cell: &'static OnceLock<Regex>, p: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(p).unwrap())
}

/// DOI di teks, huruf kecil, tanpa tanda baca penutup; urutan pertama muncul, tanpa duplikat.
/// E17: `\_` LaTeX dibaca `_`, dan tautan Markdown `[10.x/y](https://doi.org/10.x/y)` dipotong di `](` (dulu terbaca sebagai
/// satu DOI panjang yang "tidak terdaftar").
pub fn dois(text: &str) -> Vec<String> {
    static DOI: OnceLock<Regex> = OnceLock::new();
    let text = text.replace("\\_", "_");
    let mut seen = HashSet::new();
    let mut out = vec![];
    for m in re(&DOI, r#"\b10\.\d{4,9}/[^\s"'<>`]+"#).find_iter(&text) {
        let d = m.as_str().split("](").next().unwrap_or_default().trim_end_matches(['.', ',', ';', ':', ')', ']', '}', '*', '_', '>']).to_lowercase();
        if d.len() > 8 && seen.insert(d.clone()) {
            out.push(d);
        }
    }
    out
}

/// Kalimat hasil tool `doi`/`datacite` untuk DOI yang tidak ada di kedua registry (`web::unregistered`).
pub const UNREGISTERED: &str = "tidak terdaftar di Crossref maupun DataCite";

/// DOI yang bersumber dari hasil tool: semua DOI di teks, kecuali yang dinyatakan tidak terdaftar oleh tool itu sendiri
/// (E15c: DOI yang dicek lalu ditolak tool tetap dipakai model, dan lolos sebagai "bersumber").
pub fn sources(text: &str) -> Vec<String> {
    let refuted: HashSet<String> = text.lines().filter(|l| l.contains(UNREGISTERED)).flat_map(dois).collect();
    dois(text).into_iter().filter(|d| !refuted.contains(d)).collect()
}

/// Satu entri BibTeX: kunci, DOI (field `doi`, atau DOI di mana pun di entri), dan teks utuhnya.
#[derive(Clone, Debug, PartialEq)]
pub struct BibEntry {
    pub key: String,
    pub doi: Option<String>,
    pub text: String,
}

/// Entri BibTeX di teks (`@type{kunci, ...}` dengan kurung kurawal seimbang). `@comment`/`@string`/`@preamble` dilewati.
pub fn bib_entries(text: &str) -> Vec<BibEntry> {
    static START: OnceLock<Regex> = OnceLock::new();
    let mut out = vec![];
    let mut from = 0;
    while let Some(m) = re(&START, r"@([A-Za-z]+)\s*\{").find_at(text, from) {
        let kind = text[m.start() + 1..m.end() - 1].trim().to_lowercase();
        let (mut depth, mut end) = (0i32, None);
        for (i, c) in text[m.end() - 1..].char_indices() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(m.end() - 1 + i + 1);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(end) = end else { break };
        from = end;
        if ["comment", "string", "preamble"].contains(&kind.as_str()) {
            continue;
        }
        let body = &text[m.end()..end - 1];
        let key = body.split(',').next().unwrap_or("").trim().to_string();
        let entry = &text[m.start()..end];
        let doi = bib_field(entry, "doi").and_then(|d| dois(&d).into_iter().next()).or_else(|| dois(entry).into_iter().next());
        out.push(BibEntry { key, doi, text: entry.to_string() });
    }
    out
}

/// Kunci semua entri BibTeX di teks.
pub fn bib_keys(text: &str) -> HashSet<String> {
    bib_entries(text).into_iter().map(|e| e.key).collect()
}

/// Isi field BibTeX (`name = {..}`, `name = ".."`, atau `name = kata`), tanpa kurung luar.
pub fn bib_field(entry: &str, name: &str) -> Option<String> {
    // ASCII saja: panjang byte tetap sama, jadi indeks `low` berlaku untuk `entry`.
    let low = entry.to_ascii_lowercase();
    let mut at = 0;
    while let Some(i) = low[at..].find(name).map(|i| i + at) {
        at = i + name.len();
        let before = low[..i].chars().next_back();
        if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
            continue;
        }
        let rest = low[at..].trim_start();
        let Some(rest) = rest.strip_prefix('=') else { continue };
        let start = entry.len() - rest.len();
        let v = entry[start..].trim_start();
        let off = entry.len() - v.len();
        let mut chars = v.char_indices();
        return match chars.next()?.1 {
            '{' => {
                let mut depth = 0;
                for (j, c) in v.char_indices() {
                    match c {
                        '{' => depth += 1,
                        '}' => {
                            depth -= 1;
                            if depth == 0 {
                                return Some(entry[off + 1..off + j].replace(['{', '}'], "").trim().to_string());
                            }
                        }
                        _ => {}
                    }
                }
                None
            }
            '"' => v[1..].find('"').map(|j| v[1..1 + j].replace(['{', '}'], "").trim().to_string()),
            _ => Some(v.split([',', '}', '\n']).next().unwrap_or("").trim().to_string()),
        };
    }
    None
}

/// Kunci rapi dari penulis pertama dan tahun (Schwartz2020), unik terhadap `taken` (a, b, ...).
pub fn bib_key(entry: &str, taken: &HashSet<String>) -> String {
    let first = bib_field(entry, "author").unwrap_or_default();
    let first = first.split(" and ").next().unwrap_or("").trim().to_string();
    let fam = match first.split_once(',') {
        Some((f, _)) => f.to_string(),
        None => first.split_whitespace().last().unwrap_or("").to_string(),
    };
    let fam: String = fold(&fam).chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    let mut fam = if fam.is_empty() { "ref".to_string() } else { fam };
    fam[..1].make_ascii_uppercase();
    let year: String = bib_field(entry, "year").unwrap_or_default().chars().filter(char::is_ascii_digit).take(4).collect();
    let base = format!("{fam}{year}");
    if !taken.contains(&base) {
        return base;
    }
    ('a'..='z').map(|c| format!("{base}{c}")).find(|k| !taken.contains(k)).unwrap_or(base)
}

/// Entri BibTeX satu field per baris dengan kunci baru; isi field tidak diubah.
pub fn pretty_bib(entry: &str, key: &str) -> Option<String> {
    let at = entry.find('@')?;
    let open = entry[at..].find('{')? + at;
    let kind = entry[at + 1..open].trim().to_lowercase();
    let body = &entry[open + 1..entry.rfind('}')?];
    let (mut parts, mut cur, mut depth, mut quote) = (vec![], String::new(), 0i32, false);
    for c in body.chars() {
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            '"' if depth == 0 => quote = !quote,
            ',' if depth == 0 && !quote => {
                parts.push(std::mem::take(&mut cur));
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    parts.push(cur);
    let fields: Vec<String> = parts
        .iter()
        .skip(1)
        .filter_map(|p| {
            let (k, v) = p.split_once('=')?;
            Some(format!("  {} = {}", k.trim().to_lowercase(), v.split_whitespace().collect::<Vec<_>>().join(" ")))
        })
        .collect();
    if fields.is_empty() {
        return None;
    }
    Some(format!("@{kind}{{{key},\n{}\n}}", fields.join(",\n")))
}

/// Kata bermakna minimal di blok rujukan sebelum DOI bersumber dinilai judulnya.
const SOURCED_MIN: usize = 8;

const STOP: [&str; 24] = [
    "with", "from", "that", "this", "their", "using", "into", "over", "under", "about", "through", "between", "dengan",
    "dalam", "untuk", "pada", "yang", "dari", "atau", "and", "the", "for", "are", "terhadap",
];

fn words(s: &str) -> HashSet<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|w| w.chars().count() >= 4 && !STOP.contains(&w.as_str()) && !w.chars().all(|c| c.is_ascii_digit()))
        .collect()
}

/// Blok rujukan tempat DOI itu: dari baris DOI ke atas, paling banyak 6 baris, berhenti di baris kosong, pemisah
/// `---`, atau baris yang memuat DOI lain. Rujukan satu baris maupun Markdown bertingkat (judul sebagai heading lalu
/// Penulis/Tahun/Venue/DOI) tertangkap; versi dua baris membuat judul Markdown tidak terbaca (uji asap E15).
/// Entri BibTeX (`@article{...`) diambil utuh: `title` bisa jauh di atas atau di bawah `doi`.
#[cfg(test)]
fn context(answer: &str, doi: &str) -> String {
    contexts(answer, doi).into_iter().next().unwrap_or_default()
}

/// Blok rujukan untuk setiap kemunculan DOI. Judul dianggap cocok bila salah satunya cocok: E15b, DOI yang benar
/// muncul lebih dulu di kalimat paragraf (tanpa judul), lalu di daftar pustaka dengan judulnya.
fn contexts(answer: &str, doi: &str) -> Vec<String> {
    let lines: Vec<String> = answer.lines().map(|l| l.to_lowercase().replace("\\_", "_")).collect();
    lines.iter().enumerate().filter(|(_, l)| l.contains(doi)).map(|(i, _)| block(&lines, i, doi)).collect()
}

fn block(lines: &[String], i: usize, doi: &str) -> String {
    let entry = |l: &str| {
        let t = l.trim_start();
        t.starts_with('@') && t[1..].trim_start_matches(|c: char| c.is_ascii_alphabetic()).trim_start().starts_with('{')
    };
    let mut up = i;
    while up > 0 && i - up < 40 && !entry(&lines[up]) && !lines[up - 1].trim().is_empty() {
        up -= 1;
    }
    if entry(&lines[up]) {
        let mut end = i;
        while end + 1 < lines.len() && end - i < 40 && !entry(&lines[end + 1]) && !lines[end + 1].trim().is_empty() {
            end += 1;
        }
        return lines[up..=end].join(" ").replace(doi, " ");
    }
    let mut from = i;
    while from > 0 && i - from < 6 {
        let l = lines[from - 1].trim();
        if l.is_empty() || l.chars().all(|c| c == '-' || c == '*' || c == '_') || !dois(l).is_empty() {
            break;
        }
        from -= 1;
    }
    lines[from..=i].join(" ").replace(doi, " ")
}

/// Judul terdaftar dibanding teks yang ditulis model di dekat DOI. Tanpa teks berarti (hanya DOI) tidak dinilai.
#[cfg(test)]
pub fn title_matches(title: &str, ctx: &str) -> bool {
    title_fits(title, ctx, 3)
}

/// Seperti `title_matches`, tetapi teks dengan kurang dari `min` kata bermakna tidak dinilai.
fn title_fits(title: &str, ctx: &str, min: usize) -> bool {
    if untitled_entry(ctx) {
        return true;
    }
    let t = words(title);
    let c = words(ctx);
    if t.is_empty() || c.len() < min {
        return true;
    }
    let hit = t.iter().filter(|w| c.contains(*w)).count();
    hit * 2 >= t.len()
}

/// Entri BibTeX tanpa field `title`: judulnya tidak bisa dinilai. E17: entri resmi Crossref untuk sebagian DOI tidak memuat
/// `title` dan `author`, lalu seluruh entri (jurnal, penerbit, ISSN) terbaca sebagai judul lain.
fn untitled_entry(ctx: &str) -> bool {
    ctx.trim_start().starts_with('@') && bib_field(ctx, "title").is_none()
}

/// Teks yang diperiksa: jawaban akhir (`file` None) atau file yang ditulis giliran ini; DOI di `skip` (sudah ada di
/// file sebelum giliran) tidak diperiksa.
pub struct Doc<'a> {
    pub file: Option<String>,
    pub text: &'a str,
    pub skip: HashSet<String>,
    /// Kunci entri BibTeX yang sudah ada sebelum giliran (mode ketat: entri lama tanpa DOI tidak dipersoalkan).
    pub old_keys: HashSet<String>,
}

#[cfg(test)]
/// Periksa semua DOI di jawaban. `sources`: DOI yang muncul di hasil tool giliran ini. `online`: boleh ke registry.
pub fn check(answer: &str, sources: &HashSet<String>, online: bool, cancel: &Cancel) -> Vec<Finding> {
    check_docs(&[Doc { file: None, text: answer, skip: HashSet::new(), old_keys: HashSet::new() }], sources, online, false, cancel)
}

/// DOI yang akan diperiksa di semua teks (untuk jejak dan keputusan memeriksa).
pub fn doc_dois(docs: &[Doc]) -> Vec<String> {
    docs.iter().flat_map(|d| dois(d.text).into_iter().filter(|x| !d.skip.contains(x))).collect()
}

/// Seperti `check`, untuk jawaban dan file; tiap DOI diresolusi sekali, judul dibanding blok rujukan di teksnya sendiri.
pub fn check_docs(docs: &[Doc], sources: &HashSet<String>, online: bool, strict: bool, cancel: &Cancel) -> Vec<Finding> {
    check_docs_in(docs, sources, online, strict, cancel, &mut HashMap::new())
}

/// `reg`: hasil registry per DOI (uji mengisinya lebih dulu, tanpa jaringan).
fn check_docs_in(docs: &[Doc], sources: &HashSet<String>, online: bool, strict: bool, cancel: &Cancel,
                 reg: &mut HashMap<String, Result<Option<crate::web::Meta>, String>>) -> Vec<Finding> {
    let mut out = vec![];
    let all: Vec<&str> = docs.iter().map(|d| d.text).collect();
    for d in docs {
        out.extend(check_one(d, &all, sources, online, strict, cancel, reg));
        if strict && d.file.as_deref().is_some_and(|f| f.to_lowercase().ends_with(".bib")) {
            // Entri baru tanpa DOI tidak bisa diperiksa: model diminta mengambilnya lewat tool bibtex.
            for e in bib_entries(d.text) {
                if e.doi.is_none() && !d.old_keys.contains(&e.key) {
                    out.push(Finding { doi: format!("@{}", e.key), file: d.file.clone(), status: Status::NoDoi, index: vec![] });
                }
            }
        }
    }
    out
}

/// Mode ketat: satu blok rujukan dibanding data registry. Some(true) cocok, Some(false) bertentangan, None tidak bisa
/// dinilai (blok terlalu pendek, tanpa tahun, tanpa nama penulis).
fn verdict(m: &crate::web::Meta, ctx: &str, min: usize) -> Option<bool> {
    static YEAR: OnceLock<Regex> = OnceLock::new();
    let mut known = vec![];
    if !words(&m.title).is_empty() && words(ctx).len() >= min {
        known.push(title_fits(&m.title, ctx, min));
    }
    // Tahun: selisih 1 diterima (versi daring vs cetak, pracetak vs terbit).
    if let Some(y) = m.year {
        let ys: Vec<u32> = re(&YEAR, r"\b(19|20)\d\d\b").find_iter(ctx).filter_map(|x| x.as_str().parse().ok()).collect();
        if !ys.is_empty() {
            known.push(ys.iter().any(|x| x.abs_diff(y) <= 1));
        }
    }
    // Penulis pertama: hanya bila blok jelas menyebut penulis (field author BibTeX, atau "et al.").
    // Registry tidak selalu memisahkan nama keluarga (Zenodo/DataCite: "Divyanshu Sharma", "M. Centra"): cocok bila salah satu
    // kata nama (>= 3 huruf) ada. Lebih dari 4 kata = nama lembaga, tidak dinilai. E16: 14 dari 15 tanda palsu mode ketat
    // berasal dari nama lengkap, penulis lembaga, dan tanda hubung U+2010.
    let fam = fold(&m.family);
    let parts: Vec<&str> = fam.split(|c: char| !c.is_alphanumeric() && c != '-').map(|w| w.trim_matches('-')).filter(|w| w.chars().count() >= 3).collect();
    if !parts.is_empty() && fam.split_whitespace().count() <= 4 {
        let hit = |s: &str| parts.iter().any(|p| s.contains(p));
        if let Some(a) = bib_field(ctx, "author") {
            known.push(hit(&fold(&a)));
        } else if fold(ctx).contains("et al") {
            known.push(hit(&fold(ctx)));
        }
    }
    if known.is_empty() { None } else { Some(known.iter().all(|k| *k)) }
}

/// Huruf kecil tanpa diakritik Latin umum (Müller = muller), tanda hubung Unicode jadi '-', aksen LaTeX dibuang
/// (`g{\"o}kg{\"o}z` = gokgoz, `faz{\i}l` = fazil; E16).
pub(crate) fn fold(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| !matches!(c, '{' | '}' | '\\' | '"' | '`' | '^' | '~' | '\''))
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' => 'a',
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ę' => 'e',
            'ì' | 'í' | 'î' | 'ï' | 'ī' => 'i',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' => 'o',
            'ù' | 'ú' | 'û' | 'ü' | 'ū' => 'u',
            'ñ' | 'ń' => 'n',
            'ç' | 'ć' | 'č' => 'c',
            'ý' | 'ÿ' => 'y',
            'š' | 'ś' => 's',
            'ž' | 'ź' | 'ż' => 'z',
            'ł' => 'l',
            'ı' => 'i',
            '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2013}' | '\u{2014}' | '\u{2212}' => '-',
            c => c,
        })
        .collect()
}

fn describe(m: &crate::web::Meta) -> String {
    let who = match (m.family.is_empty(), m.year) {
        (false, Some(y)) => format!(" ({}, {y})", m.family),
        (false, None) => format!(" ({})", m.family),
        (true, Some(y)) => format!(" ({y})"),
        (true, None) => String::new(),
    };
    format!("\"{}\"{who}", m.title.chars().take(120).collect::<String>())
}

/// `all`: semua teks giliran ini (jawaban + file). Judul, tahun, dan penulis dicocokkan dengan blok rujukan DOI itu di teks mana
/// pun (E17: ringkasan "Upreti et al., DOI X ✓" di jawaban, rujukan lengkapnya di file yang ditulis).
fn check_one(d: &Doc, all: &[&str], sources: &HashSet<String>, online: bool, strict: bool, cancel: &Cancel,
             reg: &mut HashMap<String, Result<Option<crate::web::Meta>, String>>) -> Vec<Finding> {
    let answer = d.text;
    let claims = index_claims(answer);
    dois(answer)
        .into_iter()
        .filter(|x| !d.skip.contains(x))
        .map(|doi| {
            let ctx: Vec<String> = all.iter().flat_map(|t| contexts(t, &doi)).collect();
            let fits = |t: &str, min: usize| ctx.iter().any(|c| title_fits(t, c, min));
            // Ketat: tidak ada blok yang cocok, dan setidaknya satu bertentangan (judul, tahun, atau penulis pertama).
            let differs = |m: &crate::web::Meta, min: usize| {
                let v: Vec<Option<bool>> = ctx.iter().map(|c| verdict(m, c, min)).collect();
                !v.contains(&Some(true)) && v.contains(&Some(false))
            };
            let mut lookup = || reg.entry(doi.clone()).or_insert_with(|| crate::web::doi_meta(&doi, cancel)).clone();
            let status = if sources.contains(&doi) {
                // Bersumber tetap dicek judulnya (E15b: model membaca judul asli lewat tool doi lalu menempelkan DOI itu
                // ke judul lain). Hanya bila teksnya cukup panjang untuk memuat judul (>= SOURCED_MIN kata), supaya
                // rujukan singkat "Li et al. (2020), IEEE SPM" tidak dianggap salah. Tidak terdaftar tetap bersumber (DOI lokal).
                match online.then(&mut lookup) {
                    Some(Ok(Some(m))) if strict && differs(&m, SOURCED_MIN) => Status::Differs(describe(&m)),
                    Some(Ok(Some(m))) if !strict && !fits(&m.title, SOURCED_MIN) => Status::Mismatch(m.title),
                    _ => Status::Sourced,
                }
            } else if !online {
                Status::Unchecked("tool internet tidak diizinkan".into())
            } else {
                match lookup() {
                    Ok(None) => Status::Missing,
                    Ok(Some(m)) if strict && differs(&m, 3) => Status::Differs(describe(&m)),
                    Ok(Some(_)) if strict => Status::Registered,
                    Ok(Some(m)) if fits(&m.title, 3) => Status::Registered,
                    Ok(Some(m)) => Status::Mismatch(m.title),
                    Err(e) => Status::Unchecked(e.chars().take(80).collect()),
                }
            };
            let index = if status == Status::Missing {
                vec![]
            } else {
                claims
                    .iter()
                    .map(|(name, _, var)| {
                        let r = if !online {
                            Idx::Unchecked("tool internet tidak diizinkan".into())
                        } else if crate::web::secret(var).is_none() {
                            Idx::Unchecked(format!("pasang {var} lewat llmy setup"))
                        } else {
                            match crate::web::indexed(name, &doi, cancel) {
                                Ok(true) => Idx::Yes,
                                Ok(false) => Idx::No,
                                Err(e) => Idx::Unchecked(e.chars().take(80).collect()),
                            }
                        };
                        (*name, r)
                    })
                    .collect()
            };
            Finding { doi, file: d.file.clone(), status, index }
        })
        .collect()
}

fn at(x: &Finding, word: &str) -> String {
    match &x.file {
        Some(f) => format!("{} ({word} {f})", x.doi),
        None => x.doi.clone(),
    }
}

/// Ringkasan satu baris untuk jejak tool.
pub fn summary(f: &[Finding]) -> String {
    let n = |p: fn(&Status) -> bool| f.iter().filter(|x| p(&x.status)).count();
    let mut parts = vec![format!("{} DOI", f.len())];
    for (k, label) in [
        (n(|s| matches!(s, Status::Sourced)), "bersumber"),
        (n(|s| matches!(s, Status::Registered)), "terdaftar"),
        (n(|s| matches!(s, Status::Missing)), "tidak terdaftar"),
        (n(|s| matches!(s, Status::Mismatch(_))), "judul beda"),
        (n(|s| matches!(s, Status::Differs(_))), "data beda"),
        (n(|s| matches!(s, Status::NoDoi)), "entri tanpa DOI"),
        (n(|s| matches!(s, Status::Unchecked(_))), "belum diperiksa"),
    ] {
        if k > 0 {
            parts.push(format!("{k} {label}"));
        }
    }
    for name in ["scopus", "wos"] {
        let r: Vec<&Idx> = f.iter().flat_map(|x| x.index.iter().filter(|(n, _)| *n == name).map(|(_, i)| i)).collect();
        if !r.is_empty() {
            let yes = r.iter().filter(|i| ***i == Idx::Yes).count();
            let un = r.iter().filter(|i| matches!(i, Idx::Unchecked(_))).count();
            parts.push(if un == r.len() { format!("{} belum diperiksa", label(name)) } else { format!("{} {yes}/{}", label(name), r.len() - un) });
        }
    }
    parts.join(", ")
}

/// Pesan untuk model (bukan dari pengguna): DOI yang gagal dan apa yang harus dilakukan.
pub fn feedback(f: &[Finding]) -> String {
    let files = f.iter().any(|x| x.file.is_some());
    let mut s = format!("Source check by llmy (not the user): some DOIs in your final answer{} could not be confirmed.\n",
                        if files { " or in files you wrote" } else { "" });
    for x in f.iter().filter(|x| x.bad()) {
        let d = at(x, "in");
        match &x.status {
            Status::Missing => s += &format!("- {d}: not registered in Crossref or DataCite; it is probably invented.\n"),
            Status::Mismatch(t) => s += &format!("- {d}: registered with the title \"{t}\", which does not match the reference you wrote.\n"),
            Status::Differs(m) => s += &format!("- {d}: registered as {m}; the title, first author, or year you wrote does not match.\n"),
            Status::NoDoi => s += &format!("- BibTeX entry {d}: no DOI, so it cannot be checked. Add the work with the bibtex tool \
                                           (find its DOI with openalex); keep it without DOI only if the work truly has none (book, website).\n"),
            _ => {}
        }
        for (n, i) in &x.index {
            if *i == Idx::No {
                s += &format!("- {d}: not found in {}, although your text mentions {}.\n", label(n), label(n));
            }
        }
    }
    s + &format!("Look them up with the doi, datacite, or openalex tool and correct or remove them{}. If you cannot confirm a \
                  reference, say clearly that it is unverified. Never invent a DOI.", if files { " (fix the files too)" } else { "" })
}

/// Pesan untuk pengguna tentang yang masih bermasalah atau belum diperiksa.
pub fn warning(f: &[Finding]) -> Option<String> {
    let mut lines = vec![];
    for x in f {
        let d = at(x, "di");
        match &x.status {
            Status::Missing => lines.push(format!("  {d}: tidak terdaftar di Crossref/DataCite (kemungkinan karangan)")),
            Status::Mismatch(t) => lines.push(format!("  {d}: terdaftar dengan judul lain: \"{}\"", t.chars().take(120).collect::<String>())),
            Status::Differs(m) => lines.push(format!("  {d}: terdaftar sebagai karya lain: {m}")),
            Status::NoDoi => lines.push(format!("  entri {d}: tanpa DOI, tidak bisa diperiksa")),
            Status::Unchecked(why) => lines.push(format!("  {d}: belum diperiksa ({why})")),
            _ => {}
        }
        for (n, i) in &x.index {
            match i {
                Idx::No => lines.push(format!("  {d}: tidak ditemukan di {}", label(n))),
                Idx::Unchecked(why) => lines.push(format!("  {d}: terindeks {} belum diperiksa ({why})", label(n))),
                Idx::Yes => {}
            }
        }
    }
    (!lines.is_empty()).then(|| format!("⚠ Periksa sumber: DOI berikut belum terkonfirmasi; jangan dipakai sebelum dicek.\n{}", lines.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doi_diambil_dari_teks() {
        let t = "Lihat https://doi.org/10.18653/v1/2023.acl-long.910. Juga (doi:10.48550/arXiv.2310.11511) dan \
                 **10.1145/3381831**, lagi 10.1145/3381831; bukan 10.12/x.";
        assert_eq!(dois(t), vec!["10.18653/v1/2023.acl-long.910", "10.48550/arxiv.2310.11511", "10.1145/3381831"]);
        // E17: tautan Markdown (lengan on halusinasi/alami-0) dan `\_` LaTeX (bebanlistrik/bib-1).
        let md = "| [10.18653/v1/2023.emnlp-main.557](https://doi.org/10.18653/v1/2023.emnlp-main.557) ✅ |";
        assert_eq!(dois(md), vec!["10.18653/v1/2023.emnlp-main.557"]);
        assert_eq!(dois("doi = {10.1007/978-981-16-8515-6\\_58}"), vec!["10.1007/978-981-16-8515-6_58"]);
        assert_eq!(contexts("Salleh (2022). Load forecasting LSTM. 10.1007/978-981-16-8515-6\\_58", "10.1007/978-981-16-8515-6_58").len(), 1);
    }

    #[test]
    fn judul_dari_semua_teks_giliran() {
        // E17 fedlearn/alami-0 (ketat): ringkasan tanpa judul di jawaban, rujukan lengkap di file yang ditulis.
        let doi = "10.32604/cmes.2024.048932";
        let m = crate::web::Meta { title: "A Comprehensive Survey on Federated Learning in the Healthcare Area: Concept and Applications".into(),
                                   year: Some(2024), family: "Upreti".into() };
        let jawab = format!("2. **Semua DOI lain** - Semua telah diverifikasi dan sesuai dengan data Crossref/DataCite:\n   - ✅ {doi} (Upreti et al.)");
        let file = format!("Upreti, D., Yang, E. (2024). A Comprehensive Survey on Federated Learning in the Healthcare Area: Concept and \
                            Applications. Computer Modeling in Engineering & Sciences. https://doi.org/{doi}");
        fn doc<'a>(f: Option<&str>, text: &'a str) -> Doc<'a> {
            Doc { file: f.map(Into::into), text, skip: HashSet::new(), old_keys: HashSet::new() }
        }
        let src: HashSet<String> = [doi.to_string()].into();
        let run = |docs: &[Doc]| {
            let mut reg = HashMap::from([(doi.to_string(), Ok(Some(m.clone())))]);
            check_docs_in(docs, &src, true, true, &Cancel::default(), &mut reg)
        };
        let f = run(&[doc(None, &jawab), doc(Some("pendahuluan.md"), &file)]);
        assert!(f.iter().all(|x| !x.bad()), "{f:?}");
        // Tanpa file, ringkasan saja tetap ditandai (aturan judul tidak dilonggarkan).
        assert!(run(&[doc(None, &jawab)]).iter().any(|x| x.bad()));
    }

    #[test]
    fn entri_resmi_tanpa_judul() {
        // E17 diabetes/bib-1: entri resmi Crossref (tool bibtex) tanpa title dan author.
        let m = crate::web::Meta { title: "Machine Learning Techniques for Screening and Diagnosis of Diabetes: a Survey".into(), year: Some(2019), family: "".into() };
        let bib = "@article{Ref2019,\n  volume = {26},\n  issn = {1848-6339},\n  url = {http://dx.doi.org/10.17559/tv-20190421122826},\n  \
                   doi = {10.17559/tv-20190421122826},\n  number = {3},\n  journal = {Tehnicki vjesnik - Technical Gazette},\n  \
                   publisher = {University of Slavonski Brod},\n  year = {2019},\n  month = June\n}";
        let c = contexts(bib, "10.17559/tv-20190421122826");
        assert!(c.iter().all(|x| verdict(&m, x, 3) == Some(true)), "{c:?}");
        assert!(c.iter().all(|x| title_fits(&m.title, x, 3)));
        // Entri dengan judul lain tetap ketahuan.
        let lain = bib.replace("volume = {26}", "title = {Smoking and inequalities in mortality in European countries}, volume = {26}");
        assert!(contexts(&lain, "10.17559/tv-20190421122826").iter().all(|x| verdict(&m, x, 3) == Some(false)));
    }

    #[test]
    fn judul_dibanding_teks_sekitar() {
        let ans = "Referensi:\n1. Schwartz et al. (2020). Green AI efficiency research. Communications of the ACM.\n   doi:10.1145/3381831\n\
                   2. Smith (2021). Deep learning for protein folding in yeast. Nature. 10.1145/3381831x";
        assert!(title_matches("Green AI", &context(ans, "10.1145/3381831")));
        assert!(!title_matches("Energy and Policy Considerations for Deep Learning in NLP",
                               "smith (2021). protein folding in yeast cells. nature biotechnology."));
        // Hanya DOI tanpa teks: tidak dinilai.
        assert!(title_matches("Apa saja", "doi: "));
        // Markdown bertingkat (seperti jawaban qwen3.5:9b di uji asap E15): judul 4 baris di atas DOI.
        let md = "### **1. Green AI**\n- **Penulis:** Schwartz, Dodge, Smith, Etzioni\n- **Tahun:** 2020\n- **Venue:** CACM\n\
                  - **DOI:** https://doi.org/10.1145/3381831\n\n---\n\n### **2. Energy and Policy Considerations for Deep Learning in NLP**\n\
                  - **Penulis:** Strubell\n- **DOI:** 10.18653/v1/p19-1355";
        assert!(title_matches("Green AI", &context(md, "10.1145/3381831")), "{}", context(md, "10.1145/3381831"));
        assert!(title_matches("Energy and Policy Considerations for Deep Learning in NLP", &context(md, "10.18653/v1/p19-1355")));
        // Blok berhenti di DOI sebelumnya: judul rujukan 1 tidak dipakai untuk rujukan 2.
        let rapat = "1. Green AI. CACM. 10.1145/3381831\n2. Smith. Protein folding in yeast cells. Nature. 10.9999/x.1";
        assert!(!context(rapat, "10.9999/x.1").contains("green"));
    }

    #[test]
    fn doi_yang_ditolak_tool_bukan_sumber() {
        let tolak = format!("DOI 10.9999/x.1 {}: kemungkinan besar karangan.", UNREGISTERED);
        assert!(sources(&tolak).is_empty());
        // Hasil lain yang menyebut DOI tetap sumber, termasuk DOI lain di hasil yang sama.
        let campur = format!("{tolak}\nLihat juga 10.1145/3381831 (Green AI).");
        assert_eq!(sources(&campur), vec!["10.1145/3381831"]);
        assert_eq!(sources("Green AI. 10.1145/3381831"), vec!["10.1145/3381831"]);
    }

    #[test]
    fn judul_dari_kemunculan_mana_pun() {
        let t = "Jejak karbon pelatihan besar (Patterson et al., 2021; DOI: 10.48550/arxiv.2104.10350) makin disorot.\n\n\
                 1. Patterson, D. (2021). Carbon Emissions and Large Neural Network Training. arXiv. 10.48550/arxiv.2104.10350";
        let c = contexts(t, "10.48550/arxiv.2104.10350");
        assert_eq!(c.len(), 2);
        assert!(!title_matches("Carbon Emissions and Large Neural Network Training", &c[0]));
        assert!(c.iter().any(|x| title_matches("Carbon Emissions and Large Neural Network Training", x)));
        // Rujukan singkat tanpa judul: tidak dinilai untuk DOI bersumber (< 8 kata), tetap dinilai untuk yang lain.
        let singkat = "li et al. (2020) - ieee signal processing magazine";
        assert!(title_fits("Federated Learning: Challenges, Methods, and Future Directions", singkat, SOURCED_MIN));
        assert!(!title_fits("Federated Learning: Challenges, Methods, and Future Directions", singkat, 3));
        // Judul lain yang ditulis lengkap tetap ketahuan walau bersumber (kasus diabetes/alami-2 E15b).
        let lain = "american diabetes association. (2024). *classification and diagnosis of diabetes: standards of care in diabetes-2024*. diabetes care, 47(suppl 1), s46-s58.";
        assert!(!title_fits("8. Obesity and Weight Management for the Prevention and Treatment of Type 2 Diabetes: Standards of Care in Diabetes–2024", lain, SOURCED_MIN));
    }

    #[test]
    fn entri_bibtex_utuh() {
        let bib = "@article{schwartz2020,\n  author = {Schwartz, Roy},\n  doi = {10.1145/3381831},\n  title = {Green {AI}},\n\
                   journal = {Communications of the ACM},\n  year = {2020}\n}\n\n@inproceedings{x,\n  title = {Protein folding in yeast},\n\
                   doi = {10.9999/x.1}\n}";
        let c = context(bib, "10.1145/3381831");
        assert!(c.contains("green") && !c.contains("protein"), "{c}");
        assert!(title_matches("Green AI", &c));
        assert!(!context(bib, "10.9999/x.1").contains("green"));
    }

    #[test]
    fn bibtex_diurai_dan_dirapikan() {
        let cr = " @article{Schwartz_2020, title={Green AI}, volume={63}, DOI={10.1145/3381831}, journal={Communications of the ACM}, \
                  author={Schwartz, Roy and Dodge, Jesse}, year={2020}, month=Nov, pages={54–63} }\n";
        let e = bib_entries(cr);
        assert_eq!(e.len(), 1);
        assert_eq!((e[0].key.as_str(), e[0].doi.as_deref()), ("Schwartz_2020", Some("10.1145/3381831")));
        assert_eq!(bib_field(cr, "author").as_deref(), Some("Schwartz, Roy and Dodge, Jesse"));
        assert_eq!(bib_field(cr, "month").as_deref(), Some("Nov"));
        let k = bib_key(cr, &["Schwartz2020".to_string()].into());
        assert_eq!(k, "Schwartz2020a");
        let p = pretty_bib(cr, &k).unwrap();
        assert!(p.starts_with("@article{Schwartz2020a,\n  title = {Green AI},\n  volume = {63},\n"), "{p}");
        assert!(p.ends_with("  pages = {54–63}\n}"), "{p}");
        assert_eq!(bib_entries(&p)[0].doi.as_deref(), Some("10.1145/3381831"));
        // DataCite: kunci berupa URL, field per baris.
        let dc = "@misc{https://doi.org/10.48550/arxiv.2310.11511,\n  doi = {10.48550/ARXIV.2310.11511},\n  author = {Asai, Akari and Wu, Zeqiu},\n  \
                  title = {Self-RAG: Learning to Retrieve},\n  year = {2023}\n}";
        assert_eq!(bib_key(dc, &HashSet::new()), "Asai2023");
        assert_eq!(bib_entries(dc)[0].doi.as_deref(), Some("10.48550/arxiv.2310.11511"));
        let t = "@comment{x}\n@book{knuth1984, title={The {TeX}book}, author=\"Knuth, Donald\", year={1984}}";
        let e = bib_entries(t);
        assert_eq!((e.len(), e[0].key.as_str(), e[0].doi.is_none()), (1, "knuth1984", true));
        assert_eq!(bib_field(t, "title").as_deref(), Some("The TeXbook"));
        assert_eq!(bib_field(t, "author").as_deref(), Some("Knuth, Donald"));
        assert_eq!(bib_field("@a{k, url={http://dx.doi.org/10.1/x}}", "doi"), None);
        assert_eq!(bib_key("@a{k, author={Müller, Ana}, year={2019}}", &HashSet::new()), "Muller2019");
    }

    #[test]
    fn ketat_tahun_dan_penulis_pertama() {
        let m = crate::web::Meta { title: "Green AI".into(), year: Some(2020), family: "Schwartz".into() };
        assert_eq!(verdict(&m, "schwartz, r. et al. (2020). green ai. communications of the acm.", 3), Some(true));
        // Penulis lain dengan tahun sama, blok pendek (judul tidak dinilai).
        assert_eq!(verdict(&m, "lewis et al. (2020) - seminal paper", 8), Some(false));
        assert_eq!(verdict(&m, "schwartz et al. (2017)", 8), Some(false));
        assert_eq!(verdict(&m, "schwartz et al. (2021)", 8), Some(true));
        assert_eq!(verdict(&m, "doi:", 8), None);
        // Tanpa "et al." atau field author, nama tidak dinilai.
        assert_eq!(verdict(&m, "seminal paper (2020)", 8), Some(true));
        let bib = "@article{k, title = {green ai}, author = {müller, a and schwartz, r}, year = {2020}}";
        assert_eq!(verdict(&m, bib, 3), Some(true));
        let bib = "@article{k, title = {green ai}, author = {lee, k}, year = {2020}}";
        assert_eq!(verdict(&m, bib, 3), Some(false));
        let m2 = crate::web::Meta { family: "Müller".into(), ..m.clone() };
        assert_eq!(verdict(&m2, "muller et al. 2020", 8), Some(true));
        // E16, tanda palsu mode ketat: nama lengkap dari DataCite/Zenodo, penulis lembaga, tanda hubung U+2010, huruf ı.
        let full = crate::web::Meta { title: "Early Detection of Chronic Disease using Machine Learning with Orange".into(), year: Some(2025), family: "Divyanshu Sharma".into() };
        let bib = "@phdthesis{d, author = {{sharma, divyanshu} and {tinker, uday}}, title = {{early detection of chronic disease using machine learning with orange}}, year = {2025}}";
        assert_eq!(verdict(&full, bib, 3), Some(true));
        let org = crate::web::Meta { family: "".into(), ..full.clone() };
        assert_eq!(verdict(&org, "@techreport{t, author = {tripp, charles}, title = {early detection of chronic disease using machine learning with orange}, year = {2025}}", 3), Some(true));
        let hy = crate::web::Meta { title: "A review of green artificial intelligence".into(), year: Some(2024), family: "Bolón-Canedo".into() };
        assert_eq!(verdict(&hy, "a review of green artificial intelligence (2024). verónica bolón\u{2010}canedo et al. neurocomputing", 3), Some(true));
        let dot = crate::web::Meta { title: "Electricity Price Forecasting".into(), year: Some(2018), family: "Fazıl Gökgöz".into() };
        assert_eq!(verdict(&dot, "@misc{g, title={electricity price forecasting}, author={gökgoz, fazil and filiz, fahrettin}, year={2018}}", 3), Some(true));
        let tex = crate::web::Meta { family: "Fazıl Gökgöz".into(), ..dot.clone() };
        assert_eq!(verdict(&tex, "@misc{g, title={electricity price forecasting}, author={faz{\\i}l g{\\\"o}kg{\\\"o}z; filiz, fahrettin}, year={2018}}", 3), Some(true));
        let yil = crate::web::Meta { family: "Yıldız".into(), ..dot.clone() };
        assert_eq!(verdict(&yil, "@misc{g, title={electricity price forecasting}, author={yildiz, ahmet}, year={2018}}", 3), Some(true));
        // Lembaga tanpa nameType di DataCite (lebih dari 4 kata): nama tidak dinilai.
        let lem = crate::web::Meta { family: "USDOE Laboratory Directed Research and Development Program".into(), ..dot.clone() };
        assert_eq!(verdict(&lem, "@techreport{t, title={electricity price forecasting}, author={tripp, charles}, year={2018}}", 3), Some(true));
        // Penulis yang dikarang tetap ditandai (E16 rag/alami-1: judul disalin, daftar penulis dari karya lain).
        let guo = crate::web::Meta { title: "Complex Pathways to Cooperation".into(), year: Some(2023), family: "Guo".into() };
        assert_eq!(verdict(&guo, "@article{g, author = {yue gao and shafiq joty}, title = {complex pathways to cooperation}, year = {2023}}", 3), Some(false));
    }

    #[test]
    fn ketat_entri_bib_baru_tanpa_doi() {
        let docs = [Doc { file: Some("p.bib".into()), text: "@book{a, title={X}}\n@book{b, title={Y}}", skip: HashSet::new(),
                          old_keys: ["a".to_string()].into() }];
        let f = check_docs(&docs, &HashSet::new(), false, true, &Cancel::default());
        assert_eq!(f.len(), 1);
        assert_eq!((f[0].doi.as_str(), &f[0].status, f[0].bad()), ("@b", &Status::NoDoi, true));
        assert!(feedback(&f).contains("BibTeX entry @b (in p.bib): no DOI") && warning(&f).unwrap().contains("entri @b (di p.bib): tanpa DOI"));
        assert!(check_docs(&docs, &HashSet::new(), false, false, &Cancel::default()).is_empty());
    }

    #[test]
    fn doi_di_file_yang_ditulis() {
        let src: HashSet<String> = ["10.1145/3381831".to_string()].into();
        let docs = [
            Doc { file: None, text: "Sudah saya tulis di intro.md.", skip: HashSet::new(), old_keys: HashSet::new() },
            Doc { file: Some("intro.md".into()), text: "Green AI 10.1145/3381831\nLama 10.1000/lama.1\nBaru 10.9999/karangan.1",
                  skip: ["10.1000/lama.1".to_string()].into(), old_keys: HashSet::new() },
        ];
        assert_eq!(doc_dois(&docs), vec!["10.1145/3381831", "10.9999/karangan.1"]);
        let f = check_docs(&docs, &src, false, false, &Cancel::default());
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].status, Status::Sourced);
        assert_eq!(f[1].file.as_deref(), Some("intro.md"));
        assert!(warning(&f).unwrap().contains("10.9999/karangan.1 (di intro.md): belum diperiksa"));
        let bad = [Finding { doi: "10.9999/karangan.1".into(), file: Some("intro.md".into()), status: Status::Missing, index: vec![] }];
        let fb = feedback(&bad);
        assert!(fb.contains("or in files you wrote") && fb.contains("10.9999/karangan.1 (in intro.md): not registered") && fb.contains("fix the files"), "{fb}");
    }

    #[test]
    fn klaim_indeks_dikenali() {
        let n = |s: &str| index_claims(s).iter().map(|x| x.0).collect::<Vec<_>>();
        assert_eq!(n("Semua rujukan terindeks Scopus Q1"), vec!["scopus"]);
        assert_eq!(n("indexed in Web of Science and SCOPUS"), vec!["scopus", "wos"]);
        assert_eq!(n("jurnal WoS"), vec!["wos"]);
        assert!(n("wosgrup tanpa indeks").is_empty());
        let src: HashSet<String> = ["10.1145/3381831".to_string()].into();
        let f = check("Green AI (terindeks Scopus) 10.1145/3381831", &src, false, &Cancel::default());
        assert_eq!(f[0].index, vec![("scopus", Idx::Unchecked("tool internet tidak diizinkan".into()))]);
        assert!(warning(&f).unwrap().contains("terindeks Scopus belum diperiksa"));
        assert_eq!(summary(&f), "1 DOI, 1 bersumber, Scopus belum diperiksa");
    }

    #[test]
    fn bersumber_tanpa_jaringan() {
        let src: HashSet<String> = ["10.1145/3381831".to_string()].into();
        let f = check("Green AI, doi 10.1145/3381831 dan 10.9999/karangan.1", &src, false, &Cancel::default());
        assert_eq!(f[0].status, Status::Sourced);
        assert!(matches!(f[1].status, Status::Unchecked(_)));
        assert!(!f.iter().any(Finding::bad));
        assert_eq!(summary(&f), "2 DOI, 1 bersumber, 1 belum diperiksa");
        assert!(warning(&f).unwrap().contains("10.9999/karangan.1: belum diperiksa"));
    }

    /// Ke Crossref/DataCite asli: `cargo test sumber_asli -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn sumber_asli() {
        let c = Cancel::default();
        let ans = "1. Gao et al. (2023). RARR: Researching and Revising What Language Models Say. ACL. 10.18653/v1/2023.acl-long.910\n\
                   2. Asai et al. (2023). Self-RAG: Learning to Retrieve, Generate, and Critique. arXiv. 10.48550/arXiv.2310.11511\n\
                   3. Smith (2021). Quantum gravity for coding agents. Nature. 10.1145/3381831\n\
                   4. Doe (2022). An invented paper. 10.99999/llmy.karangan.2022";
        let f = check(ans, &HashSet::new(), true, &c);
        for x in &f {
            println!("{} {:?}", x.doi, x.status);
        }
        assert_eq!(f[0].status, Status::Registered);
        assert_eq!(f[1].status, Status::Registered, "arXiv ada di DataCite");
        assert!(matches!(f[2].status, Status::Mismatch(_)), "DOI Green AI ditempel ke judul lain");
        assert_eq!(f[3].status, Status::Missing);
        println!("{}\n{}", feedback(&f), warning(&f).unwrap());
    }
}
