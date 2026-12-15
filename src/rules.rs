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

/// `ctx`: context model dalam token (`Provider::ctx`).
pub fn load(cwd: &Path, ctx: u64) -> Rules {
    load_from(cwd, global(), budget(ctx))
}

fn load_from(cwd: &Path, global: Option<PathBuf>, max: usize) -> Rules {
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
    }
    let mut r = Rules { text: String::new(), files: vec![], truncated: false };
    // Yang terdekat dengan folder kerja paling penting: jatah dihitung dari belakang.
    let mut left = max;
    let mut parts = vec![];
    for (p, s) in found.iter().rev() {
        let s = memory::front(s.trim());
        if s.is_empty() {
            continue;
        }
        if left == 0 {
            r.truncated = true;
            break;
        }
        let cut = s.floor_char_boundary(left.min(s.len()));
        r.truncated |= cut < s.len();
        left -= cut;
        let name = p.strip_prefix(top).unwrap_or(p).display().to_string().replace('\\', "/");
        parts.push(format!("## {name}\n{}", &s[..cut]));
        r.files.push(name);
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
        let r = load_from(&d.join("p/a/b"), None, MIN);
        assert_eq!(r.files, ["CLAUDE.md", "a/AGENTS.md"]);
        assert!(r.text.find("akar").unwrap() < r.text.find("dekat").unwrap());
        assert!(!r.text.contains("kalah") && !r.text.contains("luar") && !r.truncated);
        fs::write(d.join("p/a/AGENTS.md"), "é".repeat(MIN)).unwrap();
        let r = load_from(&d.join("p/a"), None, MIN);
        assert!(r.truncated && r.files == ["a/AGENTS.md"]);
        // Model ber-context besar membaca file yang sama utuh.
        let r = load_from(&d.join("p/a"), None, budget(128_000));
        assert!(!r.truncated && r.text.contains(&"é".repeat(MIN)));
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
