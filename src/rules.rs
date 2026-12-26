//! Instruksi proyek: AGENTS.md (atau CLAUDE.md) dari akar git sampai folder kerja,
//! plus ~/.config/llmy/AGENTS.md. Dibatasi menurut context model: model kecil tidak kehabisan context, model besar membaca
//! instruksi utuh (laporan pengguna 2026-12-16: CLAUDE.md bot chat dipotong di 8.000 karakter padahal modelnya Nemotron 128K).

use crate::{memory, sys};
use std::fs;
use std::path::{Path, PathBuf};

/// Jatah paling kecil, untuk context berapa pun (juga batas core AGENTS.md yang dipasang `katalog`).
pub const MIN: usize = 8_000;
const MAX: usize = 64_000;

/// Jatah byte instruksi: seperdelapan context (perkiraan 3 byte per token), antara `MIN` dan `MAX`.
/// Ollama 32K -> 12.288 byte, OpenAI-kompatibel 128K -> 48.000, Claude/Gemini 200K -> 64.000.
pub fn budget(ctx: u64) -> usize {
    (ctx.saturating_mul(3) / 8).clamp(MIN as u64, MAX as u64) as usize
}

pub struct Rules {
    pub text: String,
    pub files: Vec<String>,
    pub truncated: bool,
}

pub fn global() -> Option<PathBuf> {
    sys::config_dir().map(|p| p.join("AGENTS.md"))
}

/// Akar proyek: folder git terdekat, atau folder kerja.
pub fn top(cwd: &Path) -> &Path {
    cwd.ancestors().find(|d| d.join(".git").exists()).unwrap_or(cwd)
}

/// Pilihan instruksi (`--rules`, `--no-rules`, `LLMY_RULES`; laporan pengguna 2026-12-16: CLAUDE.md untuk sesi developer interaktif
/// bertentangan dengan tugas job cron `-p`).
#[derive(Clone, Debug, PartialEq)]
pub enum Pick {
    /// AGENTS.md/CLAUDE.md dari akar git sampai folder kerja + global.
    Auto,
    /// Tanpa instruksi proyek.
    Off,
    /// Hanya berkas ini (@import di dalamnya relatif terhadap folder berkas itu).
    File(PathBuf),
}

static PICK: std::sync::OnceLock<Pick> = std::sync::OnceLock::new();
/// `--no-import` / `LLMY_RULES=noimport`: @import tidak diikuti (berlaku untuk `Auto` dan `File`).
static NO_IMPORT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Dari `--rules`/`LLMY_RULES`: kata kunci `off`, `noimport`, `on`, atau path berkas (relatif terhadap folder kerja; harus ada).
/// Berkas yang namanya sama dengan kata kunci ditulis dengan `./` (`--rules ./off`).
pub fn set(v: &str) -> Result<(), String> {
    let p = match v.trim() {
        "" | "on" | "auto" => Pick::Auto,
        "off" | "none" => Pick::Off,
        "noimport" => {
            no_import();
            Pick::Auto
        }
        f => {
            let path = std::env::current_dir().map(|d| d.join(f)).unwrap_or_else(|_| PathBuf::from(f));
            if !path.is_file() {
                return Err(format!("--rules: berkas {f} tidak ada (kata kunci: off, noimport; berkas bernama sama: ./{f})"));
            }
            Pick::File(fs::canonicalize(&path).unwrap_or(path))
        }
    };
    let _ = PICK.set(p);
    Ok(())
}

/// `--no-import`.
pub fn no_import() {
    NO_IMPORT.store(true, std::sync::atomic::Ordering::Relaxed);
}

fn pick() -> Pick {
    PICK.get().cloned().unwrap_or(Pick::Auto)
}

fn imports_on() -> bool {
    !NO_IMPORT.load(std::sync::atomic::Ordering::Relaxed)
}

/// `ctx`: context model dalam token (`Provider::ctx`).
pub fn load(cwd: &Path, ctx: u64) -> Rules {
    match pick() {
        Pick::Off => Rules { text: String::new(), files: vec![], truncated: false },
        Pick::File(f) => {
            let base = f.parent().map(Path::to_path_buf).unwrap_or_default();
            let found = fs::read_to_string(&f).map(|s| vec![(f.clone(), s)]).unwrap_or_default();
            finish(found, &base, budget(ctx), imports_on())
        }
        Pick::Auto => load_from(cwd, global(), budget(ctx), imports_on()),
    }
}

fn load_from(cwd: &Path, global: Option<PathBuf>, max: usize, imports: bool) -> Rules {
    let top = top(cwd);
    let mut dirs: Vec<&Path> = cwd.ancestors().take_while(|d| d.starts_with(top)).collect();
    dirs.reverse();
    let mut found: Vec<(PathBuf, String)> = vec![];
    if let Some(g) = global
        && let Ok(s) = fs::read_to_string(&g)
    {
        found.push((g, s));
    }
    for d in dirs {
        for n in ["AGENTS.md", "CLAUDE.md"] {
            let p = d.join(n);
            // Symlink ke luar proyek diabaikan: file ini dibaca tanpa bertanya.
            let Ok(real) = fs::canonicalize(&p) else { continue };
            if !real.starts_with(top) || !real.is_file() {
                continue;
            }
            if let Ok(s) = fs::read_to_string(&real) {
                found.push((p, s));
                break;
            }
        }
        // Instruksi yang dipasang untuk Claude Code di `.claude/` (AI-DLC): `CLAUDE.md` dan `rules/*.md` tanpa batasan `paths`.
        let dot = d.join(".claude");
        let mut more = vec![dot.join("CLAUDE.md")];
        let mut rs: Vec<PathBuf> = fs::read_dir(dot.join("rules")).into_iter().flatten().flatten().map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "md")).collect();
        rs.sort();
        more.extend(rs);
        for p in more {
            if let Ok(real) = fs::canonicalize(&p)
                && real.starts_with(fs::canonicalize(top).unwrap_or_else(|_| top.to_path_buf()))
                && let Ok(s) = fs::read_to_string(&real)
                && !(s.starts_with("---") && s.split("\n---").next().is_some_and(|h| h.contains("\npaths:")))
            {
                found.push((p, s));
            }
        }
    }
    finish(found, top, max, imports)
}

/// Batas tingkat @import (Claude Code: 5 lompatan).
const IMPORT_DEPTH: usize = 4;

/// `@path` ala Claude Code: kata yang diawali `@` di luar blok/rentang kode, menunjuk berkas yang ada, relatif terhadap berkas
/// pengimpor (atau `~/`). Hanya berkas di dalam `root` (symlink diselesaikan dulu) yang diikuti; yang di luar dicatat.
fn imports_of(text: &str, dir: &Path, root: &Path) -> (Vec<PathBuf>, Vec<String>) {
    let (mut ok, mut out) = (vec![], vec![]);
    let mut fence = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fence = !fence;
            continue;
        }
        if fence {
            continue;
        }
        // Rentang kode `...` dibuang dulu.
        let plain: String = line.split('`').step_by(2).collect::<Vec<_>>().join(" ");
        for w in plain.split_whitespace() {
            let Some(rel) = w.strip_prefix('@') else { continue };
            let rel = rel.trim_end_matches([',', '.', ';', ':', ')']);
            if rel.is_empty() || rel.contains("://") {
                continue;
            }
            let p = match rel.strip_prefix("~/") {
                Some(r) => match crate::sys::home() {
                    Some(h) => h.join(r),
                    None => continue,
                },
                None => dir.join(rel),
            };
            let Ok(real) = fs::canonicalize(&p) else { continue };
            if !real.is_file() {
                continue;
            }
            if real.starts_with(root) {
                ok.push(real);
            } else {
                out.push(rel.to_string());
            }
        }
    }
    (ok, out)
}

fn finish(found: Vec<(PathBuf, String)>, top: &Path, max: usize, imports: bool) -> Rules {
    let mut r = Rules { text: String::new(), files: vec![], truncated: false };
    let name = |p: &Path| p.strip_prefix(top).unwrap_or(p).display().to_string().replace('\\', "/");
    // Yang terdekat dengan folder kerja paling penting: jatah dihitung dari belakang. Dalam satu berkas, teksnya sendiri dulu,
    // lalu isi @import (dipotong lebih dulu bila jatah habis).
    let mut left = max;
    let mut parts = vec![];
    let mut seen: std::collections::HashSet<PathBuf> = found.iter().filter_map(|(p, _)| fs::canonicalize(p).ok()).collect();
    for (p, s) in found.iter().rev() {
        let s = memory::front(s.trim());
        if s.is_empty() {
            continue;
        }
        let mut body = s.to_string();
        let mut names = vec![name(p)];
        let root = if p.starts_with(top) { top.to_path_buf() } else { p.parent().map(Path::to_path_buf).unwrap_or_default() };
        if !imports {
            // Laporan pengguna 2026-12-16: baris Instruksi menyebut import yang dilewati, seperti yang diikuti.
            let (ok, out) = imports_of(&body, p.parent().unwrap_or(top), &root);
            let mut all: Vec<String> = ok.iter().map(|f| name(f)).collect();
            all.extend(out);
            if !all.is_empty() {
                names.push(format!("@import tidak diikuti: {}", all.join(", ")));
            }
        }
        if imports {
            // Lebar dulu: impor langsung sebelum impor dari impor.
            let mut queue = vec![(p.clone(), body.clone(), 0usize)];
            let mut skipped = vec![];
            while !queue.is_empty() {
                let (from, text, depth) = queue.remove(0);
                if depth >= IMPORT_DEPTH {
                    continue;
                }
                let (ok, out) = imports_of(&text, from.parent().unwrap_or(top), &root);
                skipped.extend(out);
                for f in ok {
                    if !seen.insert(f.clone()) {
                        continue;
                    }
                    let Ok(t) = fs::read_to_string(&f) else { continue };
                    let n = name(&f);
                    body += &format!("\n\n### {n} (@import)\n{}", t.trim());
                    names.push(format!("{n} (impor)"));
                    queue.push((f, t, depth + 1));
                }
            }
            if !skipped.is_empty() {
                names.push(format!("@import di luar proyek diabaikan: {}", skipped.join(", ")));
            }
        }
        if left == 0 {
            r.truncated = true;
            break;
        }
        let cut = body.floor_char_boundary(left.min(body.len()));
        r.truncated |= cut < body.len();
        left -= cut;
        parts.push(format!("## {}\n{}", name(p), &body[..cut]));
        names.reverse();
        r.files.extend(names);
    }
    parts.reverse();
    r.files.reverse();
    r.text = parts.join("\n\n");
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urutan_batas_dan_symlink() {
        let d = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test/rules");
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("p/.git")).unwrap();
        fs::create_dir_all(d.join("p/a/b")).unwrap();
        let d = fs::canonicalize(d).unwrap();
        fs::write(d.join("AGENTS.md"), "di luar akar").unwrap();
        fs::write(d.join("p/CLAUDE.md"), "akar").unwrap();
        fs::write(d.join("p/a/AGENTS.md"), "dekat").unwrap();
        fs::write(d.join("p/a/CLAUDE.md"), "kalah").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(d.join("AGENTS.md"), d.join("p/a/b/AGENTS.md")).unwrap();
        let r = load_from(&d.join("p/a/b"), None, MIN, true);
        assert_eq!(r.files, ["CLAUDE.md", "a/AGENTS.md"]);
        assert!(r.text.find("akar").unwrap() < r.text.find("dekat").unwrap());
        assert!(!r.text.contains("kalah") && !r.text.contains("luar") && !r.truncated);
        fs::write(d.join("p/a/AGENTS.md"), "é".repeat(MIN)).unwrap();
        let r = load_from(&d.join("p/a"), None, MIN, true);
        assert!(r.truncated && r.files == ["a/AGENTS.md"]);
        // Model ber-context besar membaca file yang sama utuh.
        let r = load_from(&d.join("p/a"), None, budget(128_000), true);
        assert!(!r.truncated && r.text.contains(&"é".repeat(MIN)));
    }

    #[test]
    fn import_ala_claude_code() {
        let d = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test/rules-import");
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("p/.git")).unwrap();
        fs::create_dir_all(d.join("p/docs")).unwrap();
        let d = fs::canonicalize(d).unwrap();
        fs::write(d.join("luar.md"), "RAHASIA-LUAR").unwrap();
        fs::write(d.join("p/CLAUDE.md"), "@README.md\nAturan sendiri.\nLihat @docs/gaya.md, `@KODE.md` dan @../luar.md, surel a@b.c\n```\n@BLOK.md\n```").unwrap();
        fs::write(d.join("p/README.md"), "isi readme ".repeat(2_000)).unwrap();
        fs::write(d.join("p/docs/gaya.md"), "Gaya: singkat. @../README.md @dalam.md").unwrap();
        fs::write(d.join("p/docs/dalam.md"), "TINGKAT-DUA").unwrap();
        for f in ["KODE.md", "BLOK.md"] {
            fs::write(d.join("p").join(f), "TIDAK-BOLEH").unwrap();
        }
        let r = load_from(&d.join("p"), None, MIN, true);
        // Teks sendiri utuh dan di depan; README dipotong karena jatah; impor dari impor ikut; README tidak dua kali.
        assert!(r.text.starts_with("## CLAUDE.md\n@README.md\nAturan sendiri."), "{}", &r.text[..200]);
        assert!(r.truncated && !r.text.contains("TIDAK-BOLEH") && !r.text.contains("RAHASIA-LUAR"));
        assert_eq!(r.files[0], "CLAUDE.md");
        assert!(r.files.contains(&"README.md (impor)".into()) && r.files.contains(&"docs/gaya.md (impor)".into()), "{:?}", r.files);
        assert!(r.files.iter().any(|f| f.contains("di luar proyek diabaikan: ../luar.md")), "{:?}", r.files);
        assert_eq!(r.text.matches("### README.md").count(), 1);
        let r = load_from(&d.join("p"), None, budget(128_000), true);
        assert!(!r.truncated && r.text.contains("TINGKAT-DUA") && r.text.find("Gaya: singkat").unwrap() < r.text.find("TINGKAT-DUA").unwrap());
        assert!(!r.text.contains("TIDAK-BOLEH") && !r.text.contains("RAHASIA-LUAR"));
        // README diimpor dua kali (CLAUDE.md dan docs/gaya.md): isinya sekali saja.
        assert_eq!(r.text.matches("### README.md").count(), 1);
        let r = load_from(&d.join("p"), None, budget(128_000), false);
        assert_eq!(r.files, ["CLAUDE.md", "@import tidak diikuti: README.md, docs/gaya.md, ../luar.md"]);
        assert!(!r.text.contains("isi readme") && r.text.contains("@README.md"));
    }

    #[test]
    fn jatah_instruksi_menurut_context() {
        assert_eq!(budget(4_096), MIN);
        assert_eq!(budget(32_768), 12_288);
        assert_eq!(budget(128_000), 48_000);
        assert_eq!(budget(200_000), MAX);
        assert_eq!(budget(u64::MAX), MAX);
    }
}
