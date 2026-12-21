//! Tool `pdf` (2026-12-04, usul pengguna; W05/W05b): membaca PDF, khususnya artikel ilmiah dua kolom, dengan PDFium (mesin PDF
//! Chromium) lewat `pdfium-render`. Dipilih dari 7 alat pada 5 artikel Elsevier: urutan kolom benar 126/128 (PEDE 110, Docling 118),
//! daftar pustaka 266/266, baris tabel utuh 394/470, 3 dtk untuk 5 artikel. `libpdfium` (±8 MB, bblanchon/pdfium-binaries, versi
//! dipatok) diunduh llmy ke `<state>/pdfium` saat pertama dibutuhkan, seperti Tectonic; tanpa Python.
//! PDFium hanya boleh di-bind sekali per proses (`PdfiumLibraryBindingsAlreadyInitialized`): satu instans statis.

use crate::cancel::Cancel;
use crate::tools::Output;
use pdfium_render::prelude::*;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

pub const TAG: &str = "chromium/8193";
const BASE: &str = "https://github.com/bblanchon/pdfium-binaries/releases/download";

fn asset() -> Option<&'static str> {
    Some(match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => "pdfium-linux-x64.tgz",
        ("linux", "aarch64") => "pdfium-linux-arm64.tgz",
        ("macos", "x86_64") => "pdfium-mac-x64.tgz",
        ("macos", "aarch64") => "pdfium-mac-arm64.tgz",
        ("windows", "x86_64") => "pdfium-win-x64.tgz",
        ("windows", "aarch64") => "pdfium-win-arm64.tgz",
        _ => return None,
    })
}

pub fn dir() -> Option<PathBuf> {
    crate::sys::state_dir().map(|d| d.join("pdfium"))
}

/// Folder yang memuat pustaka PDFium: `LLMY_PDFIUM_LIB` (uji), atau milik llmy (`lib/`, Windows `bin/`).
fn lib_dir() -> Option<PathBuf> {
    if let Some(d) = crate::provider::env("LLMY_PDFIUM_LIB") {
        return Some(PathBuf::from(d));
    }
    dir().map(|d| d.join(if cfg!(windows) { "bin" } else { "lib" }))
}

/// Binary musl statis (rilis Linux untuk Alpine) tidak bisa memuat pustaka dinamis: PDFium tidak bisa dipakai
/// (laporan pengguna 2026-12-05: "Dynamic loading not supported"). Rilis Linux glibc bisa.
pub const STATIC: bool = cfg!(all(target_os = "linux", target_env = "musl"));
pub const STATIC_MSG: &str = "llmy ini binary musl statis, yang tidak bisa memuat PDFium. Di Linux biasa (glibc) pasang ulang llmy: \
curl -fsSL https://ll.my.id/install.sh | sh (installer memilih versi glibc). Di Alpine/musl, PDF belum didukung.";

/// Pustaka PDFium yang bisa dipakai, bila ada.
pub fn lib() -> Option<PathBuf> {
    let d = lib_dir()?;
    Some(Pdfium::pdfium_platform_library_name_at_path(&d)).filter(|p| p.is_file())
}

pub fn install(cancel: &Cancel) -> Result<PathBuf, String> {
    if STATIC {
        return Err(STATIC_MSG.into());
    }
    let a = asset().ok_or_else(|| format!("PDFium belum punya binary untuk {} {}", std::env::consts::OS, std::env::consts::ARCH))?;
    let d = dir().ok_or("folder state tidak ditemukan")?;
    std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    let base = crate::provider::env("LLMY_PDFIUM_URL").unwrap_or_else(|| BASE.into());
    let url = format!("{base}/{}/{a}", TAG.replace('/', "%2F"));
    let arch = d.join(a);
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
    run(Command::new("curl").args(["-fsSL", "--retry", "2", "-o"]).arg(&arch).arg(&url), "curl")?;
    run(Command::new("tar").arg("-xzf").arg(&arch).arg("-C").arg(&d), "tar")?;
    let _ = std::fs::remove_file(&arch);
    lib().ok_or_else(|| format!("pustaka PDFium tidak ada di {} sesudah dibuka", d.display()))
}

pub fn remove() -> Result<(), String> {
    match dir() {
        Some(d) if d.exists() => std::fs::remove_dir_all(&d).map_err(|e| format!("{}: {e}", d.display())),
        _ => Ok(()),
    }
}

static PDFIUM: OnceLock<Pdfium> = OnceLock::new();

/// PDFium yang sudah di-bind (sekali per proses); Err bila pustakanya belum dipasang.
fn pdfium() -> Result<&'static Pdfium, String> {
    if let Some(p) = PDFIUM.get() {
        return Ok(p);
    }
    if STATIC {
        return Err(STATIC_MSG.into());
    }
    let l = lib().ok_or("PDFium belum dipasang (llmy pdf install)")?;
    let b = Pdfium::bind_to_library(&l).map_err(|e| format!("PDFium {}: {e}", l.display()))?;
    Ok(PDFIUM.get_or_init(|| Pdfium::new(b)))
}

/// Buka PDF; password salah atau tidak diberi -> pesan yang jelas.
fn load(path: &Path, password: Option<&str>) -> Result<PdfDocument<'static>, String> {
    pdfium()?.load_pdf_from_file(path, password).map_err(|e| match e {
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::PasswordError) if password.is_some() => "password PDF salah".to_string(),
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::PasswordError) => {
            "PDF ini dilindungi password; beri password lewat argumen password (tanyakan ke pengguna, jangan menebak)".to_string()
        }
        e => format!("{}: {e}", path.display()),
    })
}

fn texts(doc: &PdfDocument) -> Vec<String> {
    doc.pages().iter().map(|p| p.text().map(|t| t.all()).unwrap_or_default()).collect()
}

/// Teks per halaman.
pub fn pages(path: &Path) -> Result<Vec<String>, String> {
    Ok(read(path, None)?.pages)
}

/// Halaman tanpa lapisan teks (hasil scan atau gambar saja).
const SCAN_CHARS: usize = 40;

/// Halaman hasil scan: teksnya hampir kosong dan memuat gambar (halaman kosong atau judul pendek bukan scan).
pub fn scanned(page: &str, has_image: bool) -> bool {
    has_image && page.chars().filter(|c| !c.is_whitespace()).count() < SCAN_CHARS
}

/// Halaman yang memuat objek gambar.
fn image_pages(doc: &PdfDocument) -> Vec<bool> {
    doc.pages().iter().map(|p| p.objects().iter().any(|o| o.object_type() == PdfPageObjectType::Image)).collect()
}

/// Identitas dokumen: judul dan penulis dari metadata (yang berupa nama file atau "Microsoft Word - ..." dibuang), DOI dari
/// metadata atau halaman pertama.
#[derive(Clone, Default)]
pub struct Meta {
    pub title: Option<String>,
    pub authors: Option<String>,
    pub doi: Option<String>,
}

/// Isi PDF yang sudah diekstrak: teks per halaman, halaman yang memuat gambar, identitas.
pub struct Parsed {
    pub pages: Vec<String>,
    pub images: Vec<bool>,
    pub meta: Meta,
}

fn parse_doc(doc: &PdfDocument) -> Parsed {
    let pages = texts(doc);
    let meta = meta(doc, pages.first().map_or("", String::as_str));
    Parsed { images: image_pages(doc), pages, meta }
}

/// Cache ekstraksi di folder state (2026-12-05, usul pengguna): `<state>/pdf-cache/<hash isi>-<ukuran>-<versi>.json`. Kunci dari isi
/// file, jadi PDF yang berubah tidak memakai cache lama; tidak di folder proyek (tidak ikut git, tidak menyalin teks berhak cipta ke
/// sana). PDF berpassword tidak di-cache (teks hasil dekripsi tidak ditulis ke disk). Maksimal `CACHE_MAX` dokumen, yang lama dibuang.
const CACHE_V: u32 = 1;
const CACHE_MAX: usize = 300;

pub fn cache_dir() -> Option<PathBuf> {
    crate::sys::state_dir().map(|d| d.join("pdf-cache"))
}

fn cache_get(f: &Path) -> Option<Parsed> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(f).ok()?).ok()?;
    let strs = |k: &str| v[k].as_array().map(|a| a.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect::<Vec<_>>());
    let opt = |k: &str| v["meta"][k].as_str().map(String::from);
    let pages = strs("pages")?;
    let images: Vec<bool> = v["images"].as_array()?.iter().map(|x| x.as_bool().unwrap_or(false)).collect();
    if images.len() != pages.len() {
        return None;
    }
    // Dipakai lagi: tanggal diperbarui agar tidak dibuang lebih dulu.
    let _ = std::fs::File::options().append(true).open(f).and_then(|h| h.set_modified(std::time::SystemTime::now()));
    Some(Parsed { pages, images, meta: Meta { title: opt("title"), authors: opt("authors"), doi: opt("doi") } })
}

fn cache_put(dir: &Path, f: &Path, p: &Parsed) {
    let v = serde_json::json!({"pages": p.pages, "images": p.images,
        "meta": {"title": p.meta.title, "authors": p.meta.authors, "doi": p.meta.doi}});
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let tmp = f.with_extension("part");
    if std::fs::write(&tmp, v.to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, f);
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut all: Vec<(std::time::SystemTime, PathBuf)> =
        rd.flatten().filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
    if all.len() > CACHE_MAX {
        all.sort();
        for (_, old) in &all[..all.len() - CACHE_MAX] {
            let _ = std::fs::remove_file(old);
        }
    }
}

/// Isi PDF, dari cache bila ada.
pub fn read(path: &Path, password: Option<&str>) -> Result<Parsed, String> {
    if password.is_none()
        && let Some(dir) = cache_dir()
        && let Ok(bytes) = std::fs::read(path)
    {
        let f = dir.join(format!("{:016x}-{}-{CACHE_V}-{}.json", crate::sys::fnv(&bytes), bytes.len(), TAG.replace('/', "_")));
        if let Some(p) = cache_get(&f) {
            return Ok(p);
        }
        let p = parse_doc(&load(path, None)?);
        cache_put(&dir, &f, &p);
        return Ok(p);
    }
    Ok(parse_doc(&load(path, password)?))
}

/// Identitas dari Markdown OXR: judul = judul pertama (`#`), DOI dari teks.
fn meta_from_md(md: &str) -> Meta {
    let title = md
        .lines()
        .find_map(|l| l.trim_start().strip_prefix('#').map(|s| s.trim_start_matches('#').trim().to_string()))
        .filter(|t| t.chars().count() >= 4);
    let doi = crate::sumber::dois(md).into_iter().next();
    Meta { title, authors: None, doi }
}

/// Isi dokumen lewat OXR (Markdown utuh sebagai satu "halaman"), dari cache bila ada. Hanya saat `LLMY_OXR_URL` diatur.
pub fn read_oxr(path: &Path, cancel: &Cancel) -> Result<Parsed, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let name = path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| "dokumen.pdf".into());
    let build = |md: String| Parsed { meta: meta_from_md(&md), images: vec![false], pages: vec![md] };
    if let Some(dir) = cache_dir() {
        let f = dir.join(format!("{:016x}-{}-oxr{CACHE_V}.json", crate::sys::fnv(&bytes), bytes.len()));
        if let Some(p) = cache_get(&f) {
            return Ok(p);
        }
        let p = build(crate::oxr::parse(&name, &bytes, cancel)?);
        cache_put(&dir, &f, &p);
        return Ok(p);
    }
    Ok(build(crate::oxr::parse(&name, &bytes, cancel)?))
}

fn meta(doc: &PdfDocument, first: &str) -> Meta {
    let get = |t| {
        doc.metadata().get(t).map(|m| m.value().trim().to_string()).filter(|v| {
            let l = v.to_lowercase();
            v.chars().count() >= 4 && !l.starts_with("microsoft word") && l != "untitled"
                && ![".doc", ".docx", ".pdf", ".tex", ".dvi"].iter().any(|x| l.ends_with(x))
        })
    };
    let (title, authors) = (get(PdfDocumentMetadataTagType::Title), get(PdfDocumentMetadataTagType::Author));
    let extra = [get(PdfDocumentMetadataTagType::Subject), get(PdfDocumentMetadataTagType::Keywords)].into_iter().flatten().collect::<Vec<_>>().join(" ");
    // Halaman 1 sebelum daftar pustaka: pada PDF pendek, DOI pertama bisa milik rujukan.
    let before = references_start(first).map_or(first, |i| &first[..i]);
    let head: String = before.chars().take(6000).collect();
    let doi = crate::sumber::dois(&extra).into_iter().next().or_else(|| crate::sumber::dois(&head).into_iter().next());
    Meta { title, authors, doi }
}

impl Meta {
    fn header(&self) -> String {
        let mut h = String::new();
        if let Some(t) = &self.title {
            h += &format!("Title: {t}\n");
        }
        if let Some(a) = &self.authors {
            h += &format!("Authors: {a}\n");
        }
        if let Some(d) = &self.doi {
            h += &format!("DOI: {d} (to cite this document, call bibtex with this DOI)\n");
        }
        h
    }
}

/// Lebar gambar halaman: cukup untuk teks 9 pt dua kolom; maksimal halaman per panggilan.
const IMG_WIDTH: Pixels = 1100;
const IMG_MAX: usize = 3;

thread_local! {
    static IMAGES: std::cell::RefCell<Vec<(String, String)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Gambar (base64) dari panggilan tool terakhir di thread ini, dengan keterangan asalnya ("Page 3 of a.pdf"), untuk ditempel ke
/// hasil tool atau disalin model vision pembantu. Lewat thread-local agar `Output` tidak berubah; sub-agent paralel memakai thread
/// sendiri.
pub fn take_images() -> Vec<(String, String)> {
    IMAGES.with(|i| std::mem::take(&mut *i.borrow_mut()))
}

thread_local! {
    /// Panggilan `pdf` terakhir di thread ini (path, argumen, batas), untuk diulang dengan salinan model vision pembantu.
    static LAST: std::cell::RefCell<Option<(PathBuf, Value, usize)>> = const { std::cell::RefCell::new(None) };
}

/// Ulangi panggilan `pdf` terakhir dengan salinan halaman (nomor halaman -> teks) dari model vision pembantu: salinan menjadi isi
/// halaman itu, jadi `find`/`section`/`references` bekerja di atasnya dan penanda "tanpa lapisan teks" tidak muncul untuknya.
pub fn rerun_with(transcripts: &[(usize, String)], cancel: &Cancel) -> Option<Output> {
    let (path, mut a, max) = LAST.with(|l| l.borrow().clone())?;
    a["_transcripts"] = Value::Object(transcripts.iter().map(|(p, t)| (p.to_string(), Value::String(t.clone()))).collect());
    Some(run(&path, &a, max, cancel))
}

/// Nomor halaman dari keterangan gambar ("Page 3 of a.pdf").
pub fn page_of(what: &str) -> Option<usize> {
    what.strip_prefix("Page ")?.split_whitespace().next()?.parse().ok()
}

pub fn push_image(what: String, b64: String) {
    IMAGES.with(|i| i.borrow_mut().push((what, b64)));
}

pub fn b64_of(d: &[u8]) -> String {
    b64(d)
}

fn b64(d: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(d.len().div_ceil(3) * 4);
    for c in d.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for k in 0..4 {
            if k <= c.len() {
                s.push(A[(n >> (18 - 6 * k) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

/// Render satu halaman (1-based) ke JPEG.
fn render(doc: &PdfDocument, page: usize) -> Result<Vec<u8>, String> {
    let p = doc.pages().get((page - 1) as PdfPageIndex).map_err(|e| e.to_string())?;
    let cfg = PdfRenderConfig::new().set_target_width(IMG_WIDTH).set_maximum_height(1600).render_form_data(true);
    let bmp = p.render_with_config(&cfg).map_err(|e| e.to_string())?;
    let (w, h) = (bmp.width() as u16, bmp.height() as u16);
    let mut out = vec![];
    jpeg_encoder::Encoder::new(&mut out, 70).encode(&bmp.as_rgba_bytes(), w, h, jpeg_encoder::ColorType::Rgba).map_err(|e| e.to_string())?;
    Ok(out)
}

/// Tempelkan gambar halaman untuk model yang bisa melihat gambar. Ok(halaman yang ditempel).
fn attach(path: &Path, password: Option<&str>, pages: &[usize]) -> Result<Vec<usize>, String> {
    let doc = load(path, password)?;
    let doc = &doc;
    let name = path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    let mut done = vec![];
    for &p in pages.iter().take(IMG_MAX) {
        let j = render(doc, p)?;
        push_image(format!("Page {p} of {name}"), b64(&j));
        done.push(p);
    }
    Ok(done)
}

/// Baris dipertahankan (tabel tetap satu baris per baris), tanda hubung di akhir baris disambung, dan baris kosong disisipkan
/// sesudah baris pendek yang menutup kalimat (akhir paragraf) supaya `find` memilih per paragraf.
pub fn paragraphs(page: &str) -> String {
    let lines: Vec<&str> = page.lines().map(|l| l.trim_end_matches('\r').trim()).collect();
    let typical = {
        let mut v: Vec<usize> = lines.iter().map(|l| l.chars().count()).filter(|n| *n > 20).collect();
        v.sort_unstable();
        v.get(v.len() * 3 / 4).copied().unwrap_or(80)
    };
    let mut out = String::new();
    for (i, l) in lines.iter().enumerate() {
        if l.is_empty() {
            continue;
        }
        let next = lines.get(i + 1).copied().unwrap_or("");
        if let Some(stem) = l.strip_suffix('-').filter(|s| s.ends_with(|c: char| c.is_alphabetic()))
            && next.starts_with(|c: char| c.is_lowercase())
        {
            out += stem;
            continue;
        }
        out += l;
        let ends = l.ends_with(['.', '?', '!', ':']);
        let short = l.chars().count() * 10 < typical * 8;
        out += if ends && short { "\n\n" } else { "\n" };
    }
    out
}

/// "1-3,5" -> halaman (1-based) yang ada, urut tanpa ulang.
pub fn page_list(spec: &str, n: usize) -> Vec<usize> {
    let mut v: Vec<usize> = vec![];
    for part in spec.split([',', ' ']).filter(|s| !s.is_empty()) {
        let (a, b) = part.split_once('-').unwrap_or((part, part));
        if let (Ok(a), Ok(b)) = (a.trim().parse::<usize>(), b.trim().parse::<usize>()) {
            for p in a.min(b).max(1)..=a.max(b).min(n) {
                if !v.contains(&p) {
                    v.push(p);
                }
            }
        }
    }
    v.sort_unstable();
    v
}

/// Bagian daftar pustaka: dari judul References/Bibliography/Daftar Pustaka terakhir sampai akhir.
/// Awal judul daftar pustaka pertama (indeks byte), bila ada.
fn references_start(text: &str) -> Option<usize> {
    // Teks mentah PDFium memakai \r\n.
    static R: OnceLock<regex_lite::Regex> = OnceLock::new();
    let r = R.get_or_init(|| regex_lite::Regex::new(r"(?mi)^[ \t]*(references|bibliography|daftar pustaka|referensi)[ \t\r]*$").unwrap());
    r.find(text).map(|m| m.start())
}

pub fn references(text: &str) -> Option<&str> {
    let lower = text.to_lowercase();
    ["\nreferences\n", "\nbibliography\n", "\ndaftar pustaka\n", "\nreferensi\n"]
        .iter()
        .filter_map(|h| lower.rfind(h).map(|i| i + h.len()))
        .max()
        .map(|i| &text[i..])
}

/// Judul bagian bernomor ("4.2. A matrix ...", "1 Introduction") dan bagian penutup tanpa nomor (References, Acknowledgments, ...):
/// (indeks baris, kedalaman nomor atau 0, judul). Butir daftar ("1. Solve for X: ...") dan kalimat bernomor disaring lewat panjang,
/// titik akhir, dan nomor yang harus naik.
pub fn headings(lines: &[&str]) -> Vec<(usize, usize, String)> {
    static R: OnceLock<regex_lite::Regex> = OnceLock::new();
    let r = R.get_or_init(|| regex_lite::Regex::new(r"^(\d{1,2}(?:\.\d{1,2}){0,3})\.?\s+(\S.*)$").unwrap());
    const BACK: [&str; 10] = ["references", "bibliography", "acknowledgments", "acknowledgements", "acknowledgment", "acknowledgement",
        "declaration of competing interest", "data availability", "credit authorship contribution statement", "appendix"];
    let mut out = vec![];
    let mut last: Vec<u32> = vec![];
    for (i, l) in lines.iter().enumerate() {
        let t = l.trim();
        let low = t.to_lowercase();
        if BACK.iter().any(|b| low == *b || (low.starts_with(b) && t.len() < 40)) {
            out.push((i, 0, t.to_string()));
            continue;
        }
        let Some(c) = r.captures(t) else { continue };
        let title = &c[2];
        // Judul boleh bertitik dua ("2. Background: ML inference ..."); butir daftar bernomor tersaring karena nomornya mundur.
        if !title.starts_with(char::is_uppercase) || t.chars().count() > 90 || title.ends_with('.') || title.split_whitespace().count() > 12 {
            continue;
        }
        let num: Vec<u32> = c[1].split('.').filter_map(|x| x.parse().ok()).collect();
        if !last.is_empty() && num <= last {
            continue;
        }
        last = num.clone();
        out.push((i, num.len(), t.to_string()));
    }
    out
}

/// Satu bagian utuh menurut judulnya ("Methodology", "4.2", "results"): dari judul itu sampai judul berikutnya yang setingkat
/// atau lebih tinggi, atau bagian penutup.
pub fn section<'a>(text: &'a str, want: &str) -> Result<(String, &'a str), Vec<String>> {
    let lines: Vec<&str> = text.lines().collect();
    let hs = headings(&lines);
    let w = want.trim().to_lowercase();
    let words: Vec<&str> = w.split(|c: char| !c.is_alphanumeric() && c != '.').filter(|x| !x.is_empty()).collect();
    let hit = hs.iter().position(|(_, _, h)| {
        let low = h.to_lowercase();
        low.split_whitespace().next() == Some(w.trim_end_matches('.')) || low.split_whitespace().next().map(|n| n.trim_end_matches('.')) == Some(w.trim_end_matches('.'))
            || (!words.is_empty() && words.iter().all(|x| low.contains(x)))
    });
    let Some(k) = hit else { return Err(hs.iter().map(|(_, _, h)| h.clone()).collect()) };
    let (start, depth, title) = &hs[k];
    let end = hs[k + 1..].iter().find(|(_, d, _)| *d == 0 || (*depth > 0 && *d <= *depth)).map_or(lines.len(), |(i, _, _)| *i);
    let off: usize = lines[..*start].iter().map(|l| l.len() + 1).sum();
    let len: usize = lines[*start..end].iter().map(|l| l.len() + 1).sum();
    Ok((title.clone(), &text[off..(off + len).min(text.len())]))
}

const TABLE_NOTE: &str = "[llmy: text extracted from the PDF; table rows are kept one per line without column markers. Check numbers \
    that matter against the page.]";

/// Judul Markdown (baris diawali `#`..`######` lalu spasi), dengan level dan offset byte awal barisnya.
fn md_headings(md: &str) -> Vec<(usize, usize, String)> {
    let mut v = Vec::new();
    let mut off = 0usize;
    for l in md.lines() {
        let t = l.trim_start();
        let level = t.chars().take_while(|&c| c == '#').count();
        if (1..=6).contains(&level) && t.as_bytes().get(level) == Some(&b' ') {
            let title = t[level..].trim();
            if !title.is_empty() {
                v.push((off, level, title.to_string()));
            }
        }
        off += l.len() + 1;
    }
    v
}

/// Bagian Markdown menurut judul yang memuat `want`: dari judul itu sampai judul berlevel sama/lebih tinggi berikutnya.
/// Err berisi daftar judul yang ada.
fn md_section<'a>(md: &'a str, want: &str) -> Result<(String, &'a str), Vec<String>> {
    let w = want.trim().to_lowercase();
    let heads = md_headings(md);
    let Some(i) = heads.iter().position(|(_, _, h)| h.to_lowercase().contains(&w)) else {
        return Err(heads.into_iter().map(|(_, _, h)| h).collect());
    };
    let (start, level, title) = (heads[i].0, heads[i].1, heads[i].2.clone());
    let end = heads[i + 1..].iter().find(|(_, l, _)| *l <= level).map_or(md.len(), |(o, _, _)| *o);
    Ok((title, md[start..end.min(md.len())].trim()))
}

/// Jalur tool `pdf` saat OXR aktif (`LLMY_OXR_URL`): dokumen menjadi Markdown utuh (tabel jadi HTML, rumus jadi LaTeX), lalu
/// find/part/section/references bekerja di atasnya. Scan dan gambar sudah dikenali OXR, jadi tidak ada jalur vision di sini.
fn oxr_run(path: &Path, a: &Value, max: usize, cancel: &Cancel) -> Output {
    let parsed = match read_oxr(path, cancel) {
        Ok(p) => p,
        Err(e) => return Output::err(e),
    };
    let name = path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    let md = parsed.pages.first().map(String::as_str).unwrap_or("");
    let info = &parsed.meta;
    let img = match &a["image"] {
        Value::String(s) => s.clone(),
        Value::Number(x) => x.to_string(),
        _ => String::new(),
    };
    if !img.trim().is_empty() {
        return Output::err("OXR sudah mengubah seluruh dokumen (termasuk gambar dan hasil scan) menjadi teks; baca dengan find/section, tanpa image");
    }
    if a["references"].as_bool() == Some(true)
        && let Some(refs) = references(md)
    {
        let dois = crate::sumber::dois(refs);
        let mut t = format!("{name} (OXR): reference list ({} DOIs found)\n\n{}", dois.len(), crate::web::cut(refs, max * 3 / 4).0);
        if !dois.is_empty() {
            t += &format!(
                "\n\nDOIs: {}\nTo put these works into a .bib file, call bibtex with the DOIs; works without a DOI can be found \
                 with openalex by title and added by OpenAlex id.",
                dois.join(", ")
            );
        }
        return Output { summary: format!("daftar pustaka, {} DOI", dois.len()), text: t, ok: true };
    }
    if let Some(want) = a["section"].as_str().filter(|w| !w.trim().is_empty()) {
        return match md_section(md, want) {
            Ok((title, part)) => {
                let mut o = crate::web::focus(part, a, format!("bagian {title}"), max);
                if o.ok {
                    o.text = format!("{name} (OXR): section \"{title}\"\n\n{}\n\n{TABLE_NOTE}", o.text);
                }
                o
            }
            Err(all) => Output::err(format!(
                "section \"{want}\" not found in {name}. Sections: {}",
                if all.is_empty() { "(none detected; use find)".into() } else { all.join(" | ") }
            )),
        };
    }
    let outline: Vec<String> = md_headings(md).into_iter().map(|(_, _, h)| h).take(40).collect();
    let no_refs = if a["references"].as_bool() == Some(true) { "[no References section found; the document text follows]\n" } else { "" };
    let mut o = crate::web::focus(md, a, "dokumen (OXR)".into(), max);
    if o.ok {
        let sections = if outline.is_empty() { String::new() } else { format!("Sections (read one with section): {}\n", outline.join(" | ")) };
        o.text = format!("{name} (OXR, Markdown):\n{}{sections}\n{no_refs}{}\n\n{TABLE_NOTE}", info.header(), o.text);
    }
    o
}

pub fn run(path: &Path, a: &Value, max: usize, cancel: &Cancel) -> Output {
    LAST.with(|l| *l.borrow_mut() = Some((path.to_path_buf(), a.clone(), max)));
    let mut o = run_inner(path, a, max, cancel);
    if let Some(m) = a["_moved"].as_str() {
        o.text = format!("[llmy: {m}]\n{}", o.text);
    }
    o
}

fn run_inner(path: &Path, a: &Value, max: usize, cancel: &Cancel) -> Output {
    if cancel.is_set() {
        return Output::err("dibatalkan");
    }
    // Diisi llmy: gambar bisa dipakai (model utama bisa melihat, atau ada model vision pembantu `_eyes` yang menyalinnya).
    let vision = a["_vision"].as_bool() == Some(true);
    let eyes = a["_eyes"].as_bool() == Some(true);
    let pw = a["password"].as_str().filter(|p| !p.is_empty());
    // OXR (LLMY_OXR_URL): pengurai dokumen lokal yang mengembalikan Markdown (tabel/rumus/urutan baca). Menggantikan jalur PDFium.
    if pw.is_none() && crate::oxr::enabled() {
        return oxr_run(path, a, max, cancel);
    }
    let parsed = match read(path, pw) {
        Ok(p) => p,
        Err(e) => return Output::err(e),
    };
    // Salinan model vision pembantu menggantikan teks halaman yang tidak punya lapisan teks (`rerun_with`).
    let mut pages = parsed.pages.clone();
    let mut copied = std::collections::BTreeSet::new();
    for (k, v) in a["_transcripts"].as_object().into_iter().flatten() {
        if let (Ok(p), Some(t)) = (k.parse::<usize>(), v.as_str())
            && (1..=pages.len()).contains(&p)
        {
            pages[p - 1] = t.to_string();
            copied.insert(p);
        }
    }
    let (all, pics) = (&pages, &parsed.images);
    let scan = |p: usize| !copied.contains(&p) && scanned(&all[p - 1], pics.get(p - 1).copied().unwrap_or(false));
    let n = all.len();
    let name = path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    let info = &parsed.meta;
    let look = |p: usize| if vision { format!("look at it with image=\"{p}\"") } else { "this model cannot see images; a vision model could read it (/model, or a vision helper with /vision)".into() };
    let body = |sel: &[usize]| -> String {
        sel.iter().map(|&p| {
            if scan(p) {
                format!("## Page {p}\n\n[llmy: page {p} has no text layer (scanned or image only); {}. Do not guess its content.]", look(p))
            } else {
                format!("## Page {p}\n\n{}", paragraphs(&all[p - 1]))
            }
        }).collect::<Vec<_>>().join("\n\n")
    };
    let spec_of = |k: &str| match &a[k] {
        Value::String(s) => s.clone(),
        Value::Number(x) => x.to_string(),
        _ => String::new(),
    };
    // Gambar halaman untuk model yang bisa melihat gambar (tabel rumit, grafik, rumus, halaman scan).
    let img = spec_of("image");
    if !img.trim().is_empty() {
        if !vision {
            return Output::err("this model cannot see images; read the text with pages/find/section, or switch to a vision model (/model) or set a vision helper (/vision)");
        }
        let want = page_list(&img, n);
        if want.is_empty() {
            return Output::err(format!("halaman di luar jangkauan: {name} punya {n} halaman"));
        }
        // Sudah disalin model pembantu: salinannya adalah isi halaman.
        if eyes && want.iter().all(|p| copied.contains(p)) {
            let list = want.iter().map(usize::to_string).collect::<Vec<_>>().join(", ");
            return Output { text: format!("{name}: page {list}, transcribed from the image by a vision model.\n\n{}", body(&want)),
                            summary: format!("salinan halaman {list}"), ok: true };
        }
        return match attach(path, pw, &want) {
            Ok(done) => {
                let list = done.iter().map(usize::to_string).collect::<Vec<_>>().join(", ");
                let more = if want.len() > done.len() { format!(" (at most {IMG_MAX} pages per call)") } else { String::new() };
                let how = if eyes {
                    format!("page {list} was transcribed from its image by a vision model (transcript below the text layer){more}. Numbers can be misread; check those that matter")
                } else {
                    format!("image of page {list} is attached{more}. Look at the image to answer; its text layer is below")
                };
                Output {
                    text: format!("{name}: {how}.\n\n{}", body(&done)),
                    summary: format!("gambar halaman {list}"),
                    ok: true,
                }
            }
            Err(e) => Output::err(format!("render halaman gagal: {e}")),
        };
    }
    let mut no_refs = String::new();
    let refs_text = if a["references"].as_bool() == Some(true) { body(&(1..=n).collect::<Vec<_>>()) } else { String::new() };
    match references(&refs_text) {
        // Tanpa daftar pustaka (PDF scan, model kecil yang asal mengisi references=true): lanjut ke jalur biasa dengan catatan.
        None if a["references"].as_bool() == Some(true) => no_refs = "[no References section found; the document text follows]\n".into(),
        None => {}
        Some(refs) => {
        let dois = crate::sumber::dois(refs);
        let mut t = format!("{name}: reference list ({} DOIs found)\n\n{}", dois.len(), crate::web::cut(refs, max * 3 / 4).0);
        if !dois.is_empty() {
            t += &format!("\n\nDOIs: {}\nTo put these works into a .bib file, call bibtex with the DOIs; works without a DOI can be found \
                           with openalex by title and added by OpenAlex id.", dois.join(", "));
        }
        return Output { summary: format!("daftar pustaka, {} DOI", dois.len()), text: t, ok: true };
        }
    }
    let spec = spec_of("pages");
    let sel: Vec<usize> = if spec.trim().is_empty() { (1..=n).collect() } else { page_list(&spec, n) };
    if sel.is_empty() {
        return Output::err(format!("halaman di luar jangkauan: {name} punya {n} halaman"));
    }
    let text = body(&sel);
    // Seluruh halaman yang diminta tanpa teks (PDF hasil scan): model vision langsung diberi gambar beberapa halaman pertama.
    let blank: Vec<usize> = sel.iter().copied().filter(|&p| scan(p)).collect();
    let mut note = String::new();
    if !blank.is_empty() && blank.len() == sel.len() {
        note = if vision {
            match attach(path, pw, &blank) {
                Ok(done) if eyes => format!(
                    "[llmy: these pages have no text layer (scanned PDF). Page {} was transcribed from its image by a vision model (transcript at \
                     the end); numbers can be misread. For other pages call pdf with image=\"N\".]\n\n",
                    done.iter().map(usize::to_string).collect::<Vec<_>>().join(", ")
                ),
                Ok(done) => format!(
                    "[llmy: these pages have no text layer (scanned PDF). Images of page {} are attached; read them from the images. \
                     For other pages call pdf with image=\"N\".]\n\n",
                    done.iter().map(usize::to_string).collect::<Vec<_>>().join(", ")
                ),
                Err(e) => format!("[llmy: scanned PDF; rendering failed: {e}]\n\n"),
            }
        } else {
            "[llmy: this PDF has no text layer (scanned). Its text cannot be read with this model; tell the user, and suggest a vision model (/model) or a vision helper (/vision). \
             Do not guess the content.]\n\n".into()
        };
    }
    let outline: Vec<String> = headings(&text.lines().collect::<Vec<_>>()).into_iter().map(|(_, _, h)| h).take(40).collect();
    if let Some(want) = a["section"].as_str().filter(|w| !w.trim().is_empty()) {
        return match section(&text, want) {
            Ok((title, part)) => {
                let mut o = crate::web::focus(part, a, format!("bagian {title}"), max);
                if o.ok {
                    o.text = format!("{name}: section \"{title}\"\n\n{}\n\n{TABLE_NOTE}", o.text);
                }
                o
            }
            Err(all) => Output::err(format!("section \"{want}\" not found in {name}. Sections: {}", if all.is_empty() { "(none detected; use find)".into() } else { all.join(" | ") })),
        };
    }
    let summary = format!("{n} halaman{}", if sel.len() < n { format!(", halaman {}-{}", sel[0], sel[sel.len() - 1]) } else { String::new() });
    let mut o = crate::web::focus(&text, a, summary, max);
    if o.ok {
        let sections = if outline.is_empty() { String::new() } else { format!("Sections (read one with section): {}\n", outline.join(" | ")) };
        o.text = format!("{name}: {n} pages\n{}{sections}\n{no_refs}{note}{}\n\n{TABLE_NOTE}", info.header(), o.text);
    }
    o
}

/// `llmy pdf [install|status|remove|teks <file>]`.
pub fn cli(args: &[String]) -> i32 {
    let cancel = Cancel::default();
    let r = match args.first().map(String::as_str).unwrap_or("status") {
        "install" => {
            if !STATIC {
                eprintln!("Mengunduh PDFium ({TAG}, {})…", asset().unwrap_or("?"));
            }
            install(&cancel).map(|p| format!("PDFium terpasang: {}", p.display()))
        }
        "status" if STATIC => Err(STATIC_MSG.into()),
        "status" => Ok(match lib() {
            Some(p) => format!("PDFium: {}", p.display()),
            None => "PDFium belum dipasang. Pasang: llmy pdf install (atau /pdf di chat).".into(),
        }),
        "remove" => remove().map(|_| "PDFium milik llmy dihapus.".into()),
        // Salinan satu halaman oleh model vision (jalur yang sama dengan model pembantu `--vision`): untuk mencoba model, dan W07.
        "salin" => match (args.get(1), args.get(2).and_then(|p| p.parse::<usize>().ok())) {
            (Some(f), Some(page)) => {
                let path = Path::new(f);
                let spec = args.get(3).cloned().or_else(|| crate::vision::specs("lokal", None).into_iter().next());
                match spec {
                    None => Err("tidak ada model vision lokal; beri model: llmy pdf salin <file> <halaman> <profil/model>".into()),
                    Some(spec) => attach(path, None, &[page]).and_then(|_| {
                        let (what, img) = take_images().into_iter().next().ok_or("render gagal")?;
                        let mut p = crate::provider::Provider::with_options(&spec, None, None, None, Default::default())?;
                        let t0 = std::time::Instant::now();
                        let (t, ..) = crate::vision::transcribe(&mut p, &img, &what, &cancel)?;
                        eprintln!("{} · {:.1} dtk", p.label(), t0.elapsed().as_secs_f32());
                        Ok(t)
                    }),
                }
            }
            _ => Err("pakai: llmy pdf salin <file.pdf> <halaman> [profil/model]".into()),
        },
        "info" => match args.get(1) {
            Some(f) => read(Path::new(f), None).map(|d| {
                let (all, pics, m) = (&d.pages, &d.images, &d.meta);
                let scans: Vec<String> = (1..=all.len()).filter(|&p| scanned(&all[p - 1], pics[p - 1])).map(|p| p.to_string()).collect();
                format!("{} halaman{}\n{}", all.len(), if scans.is_empty() { String::new() } else { format!("; tanpa teks (scan): {}", scans.join(", ")) }, m.header())
                    .trim_end().to_string()
            }),
            None => Err("pakai: llmy pdf info <file.pdf>".into()),
        },
        "teks" | "text" => match args.get(1) {
            // OXR aktif: Markdown utuh (tabel/rumus) alih-alih teks PDFium.
            Some(f) if crate::oxr::enabled() => read_oxr(Path::new(f), &cancel).and_then(|p| {
                let md = p.pages.into_iter().next().unwrap_or_default();
                match args.get(2) {
                    None => Ok(md),
                    Some(w) => md_section(&md, w)
                        .map(|(_, part)| part.to_string())
                        .map_err(|hs| format!("bagian \"{w}\" tidak ada. Bagian: {}", hs.join(" | "))),
                }
            }),
            Some(f) => pages(Path::new(f)).and_then(|p| {
                let all = p.iter().enumerate().map(|(i, t)| format!("## Page {}\n\n{}", i + 1, paragraphs(t))).collect::<Vec<_>>().join("\n\n");
                match args.get(2) {
                    None => Ok(all),
                    Some(w) => section(&all, w).map(|(_, part)| part.to_string())
                        .map_err(|hs| format!("bagian \"{w}\" tidak ada. Bagian: {}", hs.join(" | "))),
                }
            }),
            None => Err("pakai: llmy pdf teks <file.pdf> [bagian]".into()),
        },
        _ => Err("pakai: llmy pdf [install|status|remove|info <file.pdf>|teks <file.pdf> [bagian]|salin <file.pdf> <halaman> [model]]".into()),
    };
    match r {
        Ok(m) => {
            println!("{m}");
            0
        }
        Err(e) => {
            eprintln!("llmy pdf: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_dan_scan() {
        assert_eq!(b64(b""), "");
        assert_eq!(b64(b"f"), "Zg==");
        assert_eq!(b64(b"fo"), "Zm8=");
        assert_eq!(b64(b"foobar"), "Zm9vYmFy");
        assert!(scanned("  \n 1 \n", true) && !scanned("  \n 1 \n", false) && !scanned(&"teks ".repeat(20), true));
        assert_eq!(references_start("Judul\r\nIsi 10.1/a\r\nReferences\r\n[1] x 10.1/b"), Some(19));
    }

    #[test]
    fn halaman_dan_paragraf() {
        assert_eq!(page_list("1-3,5", 4), vec![1, 2, 3]);
        assert_eq!(page_list("3-1, 2", 10), vec![1, 2, 3]);
        assert_eq!(page_list("9", 3), Vec::<usize>::new());
        let p = "Energy use of neural networks is grow-\ning fast across devices and the cloud, and the\ncost of training is high.\nModel Top-1 Acc. Params\nVGG-16 [38] 71.59 [29] 138.00\nNext paragraph starts here and goes on for a while.\n";
        let t = paragraphs(p);
        assert!(t.contains("growing fast") && !t.contains("grow-\n"), "{t}");
        assert!(t.contains("is high.\n\nModel Top-1"), "akhir paragraf: {t}");
        assert!(t.contains("\nVGG-16 [38] 71.59 [29] 138.00\n"), "baris tabel utuh: {t}");
        let doc = "## Page 9\n\nText.\nReferences\n[1] A. B, Title, J. 2020. doi:10.1145/3381831.\n[2] C. D, Other.\n";
        let r = references(doc).unwrap();
        assert!(r.starts_with("[1] A. B") && crate::sumber::dois(r) == vec!["10.1145/3381831"], "{r}");
        assert!(references("no refs here").is_none());
    }

    #[test]
    fn bagian_menurut_judul() {
        let t = "## Page 1\n1. Introduction\nIntro text.\n2. Related work: methods and gaps\nRW.\n3. Methodology\n3.1. Data\nData text.\n1. Solve for X: a list item\n3.2. Model\nModel text.\n4. Results\nNumbers.\n1.6. The results for the Erlang and uniform distributions are presented\nAcknowledgments\nThanks.\nReferences\n[1] A.\n";
        let hs: Vec<String> = headings(&t.lines().collect::<Vec<_>>()).into_iter().map(|h| h.2).collect();
        assert_eq!(hs, ["1. Introduction", "2. Related work: methods and gaps", "3. Methodology", "3.1. Data", "3.2. Model", "4. Results", "Acknowledgments", "References"]);
        let (title, part) = section(t, "methodology").unwrap();
        assert!(title == "3. Methodology" && part.contains("Data text.") && part.contains("Model text.") && !part.contains("Numbers."), "{part}");
        let (title, part) = section(t, "3.1").unwrap();
        assert!(title == "3.1. Data" && part.contains("Data text.") && !part.contains("Model text."), "{part}");
        assert!(section(t, "results").unwrap().1.contains("Numbers.") && !section(t, "results").unwrap().1.contains("Thanks."));
        assert!(section(t, "conclusion").unwrap_err().contains(&"3. Methodology".to_string()));
    }
}
