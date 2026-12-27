//! Letak berkas untuk model: daftar berkas di pesan sistem, isi folder dengan path lengkap, dan saran saat path tidak ada.
//!
//! E24 (2026-12-27, Nemotron 3.5 Lightning 30B): sebelum menulis pertama kali llmy rata-rata butuh 4,0 langkah (paling lama 12), Hermes 2,9.
//! `read tests` membalas `say.rs` tanpa foldernya, model lalu menebak `src/say.rs`, dan galatnya tidak menyebut letak yang benar.

use std::collections::VecDeque;
use std::path::{Component, Path, PathBuf};

/// Batas daftar berkas di pesan sistem: dibayar di setiap permintaan (±450 token).
const MAX: usize = 1_500;
/// Folder dengan entri lebih banyak dari ini tidak dibuka (data, aset).
const WIDE: usize = 40;
/// Entri yang dibaca paling banyak saat mencari berkas bernama sama.
const SCAN: usize = 5_000;
const HEAVY: [&str; 11] = [".git", "node_modules", "target", "__pycache__", ".venv", "venv", "dist", "build", "vendor", ".next", ".cache"];

/// Isi satu folder: (nama, folder?), urut nama, tanpa `.git`, berkas rahasia, dan nama berisi karakter kendali.
fn entries(cwd: &Path, dir: &Path) -> Vec<(String, bool)> {
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    let mut v: Vec<(String, bool)> = rd.flatten().take(SCAN)
        .filter(|e| !crate::tools::is_secret_path(cwd, &e.path()))
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.file_type().is_ok_and(|t| t.is_dir())))
        .filter(|(n, _)| n != ".git" && !n.chars().any(char::is_control))
        .collect();
    v.sort();
    v
}

/// Path relatif terhadap folder kerja dengan `/`, juga di Windows; di luar folder kerja apa adanya.
fn rel(cwd: &Path, p: &Path) -> String {
    match p.strip_prefix(cwd) {
        Ok(r) => r.components().filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        }).collect::<Vec<_>>().join("/"),
        Err(_) => p.display().to_string(),
    }
}

/// Daftar path relatif, satu per baris. Folder dibuka dari yang paling atas selama masih muat; yang tidak dibuka berakhiran `/`.
fn outline(cwd: &Path) -> String {
    let line = |d: &str, (n, dir): &(String, bool)| format!("{d}{n}{}", if *dir { "/" } else { "" });
    let mut out: Vec<String> = vec![];
    let mut used = 0;
    let top = entries(cwd, cwd);
    for e in &top {
        let l = line("", e);
        if used + l.len() + 1 > MAX {
            out.push(format!("... {} more", top.len() - out.len()));
            return out.join("\n");
        }
        used += l.len() + 1;
        out.push(l);
    }
    let mut queue: VecDeque<String> = out.iter().filter(|l| l.ends_with('/')).cloned().collect();
    while let Some(d) = queue.pop_front() {
        let name = d.trim_end_matches('/').rsplit('/').next().unwrap_or("");
        // Folder tersembunyi (.github, .docs) dan folder build hanya disebut.
        if name.starts_with('.') || HEAVY.contains(&name) {
            continue;
        }
        let kids = entries(cwd, &cwd.join(&d));
        let lines: Vec<String> = kids.iter().map(|e| line(&d, e)).collect();
        let cost: usize = lines.iter().map(|l| l.len() + 1).sum();
        if lines.is_empty() || lines.len() > WIDE || used + cost > MAX + d.len() + 1 {
            continue;
        }
        used = used + cost - d.len() - 1;
        if let Some(i) = out.iter().position(|l| *l == d) {
            queue.extend(lines.iter().filter(|l| l.ends_with('/')).cloned());
            out.splice(i..=i, lines);
        }
    }
    out.join("\n")
}

/// Bagian `# Files` di akhir pesan sistem. Kosong untuk `$HOME`, `/`, folder kosong, atau `LLMY_FILES=off`.
pub fn section(cwd: &Path) -> String {
    let home = crate::sys::home().is_some_and(|h| h == cwd || h.canonicalize().is_ok_and(|h| h == cwd));
    if home || cwd.parent().is_none() || crate::provider::env("LLMY_FILES").is_some_and(|v| v == "off") {
        return String::new();
    }
    let l = outline(cwd);
    if l.is_empty() {
        return String::new();
    }
    format!(
        "\n\n# Files\nPaths in the working directory when this session started; use them exactly as written. No need to list these folders \
         again: read the files you need directly, several in one step. A path ending in / is a folder that is not expanded here.\n{l}"
    )
}

/// `read` atas folder: path lengkap relatif terhadap folder kerja, bukan nama saja.
pub fn dir(cwd: &Path, path: &Path) -> Result<(String, usize), String> {
    let base = rel(cwd, path);
    let base = if base.is_empty() { base } else { format!("{}/", base.trim_end_matches('/')) };
    let mut v: Vec<String> = std::fs::read_dir(path).map_err(|e| e.to_string())?.flatten()
        .map(|e| format!("{base}{}{}", e.file_name().to_string_lossy(), if e.file_type().is_ok_and(|t| t.is_dir()) { "/" } else { "" }))
        .collect();
    v.sort();
    let n = v.len();
    if n > 300 {
        v.truncate(300);
        v.push(format!("... {} entri lagi", n - 300));
    }
    Ok((if n == 0 { "(folder kosong)".into() } else { v.join("\n") }, n))
}

/// Tambahan galat "tidak ada": letak berkas bernama sama, atau isi folder induknya. Kosong bila tidak ada petunjuk.
pub fn hint(cwd: &Path, path: &Path) -> String {
    if !path.starts_with(cwd) {
        return String::new();
    }
    let same = path.file_name().map(|n| find(cwd, &n.to_string_lossy())).unwrap_or_default();
    if !same.is_empty() {
        return format!(". Berkas bernama sama: {}", same.join(", "));
    }
    let Some(up) = path.ancestors().skip(1).find(|p| p.is_dir()) else { return String::new() };
    let kids = entries(cwd, up);
    if kids.is_empty() {
        return String::new();
    }
    let base = rel(cwd, up);
    let base = if base.is_empty() { base } else { format!("{base}/") };
    let mut v: Vec<String> = kids.iter().take(20).map(|(n, d)| format!("{base}{n}{}", if *d { "/" } else { "" })).collect();
    if kids.len() > v.len() {
        v.push(format!("... {} lagi", kids.len() - v.len()));
    }
    format!(". Yang ada: {}", v.join(", "))
}

/// Berkas bernama `name` (tanpa beda huruf besar) di folder kerja, yang terdekat dulu, paling banyak 5.
fn find(cwd: &Path, name: &str) -> Vec<String> {
    let mut queue: VecDeque<PathBuf> = VecDeque::from([cwd.to_path_buf()]);
    let (mut out, mut seen) = (vec![], 0);
    while let Some(d) = queue.pop_front() {
        let kids = entries(cwd, &d);
        seen += kids.len();
        for (n, dir) in kids {
            if dir {
                if !n.starts_with('.') && !HEAVY.contains(&n.as_str()) {
                    queue.push_back(d.join(n));
                }
            } else if n.eq_ignore_ascii_case(name) {
                out.push(rel(cwd, &d.join(n)));
            }
        }
        if out.len() >= 5 || seen >= SCAN {
            break;
        }
    }
    out.truncate(5);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn folder(n: &str, files: &[&str]) -> PathBuf {
        let d = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test").join(n);
        let _ = fs::remove_dir_all(&d);
        for f in files {
            let p = d.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "x").unwrap();
        }
        fs::canonicalize(d).unwrap()
    }

    #[test]
    fn daftar_berkas_path_lengkap() {
        let d = folder("berkas-daftar", &["Cargo.toml", ".env", ".git/HEAD", ".github/ci.yml", "src/lib.rs", "src/inti/a.rs", "tests/say.rs", "target/debug/x"]);
        #[cfg(unix)]
        fs::write(d.join("a\nb"), "x").unwrap();
        assert_eq!(outline(&d), ".github/\nCargo.toml\nsrc/inti/a.rs\nsrc/lib.rs\ntarget/\ntests/say.rs");
        assert!(section(&d).contains("tests/say.rs"));
        assert_eq!(outline(&folder("berkas-kosong", &[".git/HEAD"])), "");
    }

    #[test]
    fn daftar_berkas_dibatasi() {
        // Folder data yang lebar tidak dibuka dan tidak menghabiskan jatah folder lain.
        let mut f: Vec<String> = (0..60).map(|i| format!("data/{i:03}.csv")).collect();
        f.extend(["src/main.rs".to_string(), "zz/akhir.rs".to_string()]);
        // 30 berkas bernama panjang: tidak muat, jadi foldernya tetap tertutup.
        f.extend((0..30).map(|i| format!("panjang/{}{i:02}.txt", "n".repeat(60))));
        let d = folder("berkas-batas", &f.iter().map(|s| s.as_str()).collect::<Vec<_>>());
        assert_eq!(outline(&d), "data/\npanjang/\nsrc/main.rs\nzz/akhir.rs");
        let banyak: Vec<String> = (0..400).map(|i| format!("berkas-{i:04}.txt")).collect();
        let o = outline(&folder("berkas-akar", &banyak.iter().map(|s| s.as_str()).collect::<Vec<_>>()));
        let n = o.lines().count() - 1;
        assert!(o.len() < MAX + 20 && o.ends_with(&format!("... {} more", 400 - n)), "{o}");
    }

    #[test]
    fn folder_dan_path_yang_tidak_ada() {
        let d = folder("berkas-petunjuk", &["src/lib.rs", "tests/say.rs", "node_modules/p/say.rs", ".env"]);
        assert_eq!(dir(&d, &d.join("tests")).unwrap(), ("tests/say.rs".into(), 1));
        assert_eq!(dir(&d, &d).unwrap().0, ".env\nnode_modules/\nsrc/\ntests/");
        assert_eq!(hint(&d, &d.join("src/say.rs")), ". Berkas bernama sama: tests/say.rs");
        assert_eq!(hint(&d, &d.join("src/lsys")), ". Yang ada: src/lib.rs");
        assert_eq!(hint(&d, &d.join("src/dalam/x.rs")), ". Yang ada: src/lib.rs");
        assert_eq!(hint(&d, &d.join("lain/.env")), ". Yang ada: node_modules/, src/, tests/");
        assert_eq!(hint(&d, Path::new("/tidak/ada")), "");
    }
}
