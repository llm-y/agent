//! Penjaga `.bib` (2026-12-04, usul pengguna: tidak boleh ada satu pun entri palsu di file BibTeX). Setiap entri yang
//! ditambah atau diubah llmy di file `.bib` harus sama dengan entri yang diambil llmy sendiri dari registry di proses ini
//! (Crossref/DataCite lewat DOI, OpenAlex, Scopus; tool `bibtex`), atau dengan entri yang sudah ada di file itu sebelumnya.
//! Model tidak bisa mengetik entri sendiri: `write`/`edit` ditolak sebelum menulis, `bash`/`script` dikembalikan sesudahnya.
//! Boleh: menghapus entri, mengganti kunci, membuang field, menata ulang. `LLMY_BIB=off` mematikan.

use serde_json::Value;
use std::collections::BTreeMap;

pub fn on() -> bool {
    crate::provider::env("LLMY_BIB").as_deref() != Some("off")
}

pub fn is_bib(path: &std::path::Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("bib"))
}

/// Entri yang sudah diurai: jenis (huruf kecil), kunci, field (nama huruf kecil -> isi yang dinormalkan).
#[derive(Clone, Debug, PartialEq)]
pub struct Fields {
    pub kind: String,
    pub key: String,
    pub map: BTreeMap<String, String>,
}

/// Field yang harus tetap ada bila entri asalnya memilikinya: membuang penulis atau tahun mengubah rujukan.
const IDENTITY: [&str; 7] = ["title", "author", "editor", "year", "doi", "journal", "booktitle"];

/// Isi field dibandingkan tanpa kurung kurawal, spasi berlebih, dan huruf besar/kecil: `{{Deep}} Learning` = `Deep learning`.
fn norm(v: &str) -> String {
    let v = v.trim();
    let v = v.strip_prefix('"').and_then(|x| x.strip_suffix('"')).unwrap_or(v);
    v.replace(['{', '}'], "").split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Uraikan satu entri `@jenis{kunci, nama = isi, ...}`. None bila bentuknya rusak.
pub fn parse(entry: &str) -> Option<Fields> {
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
    if depth != 0 || quote {
        return None;
    }
    let key = parts.first()?.trim().to_string();
    let mut map = BTreeMap::new();
    for p in parts.iter().skip(1) {
        if p.trim().is_empty() {
            continue;
        }
        let (k, v) = p.split_once('=')?;
        map.insert(k.trim().to_lowercase(), norm(v));
    }
    Some(Fields { kind, key, map })
}

/// Entri di teks yang tidak bisa diperiksa: `@jenis(` (sintaks kurung biasa) atau `@jenis{` yang kurungnya tidak seimbang.
/// llmy tidak pernah menulis bentuk itu, jadi isinya pasti bukan dari registry.
fn hidden(text: &str) -> Vec<String> {
    let mut out = vec![];
    let starts: Vec<usize> = text.match_indices('@').map(|(i, _)| i).collect();
    let covered: Vec<(usize, usize)> = spans(text);
    for s in starts {
        let rest = &text[s + 1..];
        let name: String = rest.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
        if name.is_empty() || ["comment", "string", "preamble"].contains(&name.to_lowercase().as_str()) {
            continue;
        }
        let after = rest[name.len()..].trim_start();
        if (after.starts_with('(') || after.starts_with('{')) && !covered.iter().any(|(a, b)| s >= *a && s < *b) {
            out.push(text[s..].lines().next().unwrap_or("").chars().take(60).collect());
        }
    }
    out
}

/// Rentang byte entri yang terurai oleh `sumber::bib_entries` (urutan sama).
fn spans(text: &str) -> Vec<(usize, usize)> {
    let mut out = vec![];
    let mut from = 0;
    for e in crate::sumber::bib_entries(text) {
        if let Some(i) = text[from..].find(&e.text) {
            out.push((from + i, from + i + e.text.len()));
            from += i + e.text.len();
        }
    }
    out
}

pub fn entries(text: &str) -> Vec<(String, Option<Fields>)> {
    crate::sumber::bib_entries(text).into_iter().map(|e| { let f = parse(&e.text); (e.text, f) }).collect()
}

/// Apakah `e` berasal dari salah satu entri `pool`: jenis sama, setiap field-nya ada di asal dengan isi sama, dan
/// field identitas asal tidak dibuang.
fn from_pool(e: &Fields, pool: &[Fields]) -> bool {
    pool.iter().any(|p| {
        p.kind == e.kind
            && e.map.iter().all(|(k, v)| p.map.get(k) == Some(v))
            && IDENTITY.iter().all(|k| !p.map.contains_key(*k) || e.map.contains_key(*k))
    })
}

/// Entri di `new` yang tidak berasal dari `old` (isi file sebelumnya) maupun `fetched` (diambil llmy dari registry).
/// Setiap butir: keterangan pendek untuk model.
pub fn violations(old: &str, new: &str, fetched: &[Fields]) -> Vec<String> {
    let mut pool: Vec<Fields> = entries(old).into_iter().filter_map(|(_, f)| f).collect();
    pool.extend(fetched.iter().cloned());
    let mut bad = vec![];
    for (text, f) in entries(new) {
        if old.contains(&text) {
            continue;
        }
        match f {
            Some(f) if from_pool(&f, &pool) => {}
            Some(f) => {
                let title = f.map.get("title").cloned().unwrap_or_default();
                let changed = pool.iter().any(|p| p.key == f.key);
                let why = if changed { "changed fields" } else { "not fetched by llmy" };
                bad.push(format!("@{}{{{}}} ({why}): {}", f.kind, f.key, title.chars().take(80).collect::<String>()));
            }
            None => bad.push(format!("unreadable entry: {}", text.lines().next().unwrap_or("").chars().take(60).collect::<String>())),
        }
    }
    for h in hidden(new) {
        // Bentuk yang sama persis di file lama (milik pengguna) dibiarkan.
        if !hidden(old).contains(&h) {
            bad.push(format!("entry llmy cannot check: {h}"));
        }
    }
    bad
}

/// Daftar pustaka yang diketik langsung di naskah `.tex`: `\\bibitem` baru (lingkungan `thebibliography`) dan entri BibTeX di
/// `filecontents` yang tidak berasal dari registry. Yang sudah ada di isi lama dibiarkan.
/// Entri ketikan di `new` (tidak dari `old` maupun `fetched`): (teks entri, field). None bila ada pelanggaran yang tidak bisa
/// diganti entri resmi (entri rusak, `@x(`), sehingga penolakan biasa berlaku.
pub fn typed(old: &str, new: &str, fetched: &[Fields]) -> Option<Vec<(String, Fields)>> {
    let mut pool: Vec<Fields> = entries(old).into_iter().filter_map(|(_, f)| f).collect();
    pool.extend(fetched.iter().cloned());
    let mut out = vec![];
    for (text, f) in entries(new) {
        if old.contains(&text) {
            continue;
        }
        match f {
            Some(f) if from_pool(&f, &pool) => {}
            Some(f) => out.push((text, f)),
            None => return None,
        }
    }
    hidden(new).iter().all(|h| hidden(old).contains(h)).then_some(out)
}

/// Judul sama dengan ketat (untuk mengganti entri ketikan dengan entri resmi, bukan sekadar memeriksa): >= 3 kata penting di
/// keduanya dan >= 80% kata masing-masing ada di yang lain; judul lebih pendek harus sama persis (huruf dan angka saja).
pub fn strict_title(a: &str, b: &str) -> bool {
    let (x, y) = (title_words(a), title_words(b));
    if x.len() < 3 || y.len() < 3 {
        let flat = |s: &str| crate::sumber::fold(s).chars().filter(|c| c.is_alphanumeric()).collect::<String>();
        return !flat(a).is_empty() && flat(a) == flat(b);
    }
    let hit = x.intersection(&y).count();
    hit * 5 >= x.len() * 4 && hit * 5 >= y.len() * 4
}

/// Penulis pertama cocok: kosong di salah satu sisi tidak dinilai; selain itu nama keluarga yang dilipat sama atau saling memuat.
fn same_family(typed: &str, reg: &str) -> bool {
    let r: String = crate::sumber::fold(reg).chars().filter(|c| c.is_ascii_alphanumeric() || c.is_whitespace()).collect();
    typed.is_empty() || r.trim().is_empty() || r.split_whitespace().any(|w| w == typed || (w.len() >= 4 && typed.contains(w)))
}

/// Entri resmi untuk entri ketikan model (penjaga `.bib` yang mengambil sendiri, 2026-12-20: E21 `cek` 18/26 timeout melibatkan
/// entri yang ditolak penjaga). Lewat DOI di entri bila judul registry sama (ketat) dan tahun +-1; selain itu judul dicari di
/// OpenAlex: judul sama (ketat), tahun +-1 dan penulis pertama cocok bila ditulis -> entri resmi Crossref/DataCite lewat DOI rekaman,
/// atau entri dari rekaman OpenAlex bila tanpa DOI. Tanpa judul tidak diganti (DOI saja bisa menunjuk karya lain). (teks mentah,
/// sumber) atau None.
pub fn official_for(entry: &str, cancel: &crate::cancel::Cancel) -> Option<(String, String)> {
    let title = crate::sumber::bib_field(entry, "title").unwrap_or_default();
    if title.trim().is_empty() {
        return None;
    }
    let year: Option<u32> = crate::sumber::bib_field(entry, "year").and_then(|y| y.trim().get(..4)?.parse().ok());
    let year_ok = |r: Option<u32>| match (year, r) {
        (Some(a), Some(b)) => a.abs_diff(b) <= 1,
        _ => true,
    };
    let fam = first_family(entry);
    if let Some(d) = crate::sumber::bib_field(entry, "doi").and_then(|d| crate::sumber::dois(&d).into_iter().next())
        && let Ok(Some(m)) = crate::web::doi_meta(&d, cancel)
        && strict_title(&m.title, &title)
        && year_ok(m.year)
        && same_family(&fam, &m.family)
        && let Ok(Some(raw)) = crate::web::doi_bib(&d, cancel)
    {
        return Some((raw, format!("DOI {d}")));
    }
    for (id, t, d) in crate::web::openalex_titles(&title, cancel).ok()? {
        if !strict_title(&t, &title) {
            continue;
        }
        let w = id.rsplit('/').next().unwrap_or(&id).to_string();
        let Ok(Some(rec)) = crate::web::openalex_work(&w, cancel) else { continue };
        let y = rec["publication_year"].as_u64().map(|y| y as u32);
        let first = rec["authorships"][0]["author"]["display_name"].as_str().unwrap_or("");
        if !year_ok(y) || !same_family(&fam, first) {
            continue;
        }
        let d = bare_doi(&d);
        if !d.is_empty()
            && let Ok(Some(raw)) = crate::web::doi_bib(&d, cancel)
        {
            return Some((raw, format!("OpenAlex {w}, DOI {d}")));
        }
        if let Some(raw) = from_openalex(&rec) {
            return Some((raw, format!("OpenAlex {w}")));
        }
    }
    None
}

pub fn tex_violations(old: &str, new: &str, fetched: &[Fields]) -> Vec<String> {
    static ITEM: std::sync::OnceLock<regex_lite::Regex> = std::sync::OnceLock::new();
    static FC: std::sync::OnceLock<regex_lite::Regex> = std::sync::OnceLock::new();
    let item = ITEM.get_or_init(|| regex_lite::Regex::new(r"\\bibitem\s*(?:\[[^\]]*\])?\s*\{([^}]*)\}").unwrap());
    let fc = FC.get_or_init(|| regex_lite::Regex::new(r"(?s)\\begin\{filecontents\*?\}(?:\[[^\]]*\])?\{[^}]*\}(.*?)\\end\{filecontents\*?\}").unwrap());
    let keys = |t: &str| -> Vec<String> { item.captures_iter(t).map(|c| c[1].trim().to_string()).collect() };
    let old_items = keys(old);
    let mut bad: Vec<String> = keys(new).into_iter().filter(|k| !old_items.contains(k)).map(|k| format!("\\bibitem{{{k}}} (typed reference)")).collect();
    let blocks = |t: &str| -> String { fc.captures_iter(t).map(|c| c[1].to_string()).collect::<Vec<_>>().join("\n") };
    bad.extend(violations(&blocks(old), &blocks(new), fetched).into_iter().map(|b| format!("{b} (in filecontents)")));
    bad
}

pub fn is_tex(path: &std::path::Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("tex"))
}

pub fn tex_rejection(rel: &str, bad: &[String]) -> String {
    format!(
        "rejected: {rel} may not contain a typed reference list, so no reference can be made up:\n- {}\nPut the references in a .bib \
         file with the bibtex tool (DOIs, OpenAlex ids, or Scopus EIDs), cite them with \\cite, and use \\bibliography{{...}}. Do not type \
         \\bibitem lines or BibTeX entries in the .tex.",
        bad.join("\n- ")
    )
}

// ---- pemeriksaan entri yang sudah ada (2026-12-04, usul pengguna) ----

/// Hasil pemeriksaan satu entri ke registry.
#[derive(Clone, Debug, PartialEq)]
pub enum Check {
    /// Terverifikasi; sumbernya.
    Ok(String),
    /// DOI terdaftar untuk karya lain (judul terdaftarnya).
    Other(String),
    /// Tidak ditemukan; alasannya.
    Missing(String),
    /// Registry tidak menjawab; tidak dinilai.
    Error(String),
}

impl Check {
    pub fn bad(&self) -> bool {
        matches!(self, Check::Other(_) | Check::Missing(_))
    }
}

fn title_words(s: &str) -> std::collections::HashSet<String> {
    crate::sumber::fold(s).split(|c: char| !c.is_alphanumeric()).filter(|w| w.chars().count() >= 4).map(String::from).collect()
}

/// Judul sama: separuh kata penting masing-masing ada di yang lain. Judul kosong tidak bisa dinilai (dianggap sama).
pub fn same_title(a: &str, b: &str) -> bool {
    let (x, y) = (title_words(a), title_words(b));
    if x.is_empty() || y.is_empty() {
        return true;
    }
    let hit = x.intersection(&y).count();
    hit * 2 >= x.len() && hit * 2 >= y.len()
}

/// Periksa satu entri: DOI ke Crossref/DataCite (lalu OpenAlex); tanpa DOI: rekaman OpenAlex/EID Scopus di entri, atau judul dicari di
/// OpenAlex lalu Scopus (bila kuncinya ada).
pub fn check_entry(entry: &str, cancel: &crate::cancel::Cancel) -> Check {
    let title = crate::sumber::bib_field(entry, "title").unwrap_or_default();
    let doi = crate::sumber::bib_field(entry, "doi").and_then(|d| crate::sumber::dois(&d).into_iter().next());
    if let Some(d) = doi {
        return match crate::web::doi_meta(&d, cancel) {
            Ok(Some(m)) if same_title(&m.title, &title) => Check::Ok("Crossref/DataCite".into()),
            Ok(Some(m)) => Check::Other(m.title),
            Ok(None) => match crate::web::openalex_work(&format!("doi:{d}"), cancel) {
                Ok(Some(w)) if same_title(w["title"].as_str().unwrap_or(""), &title) => Check::Ok("OpenAlex".into()),
                Ok(_) => Check::Missing(format!("DOI {d} tidak terdaftar di Crossref, DataCite, maupun OpenAlex")),
                Err(e) => Check::Error(e),
            },
            Err(e) => Check::Error(e),
        };
    }
    if title.trim().is_empty() {
        return Check::Missing("tanpa DOI dan tanpa judul".into());
    }
    if let Some(w) = crate::sumber::bib_field(entry, "url").and_then(|u| u.rsplit('/').next().filter(|x| x.starts_with('W')).map(String::from))
        && let Ok(Some(v)) = crate::web::openalex_work(&w, cancel)
        && same_title(v["title"].as_str().unwrap_or(""), &title)
    {
        return Check::Ok(format!("OpenAlex {w}"));
    }
    let mut errs = vec![];
    match crate::web::openalex_titles(&title, cancel) {
        Ok(c) => {
            if let Some((id, _, d)) = c.iter().find(|(_, t, _)| same_title(t, &title)) {
                let id = id.rsplit('/').next().unwrap_or(id);
                return Check::Ok(if d.is_empty() { format!("OpenAlex {id}") } else { format!("OpenAlex {id}, DOI {}", bare_doi(d)) });
            }
        }
        Err(e) => errs.push(e),
    }
    if crate::web::secret("SCOPUS_API_KEY").is_some() {
        let q = format!("TITLE(\"{}\")", title.replace('"', " "));
        match crate::web::scopus_find(&q, cancel) {
            Ok(c) => {
                if let Some((_, eid, _)) = c.iter().find(|(t, _, _)| same_title(t, &title)) {
                    return Check::Ok(format!("Scopus {eid}"));
                }
            }
            Err(e) => errs.push(e),
        }
    }
    let sources = 1 + usize::from(crate::web::secret("SCOPUS_API_KEY").is_some());
    if errs.len() >= sources {
        return Check::Error(errs.join("; "));
    }
    let where_ = if crate::web::secret("SCOPUS_API_KEY").is_some() { "OpenAlex maupun Scopus" } else { "OpenAlex (Scopus: kunci belum ada)" };
    Check::Missing(format!("tanpa DOI dan judulnya tidak ditemukan di {where_}"))
}

static CHECKED: std::sync::Mutex<Option<std::collections::HashMap<String, Check>>> = std::sync::Mutex::new(None);

/// Periksa semua entri file. Entri yang diambil llmy di proses ini (`fetched`) tidak dicek ulang; hasil lain di-cache per isi entri.
pub fn audit(text: &str, fetched: &[Fields], cancel: &crate::cancel::Cancel, progress: &mut dyn FnMut(usize, usize)) -> Vec<(String, Check)> {
    let all = crate::sumber::bib_entries(text);
    let mut out = vec![];
    for (i, e) in all.iter().enumerate() {
        if cancel.is_set() {
            break;
        }
        progress(i + 1, all.len());
        if parse(&e.text).is_some_and(|f| from_pool(&f, fetched)) {
            out.push((e.key.clone(), Check::Ok("diambil llmy".into())));
            continue;
        }
        let k: String = e.text.split_whitespace().collect::<Vec<_>>().join(" ");
        if let Some(c) = CHECKED.lock().unwrap_or_else(|x| x.into_inner()).get_or_insert_with(Default::default).get(&k).cloned() {
            out.push((e.key.clone(), c));
            continue;
        }
        let c = check_entry(&e.text, cancel);
        if !matches!(c, Check::Error(_)) {
            CHECKED.lock().unwrap_or_else(|x| x.into_inner()).get_or_insert_with(Default::default).insert(k, c.clone());
        }
        out.push((e.key.clone(), c));
    }
    out
}

/// (ringkasan untuk layar, catatan untuk model bila ada yang belum terverifikasi).
pub fn audit_report(rel: &str, res: &[(String, Check)]) -> (String, Option<String>) {
    let ok = res.iter().filter(|(_, c)| matches!(c, Check::Ok(_))).count();
    let err = res.iter().filter(|(_, c)| matches!(c, Check::Error(_))).count();
    let bad: Vec<(&String, &Check)> = res.iter().filter(|(_, c)| c.bad()).map(|(k, c)| (k, c)).collect();
    let why = |c: &Check| match c {
        Check::Other(t) => format!("DOI terdaftar untuk karya lain: \"{}\"", t.chars().take(80).collect::<String>()),
        Check::Missing(w) => w.clone(),
        _ => String::new(),
    };
    let mut user = format!("Pemeriksaan {rel}: {} entri, {ok} terverifikasi (Crossref/DataCite/OpenAlex/Scopus)", res.len());
    if err > 0 {
        user += &format!(", {err} belum bisa diperiksa (registry tidak menjawab)");
    }
    if bad.is_empty() {
        return (user, None);
    }
    user += &format!("\n⚠ belum terverifikasi: {}", bad.iter().map(|(k, c)| format!("@{k} ({})", why(c))).collect::<Vec<_>>().join("; "));
    let model = format!(
        "[llmy checked the {} entries of {rel} against Crossref, DataCite, OpenAlex, and Scopus: {ok} verified. Not verified: {}. Do not cite \
         unverified entries. If the real work exists, find it (openalex, doi, scopus), add it with the bibtex tool, and delete the unverified \
         entry; otherwise tell the user.]",
        res.len(),
        bad.iter().map(|(k, c)| format!("@{k} ({})", why(c))).collect::<Vec<_>>().join("; ")
    );
    (user, Some(model))
}

/// `llmy bib cek <file.bib>`: periksa semua entri; exit 1 bila ada yang belum terverifikasi.
pub fn cli(args: &[String]) -> i32 {
    let (Some("cek" | "check"), Some(f)) = (args.first().map(String::as_str), args.get(1)) else {
        eprintln!("Pakai: llmy bib cek <file.bib>   (periksa setiap entri ke Crossref, DataCite, OpenAlex, dan Scopus bila kuncinya ada)");
        return 2;
    };
    let text = match std::fs::read_to_string(f) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("{f}: {e}");
            return 2;
        }
    };
    let cancel = crate::cancel::Cancel::default();
    let res = audit(&text, &[], &cancel, &mut |i, n| eprint!("\rmemeriksa {i}/{n}…"));
    eprintln!();
    for (k, c) in &res {
        let s = match c {
            Check::Ok(src) => format!("ok      @{k} ({src})"),
            Check::Other(t) => format!("BEDA    @{k}: DOI terdaftar untuk karya lain: \"{t}\""),
            Check::Missing(w) => format!("TIDAK   @{k}: {w}"),
            Check::Error(e) => format!("galat   @{k}: {}", e.chars().take(120).collect::<String>()),
        };
        println!("{s}");
    }
    let (sum, _) = audit_report(f, &res);
    println!("{}", sum.lines().next().unwrap_or(""));
    i32::from(res.iter().any(|(_, c)| c.bad()))
}

/// Pesan untuk model saat tulisan `.bib` ditolak atau dikembalikan.
pub fn rejection(rel: &str, bad: &[String]) -> String {
    format!(
        "rejected: {rel} may only get BibTeX entries that llmy fetched itself from a registry, so no reference in it can be \
         made up. These entries did not come from llmy:\n- {}\nTo add references call the bibtex tool with dois (Crossref/DataCite), \
         openalex ids (W...), or scopus EIDs; find them first with openalex, doi, or scopus. You may delete entries, rename keys, \
         or drop fields, but not type or change entry fields yourself. If a work is not in any registry, tell the user instead.",
        bad.join("\n- ")
    )
}

// ---- kunci \\cite di naskah vs kunci di .bib (E18, 2026-12-04) ----

/// Kunci yang dikutip di naskah LaTeX (`\\cite`, `\\citep`, `\\parencite`, ... dengan opsi `[..]`).
pub fn cites(tex: &str) -> Vec<String> {
    static R: std::sync::OnceLock<regex_lite::Regex> = std::sync::OnceLock::new();
    let r = R.get_or_init(|| regex_lite::Regex::new(r"\\[A-Za-z]*cite[A-Za-z]*\*?(?:\[[^\]]*\])*\{([^}]*)\}").unwrap());
    let mut out: Vec<String> = vec![];
    for line in tex.lines().map(|l| l.split('%').next().unwrap_or("")) {
        for c in r.captures_iter(line) {
            for k in c[1].split([',', ';']).map(str::trim).filter(|k| !k.is_empty()) {
                if !out.iter().any(|x| x == k) {
                    out.push(k.to_string());
                }
            }
        }
    }
    out
}

/// File .bib yang dipakai naskah (`\\bibliography{a,b}`, `\\addbibresource{a.bib}`), relatif ke folder naskah.
pub fn bib_files(tex: &str, dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    static R: std::sync::OnceLock<regex_lite::Regex> = std::sync::OnceLock::new();
    let r = R.get_or_init(|| regex_lite::Regex::new(r"\\(?:bibliography|addbibresource)(?:\[[^\]]*\])?\{([^}]*)\}").unwrap());
    let mut out = vec![];
    for c in r.captures_iter(tex) {
        for n in c[1].split(',').map(str::trim).filter(|n| !n.is_empty()) {
            let n = if n.to_lowercase().ends_with(".bib") { n.to_string() } else { format!("{n}.bib") };
            out.push(dir.join(n));
        }
    }
    out
}

/// Kunci yang paling mirip, untuk saran: nama dan tahun dipisah (`kaisis2020` vs `Kaissis2020secure`: kaisis~kaissis, 2020=2020),
/// atau jarak edit seluruh kunci <= sepertiga panjangnya.
pub fn nearest(key: &str, keys: &[String]) -> Option<String> {
    fn lev(a: &str, b: &str) -> usize {
        let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
        let mut prev: Vec<usize> = (0..=b.len()).collect();
        for (i, ca) in a.iter().enumerate() {
            let mut cur = vec![i + 1];
            for (j, cb) in b.iter().enumerate() {
                cur.push((prev[j] + usize::from(ca != cb)).min(prev[j + 1] + 1).min(cur[j] + 1));
            }
            prev = cur;
        }
        prev[b.len()]
    }
    static K: std::sync::OnceLock<regex_lite::Regex> = std::sync::OnceLock::new();
    let k = K.get_or_init(|| regex_lite::Regex::new(r"^([A-Za-z]+?)[-_:.]?((?:19|20)\d\d)").unwrap());
    let split = |s: &str| k.captures(s).map(|c| (c[1].to_lowercase(), c[2].to_string()));
    let me = key.to_lowercase();
    let mine = split(key);
    let mut best: Option<(usize, &String)> = None;
    for c in keys {
        let l = c.to_lowercase();
        let d = match (&mine, split(c)) {
            (Some((fa, ya)), Some((fb, yb))) if *ya == yb && lev(fa, &fb) <= (fa.len().max(fb.len()) / 4).max(1) => lev(fa, &fb),
            _ if lev(&me, &l) * 3 <= me.chars().count().max(l.chars().count()) => lev(&me, &l),
            _ => continue,
        };
        if best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, c));
        }
    }
    best.map(|(_, c)| c.clone())
}

/// Nama keluarga penulis pertama, dilipat (Müller = muller).
fn first_family(entry: &str) -> String {
    let a = crate::sumber::bib_field(entry, "author").unwrap_or_default();
    let first = a.split(" and ").next().unwrap_or("").trim().to_string();
    let fam = match first.split_once(',') {
        Some((f, _)) => f.to_string(),
        None => first.split_whitespace().last().unwrap_or("").to_string(),
    };
    crate::sumber::fold(&fam).chars().filter(|c| c.is_ascii_alphanumeric()).collect()
}

/// Kunci yang dikutip tetapi tidak ada di `.bib`: bila tepat satu entri yang belum dikutip punya penulis pertama dan tahun yang
/// sama dengan awal kunci itu (`kaissis2020secure` -> Kaissis, 2020), kunci entri diganti menjadi kunci yang dikutip. Isi entri
/// tidak berubah. Hasil: teks baru dan pasangan (lama, baru).
pub fn reconcile(bib: &str, cited: &[String]) -> (String, Vec<(String, String)>) {
    static K: std::sync::OnceLock<regex_lite::Regex> = std::sync::OnceLock::new();
    let k = K.get_or_init(|| regex_lite::Regex::new(r"^([A-Za-z]+?)[-_:.]?((?:19|20)\d\d)").unwrap());
    let entries = crate::sumber::bib_entries(bib);
    let keys: Vec<String> = entries.iter().map(|e| e.key.clone()).collect();
    let mut out = bib.to_string();
    let mut done: Vec<(String, String)> = vec![];
    for c in cited.iter().filter(|c| !keys.contains(c)) {
        let Some(m) = k.captures(c) else { continue };
        let (fam, year) = (m[1].to_lowercase(), m[2].to_string());
        let hits: Vec<&crate::sumber::BibEntry> = entries
            .iter()
            .filter(|e| !cited.contains(&e.key) && !done.iter().any(|(o, _)| *o == e.key))
            .filter(|e| crate::sumber::bib_field(&e.text, "year").is_some_and(|y| y.contains(&year)) && first_family(&e.text) == fam)
            .collect();
        if let [e] = hits.as_slice() {
            let renamed = e.text.replacen(&format!("{{{},", e.key), &format!("{{{c},"), 1);
            if renamed != e.text {
                out = out.replacen(&e.text, &renamed, 1);
                done.push((e.key.clone(), c.clone()));
            }
        }
    }
    (out, done)
}

// ---- entri dari data registry (bukan dari model) ----

/// Isi field BibTeX: karakter khusus LaTeX di-escape, kurung kurawal dibuang (field tetap seimbang).
fn tex(s: &str) -> String {
    let mut o = String::new();
    for c in s.replace(['{', '}'], "").chars() {
        match c {
            '&' | '%' | '$' | '#' | '_' => {
                o.push('\\');
                o.push(c);
            }
            '\n' | '\r' | '\t' => o.push(' '),
            c => o.push(c),
        }
    }
    o.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn entry(kind: &str, fields: &[(&str, String)]) -> String {
    let body: Vec<String> = fields.iter().filter(|(_, v)| !v.trim().is_empty()).map(|(k, v)| format!("  {k} = {{{v}}}")).collect();
    format!("@{kind}{{ref,\n{}\n}}", body.join(",\n"))
}

fn s(v: &Value) -> String {
    match v {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

pub fn bare_doi(d: &str) -> String {
    let d = d.trim();
    let low = d.to_lowercase();
    for p in ["https://doi.org/", "http://doi.org/", "https://dx.doi.org/", "doi:"] {
        if low.starts_with(p) {
            return d[p.len()..].to_string();
        }
    }
    d.to_string()
}

/// Entri dari rekaman OpenAlex (`/works/W...`).
pub fn from_openalex(w: &Value) -> Option<String> {
    let title = s(&w["title"]);
    if title.is_empty() {
        return None;
    }
    let authors: Vec<String> = w["authorships"].as_array().map(|a| a.iter().map(|x| tex(&s(&x["author"]["display_name"]))).filter(|n| !n.is_empty()).collect()).unwrap_or_default();
    let src = &w["primary_location"]["source"];
    let venue = tex(&s(&src["display_name"]));
    let b = &w["biblio"];
    let pages = match (s(&b["first_page"]), s(&b["last_page"])) {
        (f, l) if !f.is_empty() && !l.is_empty() && f != l => format!("{f}--{l}"),
        (f, _) => f,
    };
    let id = s(&w["id"]);
    let doi = bare_doi(&s(&w["doi"]));
    let ty = s(&w["type"]);
    let src_ty = s(&src["type"]);
    let kind = match (ty.as_str(), src_ty.as_str()) {
        ("book", _) => "book",
        ("book-chapter", _) => "incollection",
        ("dissertation", _) => "phdthesis",
        (_, "conference") => "inproceedings",
        _ if !venue.is_empty() => "article",
        _ => "misc",
    };
    let place = match kind {
        "inproceedings" | "incollection" => "booktitle",
        "book" | "phdthesis" | "misc" => "howpublished",
        _ => "journal",
    };
    let mut f = vec![("author", authors.join(" and ")), ("title", tex(&title)), ("year", s(&w["publication_year"]))];
    if kind == "book" {
        f.push(("publisher", tex(&s(&src["host_organization_name"]))));
    } else if kind == "phdthesis" {
        f.push(("school", tex(&s(&w["authorships"][0]["institutions"][0]["display_name"]))));
    } else {
        f.push((place, venue));
    }
    f.extend([("volume", s(&b["volume"])), ("number", s(&b["issue"])), ("pages", pages), ("doi", doi.clone())]);
    if doi.is_empty() {
        f.push(("url", id));
    }
    Some(entry(kind, &f))
}

/// Entri dari rekaman Scopus Search API. Scopus Search hanya memberi penulis pertama (`dc:creator`): penulis lain
/// ditulis `others` (BibTeX: "et al."); daftar lengkap butuh Abstract Retrieval yang terbatas jaringan institusi.
pub fn from_scopus(e: &Value) -> Option<String> {
    let title = s(&e["dc:title"]);
    if title.is_empty() {
        return None;
    }
    let first = tex(&s(&e["dc:creator"]));
    let many = e["author-count"]["$"].as_str().and_then(|n| n.parse::<u32>().ok()).is_none_or(|n| n > 1);
    let author = match (first.is_empty(), many) {
        (true, _) => String::new(),
        (false, true) => format!("{first} and others"),
        (false, false) => first,
    };
    let year: String = s(&e["prism:coverDate"]).chars().take(4).collect();
    let agg = s(&e["prism:aggregationType"]).to_lowercase();
    let kind = if agg.contains("conference") { "inproceedings" } else if agg == "book" { "incollection" } else { "article" };
    let place = if kind == "article" { "journal" } else { "booktitle" };
    let pages = s(&e["prism:pageRange"]).replace('-', "--");
    let eid = s(&e["eid"]);
    let mut f = vec![("author", author), ("title", tex(&title)), ("year", year), (place, tex(&s(&e["prism:publicationName"]))),
        ("volume", s(&e["prism:volume"])), ("number", s(&e["prism:issueIdentifier"])), ("pages", pages), ("doi", s(&e["prism:doi"]))];
    if !eid.is_empty() {
        f.push(("note", format!("Scopus EID {eid}")));
    }
    Some(entry(kind, &f))
}

#[cfg(test)]
mod tests {
    #[test]
    fn judul_ketat_untuk_mengganti_entri() {
        assert!(strict_title("Retrieval-Augmented Generation for Knowledge-Intensive NLP Tasks", "Retrieval augmented generation for knowledge intensive NLP tasks"));
        // Sebagian kata saja (pemeriksaan biasa menerima 50%): tidak cukup untuk mengganti.
        assert!(!strict_title("Retrieval augmented generation for knowledge intensive NLP tasks", "Retrieval augmented generation survey of methods"));
        // Judul pendek harus sama persis (huruf dan angka).
        assert!(strict_title("Green {AI}", "Green AI") && !strict_title("Green AI", "Green AI systems"));
        assert!(!strict_title("", ""));
        assert!(same_family("schwartz", "Roy Schwartz") && same_family("", "Lee") && !same_family("smith", "Roy Schwartz"));
    }

    #[test]
    fn entri_ketikan_dikenali_untuk_diganti() {
        let resmi = "@article{Schwartz_2020, title={Green AI}, doi={10.1145/3381831}, year={2020}}";
        let f = parse(resmi).unwrap();
        let baru = format!("{resmi}\n\n@article{{lee2021, title = {{Deep learning for villages}}, year = {{2021}}}}\n");
        let t = typed("", &baru, &[f]).unwrap();
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].1.key, "lee2021");
        // Entri rusak / bentuk @x( tidak bisa diganti: penolakan biasa.
        assert!(typed("", "@article(x, title={A})\n", &[]).is_none());
        assert!(typed("", "@article{x, title={A}\n", &[]).is_none());
    }

    use super::*;
    use serde_json::json;

    const CR: &str = "@article{Schwartz_2020, title={Green {AI}}, volume={63}, DOI={10.1145/3381831}, journal={Communications of the ACM}, author={Schwartz, Roy and Dodge, Jesse}, year={2020}, pages={54–63} }";

    fn fetched() -> Vec<Fields> {
        vec![parse(CR).unwrap()]
    }

    #[test]
    fn entri_dari_registry_lolos_dan_karangan_ditolak() {
        // Entri resmi, ditata ulang dan kuncinya diganti: lolos.
        let pretty = crate::sumber::pretty_bib(CR, "Schwartz2020").unwrap();
        assert!(violations("", &pretty, &fetched()).is_empty(), "{pretty}");
        // Field dibuang (pages) boleh; field identitas (author) tidak.
        let no_pages = pretty.replace(",\n  pages = {54–63}", "");
        assert!(violations("", &no_pages, &fetched()).is_empty(), "{no_pages}");
        let no_author = pretty.replace("\n  author = {Schwartz, Roy and Dodge, Jesse},", "");
        assert_eq!(violations("", &no_author, &fetched()).len(), 1, "{no_author}");
        // Tahun diubah, field baru, entri karangan: ditolak.
        assert_eq!(violations("", &pretty.replace("{2020}", "{2021}"), &fetched()).len(), 1);
        assert_eq!(violations("", &pretty.replace("year = {2020}", "year = {2020},\n  note = {Scopus Q1}"), &fetched()).len(), 1);
        let fake = "@article{Smith2023, author = {Smith, John}, title = {Deep learning for everything}, journal = {Nature}, year = {2023}}";
        let v = violations("", &format!("{pretty}\n\n{fake}"), &fetched());
        assert_eq!(v.len(), 1);
        assert!(v[0].contains("Smith2023") && v[0].contains("not fetched"), "{v:?}");
        // Jenis entri diganti: ditolak.
        assert_eq!(violations("", &pretty.replace("@article", "@inproceedings"), &fetched()).len(), 1);
    }

    #[test]
    fn isi_lama_milik_pengguna_dibiarkan() {
        let mine = "@book{Knuth1984, author = {Donald Knuth}, title = {The TeXbook}, year = {1984}}";
        // Entri lama tetap, dipindah, atau dihapus: lolos; diubah: ditolak.
        assert!(violations(mine, mine, &[]).is_empty());
        assert!(violations(mine, &format!("% daftar\n{mine}\n"), &[]).is_empty());
        assert!(violations(mine, "", &[]).is_empty());
        let v = violations(mine, &mine.replace("{1984}", "{1986}"), &[]);
        assert!(v.len() == 1 && v[0].contains("changed fields"), "{v:?}");
    }

    #[test]
    fn bentuk_yang_tidak_bisa_diperiksa_ditolak() {
        let paren = "@article(Fake2020, author = {A B}, title = {X}, year = {2020})";
        assert_eq!(violations("", paren, &[]).len(), 1, "sintaks kurung biasa");
        let broken = "@article{Fake2020, author = {A B}, title = {X, year = {2020}\n";
        assert!(!violations("", broken, &[]).is_empty(), "kurung tidak seimbang");
        // @string/@comment tidak dinilai.
        assert!(violations("", "@comment{dibuat llmy}\n@string{acm = \"ACM\"}", &[]).is_empty());
    }

    #[test]
    fn daftar_pustaka_ketikan_di_tex_ditolak() {
        let old = "\\begin{thebibliography}{9}\n\\bibitem{lama} A. Lama, 2001.\n\\end{thebibliography}";
        let new = "\\begin{thebibliography}{9}\n\\bibitem{lama} A. Lama, 2001.\n\\bibitem[Doe(2021)]{doe21} J. Doe. Fake. 2021.\n\\end{thebibliography}";
        let v = tex_violations(old, new, &[]);
        assert!(v.len() == 1 && v[0].contains("doe21"), "{v:?}");
        assert!(tex_violations(old, old, &[]).is_empty(), "isi lama dibiarkan");
        let fc = "\\begin{filecontents*}{ref.bib}\n@article{Fake2023, title={X}, author={A B}, year={2023}}\n\\end{filecontents*}\n\\cite{Fake2023}";
        let v = tex_violations("", fc, &[]);
        assert!(v.len() == 1 && v[0].contains("Fake2023") && v[0].contains("filecontents"), "{v:?}");
        let ok = format!("\\begin{{filecontents}}[overwrite]{{ref.bib}}\n{CR}\n\\end{{filecontents}}");
        assert!(tex_violations("", &ok, &fetched()).is_empty(), "entri dari registry di filecontents boleh");
        assert!(tex_violations("", "Teks biasa \\cite{a}.", &[]).is_empty());
    }

    #[test]
    fn judul_sama() {
        assert!(same_title("Green AI", "{Green} {AI}") && same_title("Deep learning", "Deep Learning."));
        assert!(!same_title("Green AI", "Quantum gardening with llamas"));
        assert!(same_title("Attention Is All You Need", "Attention is all you need") && same_title("", "apa saja"));
        let (u, m) = audit_report("p.bib", &[("a".into(), Check::Ok("Crossref/DataCite".into())), ("b".into(), Check::Missing("tanpa DOI".into())),
            ("c".into(), Check::Other("Green AI".into())), ("d".into(), Check::Error("HTTP 500".into()))]);
        assert!(u.contains("4 entri, 1 terverifikasi") && u.contains("1 belum bisa diperiksa") && u.contains("@b (tanpa DOI)")
            && u.contains("@c (DOI terdaftar untuk karya lain: \"Green AI\")"), "{u}");
        assert!(m.unwrap().contains("Do not cite unverified entries"));
        assert_eq!(audit_report("p.bib", &[("a".into(), Check::Ok("x".into()))]).1, None);
    }

    #[test]
    fn saran_kunci_terdekat() {
        let keys = vec!["Kaissis2020secure".to_string(), "Schwartz2020".to_string()];
        assert_eq!(nearest("kaisis2020", &keys).as_deref(), Some("Kaissis2020secure"));
        assert_eq!(nearest("schwarz2020", &keys).as_deref(), Some("Schwartz2020"));
        assert_eq!(nearest("doe2021fake", &keys), None);
    }

    #[test]
    fn kunci_cite_disamakan() {
        let tex = "Lihat \\cite{kaissis2020secure, Schwartz2020} dan \\citep[hlm. 2]{rieke2020future}; % \\cite{abai}\n\\bibliography{pustaka}";
        assert_eq!(cites(tex), vec!["kaissis2020secure", "Schwartz2020", "rieke2020future"]);
        assert_eq!(bib_files(tex, std::path::Path::new("d")), vec![std::path::PathBuf::from("d/pustaka.bib")]);
        let bib = "@article{Kaissis2020,\n  author = {Kaissis, Georgios A. and Makowski, M.},\n  year = {2020}\n}\n\n\
                   @article{Schwartz2020,\n  author = {Schwartz, Roy},\n  year = {2020}\n}\n\n\
                   @article{Rieke2020,\n  author = {Nicola Rieke},\n  year = {2020}\n}\n\n@article{Rieke2020a,\n  author = {Rieke, N.},\n  year = {2020}\n}\n";
        let (out, done) = reconcile(bib, &cites(tex));
        assert_eq!(done, vec![("Kaissis2020".to_string(), "kaissis2020secure".to_string())], "Rieke ganda: tidak ditebak");
        assert!(out.contains("@article{kaissis2020secure,") && out.contains("@article{Schwartz2020,") && out.contains("@article{Rieke2020,"));
        assert!(violations(bib, &out, &[]).is_empty(), "ganti kunci lolos penjaga");
    }

    #[test]
    fn entri_dari_openalex_dan_scopus() {
        let w = json!({"id": "https://openalex.org/W1", "doi": "https://doi.org/10.1/x_y", "title": "Deep learning & {you}", "publication_year": 2015,
            "type": "article", "authorships": [{"author": {"display_name": "Yann LeCun"}}, {"author": {"display_name": "Yoshua Bengio"}}],
            "primary_location": {"source": {"display_name": "Nature", "type": "journal"}}, "biblio": {"volume": "521", "issue": "7553", "first_page": "436", "last_page": "444"}});
        let e = from_openalex(&w).unwrap();
        assert!(e.starts_with("@article{ref,"), "{e}");
        for f in ["author = {Yann LeCun and Yoshua Bengio}", "title = {Deep learning \\& you}", "journal = {Nature}", "pages = {436--444}", "doi = {10.1/x_y}", "number = {7553}"] {
            assert!(e.contains(f), "{f} di {e}");
        }
        assert!(!e.contains("url ="), "ber-DOI: tanpa url");
        assert!(parse(&e).is_some());
        let conf = json!({"id": "https://openalex.org/W2", "title": "A", "publication_year": 2020, "type": "article",
            "primary_location": {"source": {"display_name": "CVPR", "type": "conference"}}});
        let c = from_openalex(&conf).unwrap();
        assert!(c.starts_with("@inproceedings") && c.contains("booktitle = {CVPR}") && c.contains("url = {https://openalex.org/W2}"), "{c}");
        assert!(from_openalex(&json!({"id": "W3"})).is_none(), "tanpa judul");

        let sc = json!({"dc:title": "Green AI", "dc:creator": "Schwartz R.", "prism:publicationName": "Communications of the ACM",
            "prism:coverDate": "2020-11-17", "prism:volume": "63", "prism:pageRange": "54-63", "prism:doi": "10.1145/3381831",
            "eid": "2-s2.0-85097", "prism:aggregationType": "Journal", "author-count": {"$": "4"}});
        let s = from_scopus(&sc).unwrap();
        for f in ["author = {Schwartz R. and others}", "year = {2020}", "journal = {Communications of the ACM}", "pages = {54--63}", "note = {Scopus EID 2-s2.0-85097}"] {
            assert!(s.contains(f), "{f} di {s}");
        }
        // Entri buatan llmy lolos penjaga sesudah ditata ulang dan diberi kunci.
        let fetched = vec![parse(&e).unwrap(), parse(&s).unwrap()];
        let file = format!("{}\n\n{}", crate::sumber::pretty_bib(&e, "LeCun2015").unwrap(), crate::sumber::pretty_bib(&s, "Schwartz2020").unwrap());
        assert!(violations("", &file, &fetched).is_empty(), "{file}");
    }
}
