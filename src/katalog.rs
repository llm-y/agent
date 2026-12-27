//! Katalog skill llm-y (2026-12-13, usul pengguna: llmy memasang skill dan instruction sendiri): `skills.json` dari
//! `https://ll.my.id/skill` (`LLMY_SKILL_URL` untuk uji). `llmy skill daftar|cari|pasang|hapus`, `/skill` di chat, dan tawaran saat
//! permintaan cocok dengan skill yang belum terpasang (`suggest`, dipilih kode dari kata kunci deskripsi, bukan oleh model).
//!
//! Setiap berkas dicek sha256-nya terhadap katalog; skill ditulis ke folder sementara lalu di-rename, jadi unduhan yang gagal tidak
//! meninggalkan skill setengah jadi. Skill yang dibangkitkan dari `llm-y/instruction` punya `core` (mis. `manuscript-journal` ->
//! `manuscript-integrity`): core itu ditulis ke `AGENTS.md` proyek bila proyek belum punya `AGENTS.md`/`CLAUDE.md` dan muat di batas
//! instruksi llmy (8.000 byte, `rules.rs`); selain itu core dipasang sebagai skill.

use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

/// Jatah instruksi proyek yang pasti terbaca utuh untuk context berapa pun (`rules::MIN`).
const AGENTS_MAX: usize = crate::rules::MIN;
const FILE_MAX: u64 = 2 * 1024 * 1024;
const DAY: u64 = 86_400;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    pub title: String,
    pub description: String,
    /// (path relatif, sha256 hex).
    pub files: Vec<(String, String)>,
    /// Skill inti dari repo instruction yang dirujuk skill ini (bisa dirinya sendiri).
    pub core: Option<String>,
}

pub fn base() -> String {
    crate::provider::env("LLMY_SKILL_URL").unwrap_or_else(|| "https://ll.my.id/skill".into()).trim_end_matches('/').to_string()
}

fn cache() -> Option<PathBuf> {
    crate::sys::state_dir().map(|d| d.join("skill-katalog.json"))
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub fn parse(text: &str) -> Result<Vec<Entry>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("skills.json tidak sah: {e}"))?;
    let list = v["skills"].as_array().ok_or("skills.json tanpa daftar skills")?;
    let mut out = vec![];
    for s in list {
        let name = s["name"].as_str().unwrap_or("").to_string();
        if !crate::skills::valid_name(&name) {
            continue;
        }
        let files = s["files"]
            .as_array()
            .map(|f| f.iter().filter_map(|f| Some((f["path"].as_str()?.to_string(), f["sha256"].as_str()?.to_lowercase()))).collect())
            .unwrap_or_default();
        out.push(Entry {
            title: s["title"].as_str().unwrap_or(&name).to_string(),
            description: s["description"].as_str().unwrap_or("").to_string(),
            core: s["core"].as_str().filter(|c| crate::skills::valid_name(c)).map(str::to_string),
            files,
            name,
        });
    }
    if out.is_empty() {
        return Err("skills.json tidak memuat skill".into());
    }
    Ok(out)
}

/// Katalog dari internet (disimpan ke cache). Gagal -> cache lama bila ada.
pub fn fetch() -> Result<Vec<Entry>, String> {
    let r = crate::update::get(&format!("{}/skills.json", base()), FILE_MAX).and_then(|b| {
        let t = String::from_utf8(b).map_err(|_| "skills.json bukan UTF-8".to_string())?;
        let l = parse(&t)?;
        if let Some(c) = cache() {
            let _ = fs::create_dir_all(c.parent().unwrap_or(Path::new(".")));
            let _ = fs::write(&c, serde_json::json!({"at": now(), "base": base(), "json": t}).to_string());
        }
        Ok(l)
    });
    r.or_else(|e| cached().ok_or(e))
}

/// Katalog tersimpan (tanpa jaringan), hanya bila dari alamat katalog yang sama.
pub fn cached() -> Option<Vec<Entry>> {
    let v: Value = serde_json::from_str(&fs::read_to_string(cache()?).ok()?).ok()?;
    (v["base"].as_str() == Some(base().as_str())).then(|| parse(v["json"].as_str()?).ok())?
}

fn fresh() -> bool {
    cache()
        .and_then(|c| fs::read_to_string(c).ok())
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .is_some_and(|v| v["base"].as_str() == Some(base().as_str()) && v["at"].as_u64().is_some_and(|a| now().saturating_sub(a) < DAY))
}

/// Tawaran skill aktif: skill tidak dimatikan dan `LLMY_SKILL_OFFER` bukan `off`.
pub fn offer_on() -> bool {
    crate::skills::on() && crate::provider::env("LLMY_SKILL_OFFER").is_none_or(|v| v != "off")
}

/// Perbarui cache katalog di latar, paling sering sekali sehari (mode interaktif).
pub fn refresh_bg() {
    if offer_on() && !fresh() {
        std::thread::spawn(|| {
            let _ = fetch();
        });
    }
}

/// Kata kunci dari bagian "Kata kunci: a, b, c." di deskripsi.
fn keywords(desc: &str) -> Vec<String> {
    let Some(i) = desc.find("Kata kunci:") else { return vec![] };
    desc[i + 11..].split(',').map(|k| k.trim().trim_end_matches('.').trim().to_lowercase()).filter(|k| k.chars().count() >= 2).collect()
}

/// `needle` muncul di `hay` sebagai kata/frasa utuh (huruf kecil keduanya).
fn has_word(hay: &str, needle: &str) -> bool {
    let mut from = 0;
    while let Some(i) = hay[from..].find(needle) {
        let s = from + i;
        let e = s + needle.len();
        let before = hay[..s].chars().next_back().is_none_or(|c| !c.is_alphanumeric());
        let after = hay[e..].chars().next().is_none_or(|c| !c.is_alphanumeric());
        if before && after {
            return true;
        }
        from = s + hay[s..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

/// Skill katalog yang cocok dengan permintaan dan belum terpasang: nama skill disebut, atau kata kunci deskripsinya
/// (frasa = 2, satu kata = 1) berjumlah >= 2. Kata kunci satu kata saja ("python", "ssh") tidak cukup: terlalu sering muncul.
pub fn suggest<'a>(cat: &'a [Entry], request: &str, installed: &[String]) -> Option<(&'a Entry, Vec<String>)> {
    let req = request.to_lowercase();
    let open = cat.iter().filter(|e| !installed.contains(&e.name));
    if let Some(e) = open.clone().find(|e| has_word(&req, &e.name)) {
        return Some((e, vec![e.name.clone()]));
    }
    let mut best: Option<(&Entry, Vec<String>, usize)> = None;
    for e in open {
        let hits: Vec<String> = keywords(&e.description).into_iter().filter(|k| has_word(&req, k)).collect();
        let score: usize = hits.iter().map(|k| if k.contains(' ') { 2 } else { 1 }).sum();
        if score >= 2 && best.as_ref().is_none_or(|b| score > b.2) {
            best = Some((e, hits, score));
        }
    }
    best.map(|(e, h, _)| (e, h))
}

/// Folder tujuan: `.agents/skills` di akar proyek, atau di home (`global`).
pub fn dest(cwd: &Path, global: bool) -> Result<PathBuf, String> {
    if global {
        return crate::sys::home().map(|h| h.join(".agents/skills")).ok_or_else(|| "folder home tidak ditemukan".into());
    }
    Ok(crate::rules::top(cwd).join(".agents/skills"))
}

fn safe_path(p: &str) -> bool {
    let path = Path::new(p);
    !p.is_empty()
        && !p.contains('\\')
        && path.components().all(|c| matches!(c, std::path::Component::Normal(_)))
}

/// Argumen `pasang` yang menunjuk berkas/folder lokal, bukan nama skill di katalog (nama katalog hanya a-z0-9-).
pub fn looks_local(s: &str) -> bool {
    s.contains('/') || s.contains('\\') || s.ends_with(".zip") || s.ends_with(".tar.gz") || s.ends_with(".tgz") || Path::new(s).exists()
}

/// Ekstrak arsip ke `tmp` dengan alat sistem (tar untuk .tar.gz, unzip/tar untuk .zip). Impor hanya arsip tepercaya milik sendiri.
fn extract_to(archive: &Path, tmp: &Path) -> Result<(), String> {
    use std::process::Command;
    let low = archive.file_name().map(|f| f.to_string_lossy().to_lowercase()).unwrap_or_default();
    let a = archive.to_string_lossy().to_string();
    let t = tmp.to_string_lossy().to_string();
    let run = |cmd: &str, args: &[&str]| Command::new(cmd).args(args).status().map(|s| s.success()).unwrap_or(false);
    if low.ends_with(".tar.gz") || low.ends_with(".tgz") {
        return run("tar", &["-xzf", &a, "-C", &t]).then_some(()).ok_or_else(|| format!("gagal mengekstrak {a} dengan tar"));
    }
    if low.ends_with(".zip") {
        if run("unzip", &["-q", "-o", &a, "-d", &t]) || run("tar", &["-xf", &a, "-C", &t]) {
            return Ok(());
        }
        return Err("gagal mengekstrak zip: pasang 'unzip', atau ekstrak sendiri lalu pasang foldernya".into());
    }
    Err(format!("format arsip tidak didukung: {low} (pakai folder, .zip, atau .tar.gz)"))
}

/// Folder yang memuat SKILL.md: `dir` sendiri, atau satu subfolder di dalamnya.
fn find_skill_root(dir: &Path) -> Option<PathBuf> {
    if dir.join("SKILL.md").is_file() {
        return Some(dir.to_path_buf());
    }
    let mut cands: Vec<PathBuf> =
        fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.join("SKILL.md").is_file()).collect();
    cands.sort();
    cands.into_iter().next()
}

/// Salin pohon `src` ke `dst` (berkas dan folder biasa; symlink dilewati, tanpa `..`). Skrip di `scripts/` dibuat dapat dijalankan.
fn copy_tree(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("{}: {e}", dst.display()))?;
    for e in fs::read_dir(src).map_err(|e| format!("{}: {e}", src.display()))? {
        let e = e.map_err(|x| x.to_string())?;
        let ft = e.file_type().map_err(|x| x.to_string())?;
        if ft.is_symlink() {
            continue;
        }
        let (from, to) = (e.path(), dst.join(e.file_name()));
        if ft.is_dir() {
            copy_tree(&from, &to)?;
        } else if ft.is_file() {
            fs::copy(&from, &to).map_err(|x| format!("{}: {x}", to.display()))?;
            #[cfg(unix)]
            if from.parent().and_then(|p| p.file_name()).is_some_and(|n| n == "scripts") {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&to, fs::Permissions::from_mode(0o755));
            }
        }
    }
    Ok(())
}

/// Impor skill dari folder lokal atau arsip (.zip/.tar.gz/.tgz) ke `.agents/skills`, tanpa katalog (untuk skill privat).
/// Nama folder tujuan diambil dari frontmatter `name`. Kembalikan baris hasil.
pub fn import_local(src: &Path, cwd: &Path, global: bool) -> Result<String, String> {
    let dir = dest(cwd, global)?;
    let tmp = std::env::temp_dir().join(format!("llmy-skill-imp-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let (root, cleanup) = if src.is_dir() {
        (src.to_path_buf(), false)
    } else if src.is_file() {
        fs::create_dir_all(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
        extract_to(src, &tmp)?;
        (find_skill_root(&tmp).ok_or("arsip tidak berisi folder dengan SKILL.md")?, true)
    } else {
        return Err(format!("{} bukan folder atau berkas", src.display()));
    };
    let r = (|| {
        let text = fs::read_to_string(root.join("SKILL.md")).map_err(|_| format!("{} tidak memuat SKILL.md", root.display()))?;
        let (name, desc) = crate::skills::meta(&text).ok_or("SKILL.md tanpa frontmatter name/description yang sah")?;
        if !crate::skills::valid_name(&name) {
            return Err(format!("nama skill \"{name}\" tidak sah (hanya huruf kecil, angka, dan -)"));
        }
        if desc.trim().is_empty() {
            return Err("frontmatter description kosong".into());
        }
        fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let part = dir.join(format!(".{name}.part-{}", std::process::id()));
        let _ = fs::remove_dir_all(&part);
        if let Err(e) = copy_tree(&root, &part) {
            let _ = fs::remove_dir_all(&part);
            return Err(e);
        }
        let to = dir.join(&name);
        let kept = swap(&part, &to)?;
        Ok(format!("Terpasang: {name} ({}){kept}", to.display()))
    })();
    if cleanup {
        let _ = fs::remove_dir_all(&tmp);
    }
    r
}

/// Unduh semua berkas satu skill ke `dir/<nama>`, dicek sha256; yang lama diganti utuh hanya bila semua berhasil.
fn fetch_skill(e: &Entry, dir: &Path) -> Result<(PathBuf, &'static str), String> {
    if e.files.is_empty() || !e.files.iter().any(|(p, _)| p == "SKILL.md") {
        return Err(format!("{}: katalog tanpa SKILL.md", e.name));
    }
    fs::create_dir_all(dir).map_err(|x| format!("{}: {x}", dir.display()))?;
    let tmp = dir.join(format!(".{}.part-{}", e.name, std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let r = (|| {
        for (p, sum) in &e.files {
            if !safe_path(p) {
                return Err(format!("{}: path {p} tidak sah", e.name));
            }
            let b = crate::update::get(&format!("{}/skills/{}/{p}", base(), e.name), FILE_MAX).map_err(|x| format!("{}/{p}: {x}", e.name))?;
            if crate::update::hex(&crate::update::sha256(&b)) != *sum {
                return Err(format!("checksum {}/{p} tidak cocok; tidak dipasang", e.name));
            }
            let f = tmp.join(p);
            fs::create_dir_all(f.parent().unwrap_or(&tmp)).map_err(|x| x.to_string())?;
            fs::write(&f, &b).map_err(|x| format!("{}: {x}", f.display()))?;
            #[cfg(unix)]
            if p.starts_with("scripts/") {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&f, fs::Permissions::from_mode(0o755));
            }
        }
        Ok(())
    })();
    if let Err(x) = r {
        let _ = fs::remove_dir_all(&tmp);
        return Err(x);
    }
    let to = dir.join(&e.name);
    let kept = swap(&tmp, &to)?;
    Ok((to, kept))
}

/// Folder skill baru menggantikan yang lama. Isi yang sudah disesuaikan llmy (`belajar.rs`) disimpan dulu ke riwayat; hasil:
/// keterangan untuk layar.
fn swap(part: &Path, to: &Path) -> Result<&'static str, String> {
    let kept = crate::belajar::before_reinstall(to);
    if crate::belajar::locked(to) {
        let _ = crate::belajar::lock(part);
    }
    let _ = fs::remove_dir_all(to);
    fs::rename(part, to).map_err(|x| {
        let _ = fs::remove_dir_all(part);
        format!("{}: {x}", to.display())
    })?;
    Ok(if kept { "; versi yang disesuaikan llmy disimpan, kembalikan: llmy skill kembalikan <nama>" } else { "" })
}

/// Isi `SKILL.md` core untuk `AGENTS.md`: tanpa frontmatter dan tanpa catatan "dibangkitkan dari" di depannya.
fn core_text(skill_md: &str) -> String {
    let body = skill_md.strip_prefix("---").and_then(|r| r.find("\n---").map(|i| &r[i + 4..])).unwrap_or(skill_md);
    let body = body.trim_start();
    let body = match body.strip_prefix("> Skill ini dibangkitkan") {
        Some(_) => body.split_once("\n\n").map_or(body, |x| x.1),
        None => body,
    };
    body.trim().to_string() + "\n"
}

#[derive(Debug)]
/// Hasil pemasangan, baris demi baris untuk layar.
pub struct Done {
    pub lines: Vec<String>,
    /// `AGENTS.md` yang baru ditulis.
    pub agents: Option<PathBuf>,
}

/// Pasang skill bernama `names` (beserta core-nya). `agents`: core boleh ditulis ke `AGENTS.md` proyek.
pub fn install(cat: &[Entry], names: &[String], cwd: &Path, global: bool, agents: bool) -> Result<Done, String> {
    let dir = dest(cwd, global)?;
    let mut want: Vec<&Entry> = vec![];
    for n in names {
        let e = cat.iter().find(|e| &e.name == n).ok_or_else(|| {
            let near: Vec<&str> = cat.iter().filter(|e| e.name.contains(n.as_str()) || n.contains(e.name.as_str())).map(|e| e.name.as_str()).collect();
            if near.is_empty() { format!("skill {n} tidak ada di katalog (llmy skill daftar)") } else { format!("skill {n} tidak ada; maksudnya {}?", near.join(", ")) }
        })?;
        if !want.contains(&e) {
            want.push(e);
        }
    }
    let mut done = Done { lines: vec![], agents: None };
    let top = crate::rules::top(cwd).to_path_buf();
    let has_rules = ["AGENTS.md", "CLAUDE.md"].iter().any(|f| top.join(f).symlink_metadata().is_ok());
    let mut cores: Vec<&Entry> = vec![];
    for e in &want {
        if let Some(c) = e.core.as_deref().filter(|c| *c != e.name && !names.iter().any(|n| n == c))
            && let Some(ce) = cat.iter().find(|x| x.name == c)
            && !cores.contains(&ce)
        {
            cores.push(ce);
        }
    }
    for e in &want {
        let (p, kept) = fetch_skill(e, &dir)?;
        done.lines.push(format!("Terpasang: {} ({}){kept}", e.name, p.display()));
    }
    for c in cores {
        // Core ke AGENTS.md: proyek belum punya instruksi dan isinya muat dibaca utuh.
        if agents && !global && !has_rules && done.agents.is_none() {
            let tmp = std::env::temp_dir().join(format!("llmy-core-{}", std::process::id()));
            let _ = fs::remove_dir_all(&tmp);
            let (p, _) = fetch_skill(c, &tmp)?;
            let text = core_text(&fs::read_to_string(p.join("SKILL.md")).unwrap_or_default());
            let _ = fs::remove_dir_all(&tmp);
            if text.len() <= AGENTS_MAX {
                let f = top.join("AGENTS.md");
                fs::write(&f, &text).map_err(|x| format!("{}: {x}", f.display()))?;
                done.lines.push(format!("Instruksi inti ({}) ditulis ke {}", c.name, f.display()));
                done.agents = Some(f);
                continue;
            }
            done.lines.push(format!("Instruksi inti {} {} byte, melebihi batas AGENTS.md {AGENTS_MAX} byte: dipasang sebagai skill", c.name, text.len()));
        } else if agents && !global && has_rules
            && fs::read_to_string(top.join("AGENTS.md")).or_else(|_| fs::read_to_string(top.join("CLAUDE.md"))).is_ok_and(|t| holds_core(&t, c))
        {
            done.lines.push(format!("Instruksi inti {} sudah ada di instruksi proyek", c.name));
            continue;
        }
        let (p, kept) = fetch_skill(c, &dir)?;
        done.lines.push(format!("Terpasang: {} ({}, instruksi inti yang dirujuk){kept}", c.name, p.display()));
    }
    Ok(done)
}

/// Instruksi proyek sudah memuat core ini: judul pertamanya ada di sana.
fn holds_core(rules: &str, c: &Entry) -> bool {
    !c.title.is_empty() && c.title != c.name && rules.lines().any(|l| l.trim_start_matches('#').trim() == c.title)
}

/// Hapus skill yang dipasang (folder berisi SKILL.md). `AGENTS.md` tidak disentuh.
pub fn remove(name: &str, cwd: &Path, global: bool) -> Result<PathBuf, String> {
    if !crate::skills::valid_name(name) {
        return Err(format!("nama skill {name} tidak sah"));
    }
    let d = dest(cwd, global)?.join(name);
    if !d.join("SKILL.md").is_file() {
        return Err(format!("{} tidak ada", d.display()));
    }
    fs::remove_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    Ok(d)
}

/// Pencarian sederhana: semua kata ada di nama, judul, atau deskripsi.
pub fn search<'a>(cat: &'a [Entry], q: &str) -> Vec<&'a Entry> {
    let words: Vec<String> = q.split_whitespace().map(str::to_lowercase).collect();
    cat.iter()
        .filter(|e| {
            let t = format!("{} {} {}", e.name, e.title, e.description).to_lowercase();
            words.iter().all(|w| t.contains(w.as_str()))
        })
        .collect()
}

/// Deskripsi tanpa bagian "Kata kunci", dipotong.
pub fn short(e: &Entry, n: usize) -> String {
    let d = e.description.split("Kata kunci:").next().unwrap_or("").trim();
    let mut s: String = d.chars().take(n).collect();
    if d.chars().count() > n {
        s.push('…');
    }
    s
}

const HELP: &str = "Pakai: llmy skill [daftar|cari <kata>|pasang <nama>|<folder>|<arsip>... [-g] [--tanpa-agents]|hapus <nama> [-g]]
  daftar    katalog https://ll.my.id/skill dan skill yang terpasang
  cari      skill yang nama/deskripsinya memuat semua kata
  pasang    nama dari katalog, ATAU skill privat dari folder lokal / arsip .zip / .tar.gz (impor tanpa katalog).
            Ke .agents/skills di akar proyek (-g: ~/.agents/skills, semua proyek). Skill dari llm-y/instruction
            juga memasang instruksi intinya: ke AGENTS.md bila proyek belum punya AGENTS.md/CLAUDE.md, selain itu sebagai skill
  hapus     buang folder skill (AGENTS.md tidak disentuh)
Skill yang dibuat dan diperbaiki llmy sendiri:
  buatan              daftar skill buatan llmy dan skill terpasang yang disesuaikannya
  belajar on|auto|off tanya dulu (bawaan), simpan tanpa tanya, atau mati
  kembalikan <nama>   versi sebelum perbaikan terakhir
  kunci|buka <nama>   llmy tidak boleh / boleh mengubah skill itu";

pub fn cli(args: &[String]) -> i32 {
    let global = args.iter().any(|a| a == "-g" || a == "--global");
    let agents = !args.iter().any(|a| a == "--tanpa-agents" || a == "--no-agents");
    let rest: Vec<&String> = args.iter().filter(|a| !a.starts_with('-')).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{HELP}");
        return 0;
    }
    let cwd = std::env::current_dir().and_then(fs::canonicalize).unwrap_or_else(|_| PathBuf::from("."));
    let sub = rest.first().map(|s| s.as_str()).unwrap_or("daftar");
    let names: Vec<String> = rest.iter().skip(1).map(|s| s.to_string()).collect();
    let need_cat = || match fetch() {
        Ok(c) => Some(c),
        Err(e) => {
            eprintln!("llmy skill: katalog {} tidak terbaca: {e}", base());
            None
        }
    };
    let own: Vec<String> = rest.iter().map(|s| s.to_string()).collect();
    if let Some(r) = crate::belajar::command(&own, &cwd) {
        return match r {
            Ok(s) => {
                println!("{s}");
                0
            }
            Err(e) => {
                eprintln!("llmy skill: {e}");
                1
            }
        };
    }
    match sub {
        "daftar" | "list" | "ls" => {
            crate::skills::init(&cwd);
            let inst = crate::skills::list();
            // Katalog tak terjangkau (jaringan tertutup, hanya skill privat; pengguna 2026-12-22): yang terpasang tetap tampil.
            let cat = need_cat().unwrap_or_default();
            if !cat.is_empty() {
                println!("Katalog {} ({} skill); ✓ = terpasang:", base(), cat.len());
                for e in &cat {
                    let mark = if inst.iter().any(|s| s.name == e.name) { "✓" } else { " " };
                    println!("{mark} {:<22} {}", e.name, short(e, 90));
                }
            }
            let other: Vec<_> = inst.iter().filter(|s| !cat.iter().any(|e| e.name == s.name)).collect();
            if !other.is_empty() {
                println!("{}", if cat.is_empty() { "Skill terpasang:" } else { "\nTerpasang, di luar katalog:" });
                for s in other {
                    println!("  {:<22} {}", s.name, s.dir.display());
                }
            } else if cat.is_empty() {
                println!("Belum ada skill terpasang.");
            }
            println!("\nPasang: llmy skill pasang <nama>|<folder>|<arsip.zip>   (di chat: /skill)");
            if cat.is_empty() && inst.is_empty() { 1 } else { 0 }
        }
        "cari" | "search" => {
            let Some(cat) = need_cat() else { return 1 };
            let hits = search(&cat, &names.join(" "));
            if hits.is_empty() {
                println!("Tidak ada skill yang cocok dengan \"{}\".", names.join(" "));
                return 1;
            }
            for e in hits {
                println!("{:<22} {}", e.name, short(e, 100));
            }
            0
        }
        "pasang" | "install" | "add" => {
            if names.is_empty() {
                eprintln!("{HELP}");
                return 2;
            }
            // Path lokal (.zip/.tar.gz/folder) diimpor langsung; nama biasa diambil dari katalog.
            let (locals, cat_names): (Vec<String>, Vec<String>) = names.iter().cloned().partition(|n| looks_local(n));
            let mut lines: Vec<String> = vec![];
            let mut err: Option<String> = None;
            for l in &locals {
                match import_local(Path::new(l), &cwd, global) {
                    Ok(line) => lines.push(line),
                    Err(e) => {
                        err = Some(e);
                        break;
                    }
                }
            }
            if err.is_none() && !cat_names.is_empty() {
                let Some(cat) = need_cat() else { return 1 };
                match install(&cat, &cat_names, &cwd, global, agents) {
                    Ok(d) => lines.extend(d.lines),
                    Err(e) => err = Some(e),
                }
            }
            for l in &lines {
                println!("{l}");
            }
            match err {
                None => {
                    println!("Berlaku di llmy berikutnya, atau di pesan berikutnya bila llmy sedang terbuka.");
                    0
                }
                Some(e) => {
                    eprintln!("llmy skill: {e}");
                    1
                }
            }
        }
        "hapus" | "remove" | "rm" => {
            if names.is_empty() {
                eprintln!("{HELP}");
                return 2;
            }
            let mut rc = 0;
            for n in &names {
                match remove(n, &cwd, global) {
                    Ok(p) => println!("Dihapus: {}", p.display()),
                    Err(e) => {
                        eprintln!("llmy skill: {e}");
                        rc = 1;
                    }
                }
            }
            rc
        }
        _ => {
            eprintln!("{HELP}");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    fn entry(name: &str, desc: &str, core: Option<&str>) -> Entry {
        Entry { name: name.into(), title: name.into(), description: desc.into(), files: vec![], core: core.map(str::to_string) }
    }

    #[test]
    fn saran_skill_dari_kata_kunci() {
        let cat = vec![
            entry("manuscript-journal", "Journal article rules. Kata kunci: artikel jurnal, paper, IMRaD, jurnal bereputasi, Scopus.", Some("manuscript-integrity")),
            entry("python-uv", "Python with uv. Kata kunci: python, uv, venv, pip install gagal.", None),
            entry("scientific-figures", "Figures. Kata kunci: gambar, grafik, figure, tabel, matplotlib.", None),
        ];
        let none: Vec<String> = vec![];
        // Satu kata kunci saja tidak cukup.
        assert!(suggest(&cat, "jalankan script python ini", &none).is_none());
        assert!(suggest(&cat, "baca paper ini", &none).is_none());
        // Frasa (2) cukup; dua kata (1 + 1) cukup.
        let (e, hits) = suggest(&cat, "Tolong perbaiki Artikel Jurnal saya", &none).unwrap();
        assert_eq!((e.name.as_str(), hits), ("manuscript-journal", vec!["artikel jurnal".to_string()]));
        assert_eq!(suggest(&cat, "buat grafik pakai matplotlib", &none).unwrap().0.name, "scientific-figures");
        // Kata utuh: "uv" tidak cocok di "uvicorn", "paper" tidak di "newspaper".
        assert!(suggest(&cat, "jalankan uvicorn dan python", &none).is_none());
        assert!(suggest(&cat, "newspaper untuk scopus", &none).is_none());
        // Nama skill disebut langsung.
        assert_eq!(suggest(&cat, "pasang skill python-uv dong", &none).unwrap().0.name, "python-uv");
        // Yang sudah terpasang tidak ditawarkan.
        assert!(suggest(&cat, "artikel jurnal scopus", &["manuscript-journal".to_string()]).is_none());
        assert!(has_word("é paper é", "paper") && !has_word("papers", "paper"));
    }

    #[test]
    fn katalog_dibaca_dan_path_dijaga() {
        let j = r#"{"skills":[{"name":"a-b","title":"T","description":"D","core":"a-b","files":[{"path":"SKILL.md","sha256":"AB"}]},
                   {"name":"Salah","description":"x","files":[]}]}"#;
        let l = parse(j).unwrap();
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].files, vec![("SKILL.md".to_string(), "ab".to_string())]);
        assert_eq!(l[0].core.as_deref(), Some("a-b"));
        assert!(parse(r#"{"skills":[]}"#).is_err());
        for p in ["../x", "/etc/passwd", "a/../../x", "", "a\\..\\x", "./a"] {
            assert!(!safe_path(p), "{p}");
        }
        assert!(safe_path("scripts/cek.py") && safe_path("SKILL.md"));
        assert_eq!(core_text("---\nname: x\n---\n\n> Skill ini dibangkitkan dari ... sini.\n\n# Judul\n\nIsi\n"), "# Judul\n\nIsi\n");
        assert_eq!(core_text("---\nname: x\n---\n# Judul\n"), "# Judul\n");
    }

    /// Server HTTP tiruan: path -> isi.
    fn server(files: Vec<(String, Vec<u8>)>) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { continue };
                let mut buf = vec![0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = req.split_whitespace().nth(1).unwrap_or("").to_string();
                match files.iter().find(|(p, _)| *p == path) {
                    Some((_, b)) => {
                        let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", b.len());
                        let _ = s.write_all(b);
                    }
                    None => {
                        let _ = write!(s, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    }
                }
            }
        });
        format!("http://{addr}")
    }

    #[test]
    fn pasang_skill_dan_core_ke_agents() {
        let sum = |b: &[u8]| crate::update::hex(&crate::update::sha256(b));
        let core_md = b"---\nname: inti\ndescription: inti\n---\n\n> Skill ini dibangkitkan dari sana.\n\n# Instruction: Inti\n\nAturan inti.\n".to_vec();
        let over_md = b"---\nname: lapis\ndescription: lapis\n---\n\n# Lapis\n".to_vec();
        let script = b"print(1)\n".to_vec();
        let big = format!("---\nname: besar\ndescription: b\n---\n\n# Instruction: Besar\n\n{}\n", "x".repeat(9000)).into_bytes();
        let over2 = b"---\nname: lapis-besar\ndescription: l\n---\n\n# L\n".to_vec();
        let cat = vec![
            Entry { name: "inti".into(), title: "Instruction: Inti".into(), description: "".into(), files: vec![("SKILL.md".into(), sum(&core_md))], core: Some("inti".into()) },
            Entry { name: "lapis".into(), title: "Lapis".into(), description: "".into(),
                    files: vec![("SKILL.md".into(), sum(&over_md)), ("scripts/a.py".into(), sum(&script))], core: Some("inti".into()) },
            // Berkas pertama sah, kedua rusak: folder sementara sudah terisi saat gagal.
            Entry { name: "rusak".into(), title: "R".into(), description: "".into(),
                    files: vec![("SKILL.md".into(), sum(&over_md)), ("scripts/b.py".into(), "00".into())], core: None },
            Entry { name: "besar".into(), title: "Instruction: Besar".into(), description: "".into(), files: vec![("SKILL.md".into(), sum(&big))], core: Some("besar".into()) },
            Entry { name: "lapis-besar".into(), title: "L".into(), description: "".into(), files: vec![("SKILL.md".into(), sum(&over2))], core: Some("besar".into()) },
        ];
        let url = server(vec![
            ("/skills/inti/SKILL.md".into(), core_md.clone()),
            ("/skills/lapis/SKILL.md".into(), over_md.clone()),
            ("/skills/lapis/scripts/a.py".into(), script.clone()),
            ("/skills/rusak/SKILL.md".into(), over_md.clone()),
            ("/skills/rusak/scripts/b.py".into(), b"isi lain".to_vec()),
            ("/skills/besar/SKILL.md".into(), big.clone()),
            ("/skills/lapis-besar/SKILL.md".into(), over2.clone()),
        ]);
        // SAFETY: hanya uji ini yang membaca LLMY_SKILL_URL.
        unsafe { std::env::set_var("LLMY_SKILL_URL", &url) };
        let t = std::env::temp_dir().join(format!("llmy-katalog-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        let p = t.join("p");
        fs::create_dir_all(p.join(".git")).unwrap();
        let n = |s: &str| vec![s.to_string()];
        // Proyek tanpa AGENTS.md: overlay jadi skill, core ke AGENTS.md (tanpa frontmatter dan catatan), core tidak jadi skill.
        let d = install(&cat, &n("lapis"), &p, false, true).unwrap();
        assert!(p.join(".agents/skills/lapis/SKILL.md").is_file() && p.join(".agents/skills/lapis/scripts/a.py").is_file());
        assert_eq!(fs::read_to_string(p.join("AGENTS.md")).unwrap(), "# Instruction: Inti\n\nAturan inti.\n");
        assert_eq!(d.agents, Some(p.join("AGENTS.md")));
        assert!(!p.join(".agents/skills/inti").exists());
        // Dipasang lagi: AGENTS.md sudah memuat core -> tidak ditulis ulang, core tidak dipasang sebagai skill.
        let d = install(&cat, &n("lapis"), &p, false, true).unwrap();
        assert!(d.agents.is_none() && d.lines.iter().any(|l| l.contains("sudah ada")), "{:?}", d.lines);
        assert!(!p.join(".agents/skills/inti").exists());
        // AGENTS.md lain (milik pengguna): tidak disentuh, core jadi skill.
        fs::write(p.join("AGENTS.md"), "aturan saya\n").unwrap();
        install(&cat, &n("lapis"), &p, false, true).unwrap();
        assert_eq!(fs::read_to_string(p.join("AGENTS.md")).unwrap(), "aturan saya\n");
        assert!(p.join(".agents/skills/inti/SKILL.md").is_file());
        // Core terlalu besar untuk AGENTS.md -> skill.
        let q = t.join("q");
        fs::create_dir_all(q.join(".git")).unwrap();
        let d = install(&cat, &n("lapis-besar"), &q, false, true).unwrap();
        assert!(!q.join("AGENTS.md").exists() && q.join(".agents/skills/besar/SKILL.md").is_file(), "{:?}", d.lines);
        // --tanpa-agents: core jadi skill.
        let r = t.join("r");
        fs::create_dir_all(r.join(".git")).unwrap();
        install(&cat, &n("lapis"), &r, false, false).unwrap();
        assert!(!r.join("AGENTS.md").exists() && r.join(".agents/skills/inti/SKILL.md").is_file());
        // Checksum salah: gagal, versi lama tetap, tanpa sisa folder sementara.
        fs::create_dir_all(r.join(".agents/skills/rusak")).unwrap();
        fs::write(r.join(".agents/skills/rusak/SKILL.md"), "lama").unwrap();
        assert!(install(&cat, &n("rusak"), &r, false, true).unwrap_err().contains("checksum"));
        assert_eq!(fs::read_to_string(r.join(".agents/skills/rusak/SKILL.md")).unwrap(), "lama");
        assert_eq!(fs::read_dir(r.join(".agents/skills")).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with('.')).count(), 0);
        // Nama tidak ada: saran.
        assert!(install(&cat, &n("lapi"), &r, false, true).unwrap_err().contains("lapis"));
        // Hapus.
        remove("lapis", &r, false).unwrap();
        assert!(!r.join(".agents/skills/lapis").exists() && remove("lapis", &r, false).is_err() && remove("../x", &r, false).is_err());
        let _ = fs::remove_dir_all(&t);
    }

    #[test]
    fn impor_skill_lokal() {
        let t = std::env::temp_dir().join(format!("llmy-imp-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        let p = t.join("proj");
        fs::create_dir_all(p.join(".git")).unwrap();
        // Folder skill privat; nama folder sengaja beda dari frontmatter -> dipasang menurut frontmatter.
        let src = t.join("sumber");
        fs::create_dir_all(src.join("references")).unwrap();
        fs::create_dir_all(src.join("scripts")).unwrap();
        fs::write(src.join("SKILL.md"), "---\nname: rahasia-kami\ndescription: skill privat perusahaan\n---\n\n# Rahasia\n\nisi.\n").unwrap();
        fs::write(src.join("references/x.md"), "detail").unwrap();
        fs::write(src.join("scripts/a.sh"), "#!/bin/sh\necho hi\n").unwrap();

        // Impor folder.
        let line = import_local(&src, &p, false).unwrap();
        assert!(line.contains("rahasia-kami"), "{line}");
        assert!(p.join(".agents/skills/rahasia-kami/SKILL.md").is_file());
        assert_eq!(fs::read_to_string(p.join(".agents/skills/rahasia-kami/references/x.md")).unwrap(), "detail");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(p.join(".agents/skills/rahasia-kami/scripts/a.sh")).unwrap().permissions().mode() & 0o111, 0o111);
        }

        // Arsip .tar.gz (dibuat dengan tar sistem).
        let tgz = t.join("s.tar.gz");
        if std::process::Command::new("tar")
            .args(["-czf", &tgz.to_string_lossy(), "-C", &t.to_string_lossy(), "sumber"])
            .status().map(|s| s.success()).unwrap_or(false)
        {
            let p2 = t.join("proj2");
            fs::create_dir_all(p2.join(".git")).unwrap();
            import_local(&tgz, &p2, false).unwrap();
            assert!(p2.join(".agents/skills/rahasia-kami/SKILL.md").is_file());
        }

        // Arsip .zip bila 'zip' ada.
        let zipf = t.join("s.zip");
        if std::process::Command::new("zip").args(["-qr", &zipf.to_string_lossy(), "sumber"]).current_dir(&t)
            .status().map(|s| s.success()).unwrap_or(false)
        {
            let p3 = t.join("proj3");
            fs::create_dir_all(p3.join(".git")).unwrap();
            import_local(&zipf, &p3, false).unwrap();
            assert!(p3.join(".agents/skills/rahasia-kami/SKILL.md").is_file());
        }

        // Folder tanpa SKILL.md -> galat.
        let bad = t.join("kosong");
        fs::create_dir_all(&bad).unwrap();
        assert!(import_local(&bad, &p, false).is_err());

        // Nama frontmatter tidak sah -> galat, tanpa memasang.
        let badn = t.join("badn");
        fs::create_dir_all(&badn).unwrap();
        fs::write(badn.join("SKILL.md"), "---\nname: Rahasia_KU\ndescription: x\n---\n").unwrap();
        assert!(import_local(&badn, &p, false).unwrap_err().contains("tidak sah"));

        // Deteksi path lokal vs nama katalog.
        assert!(looks_local("./a.zip") && looks_local("x/y") && looks_local("s.tar.gz"));
        assert!(!looks_local("web-pentest"));

        let _ = fs::remove_dir_all(&t);
    }
}
