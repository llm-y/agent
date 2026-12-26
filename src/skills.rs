//! Agent Skills (format agentskills.io): folder `<nama>/SKILL.md` dengan frontmatter `name` + `description`.
//!
//! Dicari di `.agents/skills` dan `.claude/skills` di akar proyek, lalu di folder yang sama di home (yang lebih dekat menang bila
//! namanya sama). Model hanya melihat nama + deskripsi di system prompt (bagian per proyek, sesudah bagian statis); isi `SKILL.md`
//! dan berkas lain di folder skill dibaca lewat tool `skill`, tanpa izin: pengguna sendiri yang memasang folder itu. Skrip skill
//! dijalankan lewat `bash` biasa (izin seperti perintah lain). `LLMY_SKILLS=off` mematikan.

use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Batas agar context model kecil tidak habis untuk daftar skill: deskripsi dipotong, jumlah dibatasi.
const DESC_MAX: usize = 400;
const COUNT_MAX: usize = 40;
/// Yang dibaca dari disk (AI-DLC memasang 43 skill, 37 di antaranya hanya untuk diketik pengguna).
const SCAN_MAX: usize = 200;
const FILE_MAX: usize = 64 * 1024;

#[derive(Clone, Debug)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub dir: PathBuf,
    /// `disable-model-invocation: true` (Claude Code): hanya lewat `/nama`, tidak ditawarkan ke model.
    pub hidden: bool,
    /// `user-invocable: false`: tidak muncul sebagai `/nama`.
    pub typed: bool,
}

static LIST: Mutex<Vec<Skill>> = Mutex::new(Vec::new());

pub fn on() -> bool {
    crate::provider::env("LLMY_SKILLS").is_none_or(|v| v != "off")
}

/// Baca ulang daftar skill untuk folder kerja ini (saat mulai dan saat system prompt dibangun ulang).
pub fn init(cwd: &Path) {
    let list = if on() { scan(&roots(cwd), crate::rules::top(cwd)) } else { vec![] };
    *LIST.lock().unwrap_or_else(|e| e.into_inner()) = list;
    crate::hooks::load_agents(cwd);
}

/// Baca ulang; true bila daftar berubah (skill dipasang lewat `/skill`, `llmy skill` dari `bash`, atau tangan, selagi llmy terbuka).
pub fn reload(cwd: &Path) -> bool {
    let key = |l: &[Skill]| l.iter().map(|s| format!("{}\0{}\0{}", s.name, s.description, s.dir.display())).collect::<Vec<_>>();
    let before = (key(&list()), crate::hooks::agent_names());
    init(cwd);
    (key(&list()), crate::hooks::agent_names()) != before
}

pub fn list() -> Vec<Skill> {
    LIST.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Folder yang dicari, terdekat dulu.
fn roots(cwd: &Path) -> Vec<PathBuf> {
    let top = crate::rules::top(cwd);
    let mut v = vec![top.join(".agents/skills"), top.join(".claude/skills")];
    if let Some(h) = crate::sys::home().filter(|h| h != top) {
        v.extend([h.join(".agents/skills"), h.join(".claude/skills")]);
    }
    v
}

/// Skill baru yang ditulis ke `.claude/skills/<nama>/SKILL.md` (pengguna 2026-12-22: konvensi llmy `.agents/skills`; `.claude/skills`
/// hanya dibaca demi Claude Code): `(folder skill, folder tujuan di .agents/skills)`. `written`: file baru giliran ini. Tujuan di home
/// bila skill ditulis di `~/.claude/skills`, selain itu di akar proyek `top`.
pub fn misplaced(written: &[PathBuf], top: &Path, home: Option<&Path>) -> Vec<(PathBuf, PathBuf)> {
    let mut out: Vec<(PathBuf, PathBuf)> = vec![];
    for p in written {
        if p.file_name().is_none_or(|f| f != "SKILL.md") {
            continue;
        }
        let Some(dir) = p.parent() else { continue };
        let Some(root) = dir.parent() else { continue };
        let Some(base) = root.parent() else { continue };
        if root.file_name().is_none_or(|f| f != "skills") || base.file_name().is_none_or(|f| f != ".claude") {
            continue;
        }
        let Some(name) = dir.file_name() else { continue };
        let owner = base.parent().filter(|b| home == Some(*b)).unwrap_or(top);
        let item = (dir.to_path_buf(), owner.join(".agents/skills").join(name));
        if !out.contains(&item) {
            out.push(item);
        }
    }
    out
}

/// `top`: akar proyek. Skill proyek yang berupa symlink ke luar proyek diabaikan (isinya dibaca tanpa izin), seperti AGENTS.md.
fn scan(roots: &[PathBuf], top: &Path) -> Vec<Skill> {
    let mut out: Vec<Skill> = vec![];
    for root in roots {
        let Ok(rd) = fs::read_dir(root) else { continue };
        let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.join("SKILL.md").is_file()).collect();
        dirs.sort();
        for d in dirs {
            if root.starts_with(top) && !fs::canonicalize(&d).is_ok_and(|r| r.starts_with(fs::canonicalize(top).unwrap_or_else(|_| top.to_path_buf()))) {
                continue;
            }
            let Ok(text) = fs::read_to_string(d.join("SKILL.md")) else { continue };
            let Some((name, description)) = meta(&text) else { continue };
            let folder = d.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
            if name != folder || !valid_name(&name) || out.iter().any(|s| s.name == name) {
                continue;
            }
            let (hidden, typed) = (flag(&text, "disable-model-invocation") == Some(true), flag(&text, "user-invocable") != Some(false));
            out.push(Skill { name, description, dir: d, hidden, typed });
            if out.len() >= SCAN_MAX {
                return out;
            }
        }
    }
    out
}

pub fn valid_name(n: &str) -> bool {
    (1..=64).contains(&n.len())
        && n.split('-').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()))
}

/// `name` dan `description` dari frontmatter YAML (nilai satu baris, berkutip, atau blok `>`/`|` yang menjorok).
pub(crate) fn meta(text: &str) -> Option<(String, String)> {
    let rest = text.strip_prefix("---")?.trim_start_matches(['\r', ' ']).strip_prefix('\n')?;
    let end = rest.find("\n---")?;
    let (mut name, mut desc) = (None, None);
    let mut cur: Option<(&str, String)> = None;
    let mut done = |k: &str, v: String| match k {
        "name" => name = Some(v.trim().to_string()),
        "description" => desc = Some(v.split_whitespace().collect::<Vec<_>>().join(" ")),
        _ => {}
    };
    for line in rest[..end].lines() {
        if let Some((_, v)) = &mut cur
            && (line.starts_with(' ') || line.starts_with('\t') || line.trim().is_empty())
        {
            v.push(' ');
            v.push_str(line.trim());
            continue;
        }
        if let Some((k, v)) = cur.take() {
            done(k, v);
        }
        let Some((k, v)) = line.split_once(':') else { continue };
        let v = v.trim();
        let k = k.trim();
        if matches!(v, ">" | "|" | ">-" | "|-" | "") {
            cur = Some((k, String::new()));
        } else {
            done(k, v.trim_matches(['"', '\'']).to_string());
        }
    }
    if let Some((k, v)) = cur {
        done(k, v);
    }
    let (n, d) = (name?, desc?);
    (!n.is_empty() && !d.is_empty()).then_some((n, d))
}

/// Nilai ya/tidak satu kunci frontmatter.
fn flag(text: &str, key: &str) -> Option<bool> {
    let head = text.strip_prefix("---")?.split("\n---").next()?;
    let v = head.lines().find_map(|l| l.strip_prefix(key)?.trim_start().strip_prefix(':'))?;
    match v.trim().trim_matches(['"', '\'']) {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// Isi tanpa frontmatter.
pub(crate) fn body(text: &str) -> &str {
    text.strip_prefix("---").and_then(|r| r.find("\n---").map(|i| &r[i + 4..])).unwrap_or(text).trim_start_matches(['-', '\r', '\n']).trim()
}

/// `/nama argumen` yang diketik pengguna -> (nama, argumen), bila skill itu ada. Perintah bawaan llmy ditangani UI lebih dulu.
pub fn typed(text: &str) -> Option<(String, String)> {
    let (n, a) = text.trim().strip_prefix('/')?.split_once(char::is_whitespace).unwrap_or((text.trim().strip_prefix('/')?, ""));
    list().into_iter().find(|s| s.typed && s.name == n).map(|s| (s.name, a.trim().to_string()))
}

/// Skill yang ditawarkan ke model.
fn offered() -> Vec<Skill> {
    let mut l: Vec<Skill> = list().into_iter().filter(|s| !s.hidden).collect();
    l.truncate(COUNT_MAX);
    l
}

/// Bagian system prompt (kosong bila tidak ada skill).
pub fn prompt() -> String {
    prompt_for(&offered())
}

fn prompt_for(l: &[Skill]) -> String {
    if l.is_empty() {
        return String::new();
    }
    let mut s = String::from(
        "\n\n# Skills\nInstructions written for specific kinds of task. When the user's request matches a skill below, call skill with its \
         name before you start, then follow what it says.\n",
    );
    for k in l {
        let d: String = k.description.chars().take(DESC_MAX).collect();
        s += &format!("- {}: {d}\n", k.name);
    }
    s
}

pub fn tool_schema() -> Option<Value> {
    schema_for(&offered())
}

fn schema_for(l: &[Skill]) -> Option<Value> {
    (!l.is_empty()).then(|| {
        let names: Vec<&str> = l.iter().map(|s| s.name.as_str()).collect();
        json!({"type":"function","function":{"name":"skill",
            "description":"Load a skill's instructions (see # Skills in the system prompt). file: another file inside that skill, e.g. references/x.md.",
            "parameters":{"type":"object","properties":{
                "name":{"type":"string","enum":names,"description":"Skill name"},
                "file":{"type":"string","description":"Optional: a file inside the skill folder, relative to it"}},
            "required":["name"]}}})
    })
}

/// Hasil tool `skill`: (teks untuk model, ringkasan untuk layar).
pub fn run(args: &Value) -> Result<(String, String), String> {
    run_in(&list(), args)
}

fn run_in(l: &[Skill], args: &Value) -> Result<(String, String), String> {
    let name = args["name"].as_str().unwrap_or("").trim();
    let Some(k) = l.iter().find(|s| s.name == name) else {
        let all: Vec<&str> = l.iter().map(|s| s.name.as_str()).collect();
        return Err(format!("skill '{name}' tidak ada; yang ada: {}", all.join(", ")));
    };
    let file = args["file"].as_str().map(str::trim).filter(|f| !f.is_empty() && *f != "SKILL.md");
    if let Some(f) = file {
        let p = Path::new(f);
        if p.is_absolute() || p.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
            return Err(format!("file harus relatif terhadap folder skill {name}, tanpa .."));
        }
        let full = k.dir.join(p);
        let inside = fs::canonicalize(&full).ok().zip(fs::canonicalize(&k.dir).ok()).is_some_and(|(a, b)| a.starts_with(b));
        if !inside || !full.is_file() {
            return Err(format!("{f} tidak ada di skill {name}; berkasnya: {}", files(&k.dir).join(", ")));
        }
        let mut t = fs::read_to_string(&full).map_err(|e| format!("{f}: {e}"))?;
        if t.len() > FILE_MAX {
            let mut b = FILE_MAX;
            while !t.is_char_boundary(b) {
                b -= 1;
            }
            t.truncate(b);
            t += "\n[cut]";
        }
        return Ok((t, format!("skill {name}: {f}")));
    }
    let text = fs::read_to_string(k.dir.join("SKILL.md")).map_err(|e| format!("SKILL.md: {e}"))?;
    let others: Vec<String> = files(&k.dir).into_iter().filter(|f| f != "SKILL.md").collect();
    let mut t = body(&text).to_string();
    if k.dir.parent().and_then(Path::parent).is_some_and(|d| d.ends_with(".claude")) {
        t = format!("{}\n\n{t}", crate::hooks::NAMES);
    }
    if !others.is_empty() {
        t += &format!(
            "\n\n[llmy: skill folder {} ({}). Read these files with skill name={name} file=<path> when the instructions point to them. \
             Run its scripts with their full path, e.g. python3 {}/scripts/<script>.]",
            k.dir.display(),
            others.join(", "),
            k.dir.display()
        );
    }
    Ok((t, format!("skill {name}")))
}

/// Berkas di folder skill, relatif, maks. 50.
fn files(dir: &Path) -> Vec<String> {
    fn walk(base: &Path, d: &Path, out: &mut Vec<String>, depth: usize) {
        let Ok(rd) = fs::read_dir(d) else { return };
        let mut v: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        v.sort();
        for p in v {
            if out.len() >= 50 {
                return;
            }
            let n = p.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
            if n.starts_with('.') || n == "__pycache__" {
                continue;
            }
            if p.is_dir() && depth < 3 {
                walk(base, &p, out, depth + 1);
            } else if p.is_file() {
                out.push(p.strip_prefix(base).unwrap_or(&p).to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let mut out = vec![];
    walk(dir, dir, &mut out, 0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill(root: &Path, name: &str, front: &str, extra: &[(&str, &str)]) {
        let d = root.join(name);
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("SKILL.md"), format!("---\n{front}\n---\n\n# Judul\n\nIsi {name}.\n")).unwrap();
        for (p, t) in extra {
            let f = d.join(p);
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            fs::write(f, t).unwrap();
        }
    }

    #[test]
    fn skill_dibaca_dari_folder_proyek_dan_home() {
        let t = std::env::temp_dir().join(format!("llmy-skills-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        let (proj, home) = (t.join("p"), t.join("h"));
        fs::create_dir_all(proj.join(".git")).unwrap();
        let ps = proj.join(".agents/skills");
        let hs = home.join(".claude/skills");
        skill(&ps, "cek-doi", "name: cek-doi\ndescription: >\n  Verify DOIs\n  before citing.\nlicense: GPL-3.0", &[("references/r.md", "rujukan"), ("scripts/a.py", "print(1)")]);
        skill(&hs, "cek-doi", "name: cek-doi\ndescription: versi home", &[]);
        skill(&hs, "jurnal", "name: jurnal\ndescription: \"Journal style\"", &[]);
        skill(&hs, "Salah", "name: Salah\ndescription: huruf besar", &[]);
        skill(&hs, "beda", "name: lain\ndescription: nama beda dengan folder", &[]);
        skill(&hs, "kosong", "name: kosong", &[]);
        let l = scan(&[ps.clone(), proj.join(".claude/skills"), home.join(".agents/skills"), hs.clone()], &proj);
        let names: Vec<&str> = l.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["cek-doi", "jurnal"]);
        assert_eq!(l[0].description, "Verify DOIs before citing.");
        let p = prompt_for(&l);
        assert!(p.contains("# Skills") && p.contains("- cek-doi: Verify DOIs before citing.") && p.contains("- jurnal: Journal style"));
        assert_eq!(schema_for(&l).unwrap()["function"]["parameters"]["properties"]["name"]["enum"], json!(["cek-doi", "jurnal"]));
        let (body, sum) = run_in(&l, &json!({"name": "cek-doi"})).unwrap();
        assert!(body.starts_with("# Judul") && body.contains("references/r.md, scripts/a.py") && !body.contains("license:"), "{body}");
        assert_eq!(sum, "skill cek-doi");
        assert_eq!(run_in(&l, &json!({"name": "cek-doi", "file": "references/r.md"})).unwrap().0, "rujukan");
        assert!(run_in(&l, &json!({"name": "cek-doi", "file": "../../../h/.claude/skills/jurnal/SKILL.md"})).is_err());
        assert!(run_in(&l, &json!({"name": "cek-doi", "file": "/etc/passwd"})).is_err());
        assert!(run_in(&l, &json!({"name": "cek-doi", "file": "tidak.md"})).unwrap_err().contains("references/r.md"));
        assert!(run_in(&l, &json!({"name": "tidak-ada"})).unwrap_err().contains("cek-doi, jurnal"));
        // Skill proyek berupa symlink ke luar proyek diabaikan.
        #[cfg(unix)]
        {
            let luar = t.join("luar");
            skill(&luar, "susup", "name: susup\ndescription: dari luar proyek", &[]);
            std::os::unix::fs::symlink(luar.join("susup"), ps.join("susup")).unwrap();
            let l = scan(std::slice::from_ref(&ps), &proj);
            assert!(!l.iter().any(|s| s.name == "susup"));
        }
        assert_eq!(prompt_for(&[]), "");
        assert!(schema_for(&[]).is_none());
        let _ = fs::remove_dir_all(&t);
    }

    #[test]
    fn skill_baru_di_claude_skills_diarahkan_ke_agents() {
        let (top, home) = (PathBuf::from("p"), PathBuf::from("h"));
        let w = |s: &str| s.split('/').fold(PathBuf::new(), |a, x| a.join(x));
        let written = [
            w("p/.claude/skills/rilis/SKILL.md"),
            w("p/.claude/skills/rilis/references/a.md"),
            w("p/.agents/skills/rapi/SKILL.md"),
            w("h/.claude/skills/global/SKILL.md"),
            w("p/sub/.claude/skills/dalam/SKILL.md"),
            w("p/.claude/skills/SKILL.md"),
            w("p/skills/x/SKILL.md"),
        ];
        let m = misplaced(&written, &top, Some(&home));
        assert_eq!(m, [
            (w("p/.claude/skills/rilis"), w("p/.agents/skills/rilis")),
            (w("h/.claude/skills/global"), w("h/.agents/skills/global")),
            (w("p/sub/.claude/skills/dalam"), w("p/.agents/skills/dalam")),
        ]);
        assert!(misplaced(&[w("p/.agents/skills/rapi/SKILL.md")], &top, Some(&home)).is_empty());
    }
}
