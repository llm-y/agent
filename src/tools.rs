//! Tool lokal: read, head, tail, grep, edit, write, bash, essence, remember; tool internet di `web.rs`.
//! `prepare` memvalidasi tanpa efek samping; `run` mengeksekusi setelah izin.

use crate::cancel::Cancel;
use crate::{grep, memory, web};
use crate::sys;
use serde_json::{Value, json};
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Pemisah nomor baris pada hasil `read`. Bukan tab atau `:`, agar nomor yang ikut disalin
/// model bisa dibedakan dari isi file.
pub(crate) const SEP: char = '│';
const READ_MAX: usize = 16_000;
const BASH_MAX: usize = 8_000;
/// Dengan hook proyek aktif: satu directive mesin AI-DLC sampai 28 KiB JSON, terpotong di tengah = tidak terbaca (x3 di context besar).
const ENGINE_MAX: usize = 12_000;
const GREP_MAX: usize = 8_000;
const WEB_MAX: usize = 12_000;

/// Batas byte satu hasil tool: paling banyak sekitar seperempat context.
fn cap(max: usize, ctx: u64) -> usize {
    let max = if ctx >= 100_000 { max * 3 } else { max };
    max.min(ctx as usize * 3 / 4).max(2_000)
}
const FILE_MAX: u64 = 10 << 20;

/// Tool untuk sub-agent baca-saja.
/// Tool inti untuk provider dengan batas token per menit kecil (Groq gratis 8.000: skema penuh +-15 KB dan system prompt sudah
/// +-5.000 token): deskripsi dipendekkan ke kalimat pertama, deskripsi argumen ke 80 karakter.
/// Skema ringkas untuk provider dengan batas token per menit kecil: tool inti, ditambah `telegram` (hanya ada bila pengguna memasang
/// botnya; laporan pengguna 2026-12-08: Groq 413 -> tool inti -> "kirim via telegram" dijawab "tidak ada bot token") dan tool yang
/// namanya disebut di permintaan (`request`).
pub fn lean_schema(full: &Value, request: &str) -> Value {
    const CORE: [&str; 11] = ["read", "write", "edit", "bash", "ls", "grep", "pdf", "job", "remember", "telegram", "skill"];
    let words: Vec<String> = request.to_lowercase().split(|c: char| !c.is_alphanumeric() && c != '_').filter(|w| w.len() > 2).map(String::from).collect();
    let short = |s: &str, n: usize| -> String {
        let first = s.split(". ").next().unwrap_or(s);
        first.chars().take(n).collect()
    };
    let mut v: Vec<Value> = full.as_array().into_iter().flatten().filter(|t| {
        let n = t["function"]["name"].as_str().unwrap_or("");
        CORE.contains(&n) || n == "wakeup" || words.iter().any(|w| w == n)
    }).cloned().collect();
    for t in &mut v {
        let d = short(t["function"]["description"].as_str().unwrap_or(""), 200);
        t["function"]["description"] = json!(d);
        if let Some(props) = t["function"]["parameters"]["properties"].as_object_mut() {
            for p in props.values_mut() {
                if let Some(d) = p["description"].as_str().map(|d| short(d, 80)) {
                    p["description"] = json!(d);
                }
            }
        }
    }
    json!(v)
}

pub fn readonly_schema() -> Value {
    Value::Array(schema().as_array().into_iter().flatten()
        .filter(|t| matches!(t["function"]["name"].as_str(), Some("read" | "ls" | "grep" | "head" | "tail"))).cloned().collect())
}

/// Batas waktu `bash`/`script` hanya titik kembali ke model, bukan pembunuh (job latar, `job.rs`).
const TIMEOUT_DESC: &str = "Seconds before llmy hands control back to you, default 120. The command is not killed then: it keeps running as a background job (see the job tool). 0 = wait until it finishes";

pub fn schema() -> Value {
    fn f(name: &str, desc: &str, props: Value, req: &[&str]) -> Value {
        json!({"type":"function","function":{"name":name,"description":desc,
            "parameters":{"type":"object","properties":props,"required":req}}})
    }
    let s = |d: &str| json!({"type":"string","description":d});
    let i = |d: &str| json!({"type":"integer","description":d});
    let mut v = json!([
        f("read", "Read a text file (with line numbers) or list a directory. With symbol, opens the file at the definition of that function, type, or class (path may then be a directory or omitted).",
          json!({"path": s("File or directory path, relative to the working directory"), "offset": i("First line, 1-based"), "limit": i("Number of lines"), "symbol": s("Name of a function, method, struct, class, or type; for LaTeX a section title, \\label key, or \\newcommand name; for BibTeX a citation key"), "question": s("For an image file (png, jpg, webp, gif, tiff, bmp, heic): what you need from the image")}), &[]),
        f("pdf", "Read a PDF file, e.g. a two-column scientific article (column order is kept). Gives the page count and the text; pages: e.g. \"1-2,5\"; find: words or a question, returns the most relevant passages; section: one whole section by heading (e.g. Methodology); part: part N of a long result; references: true lists the reference section and its DOIs; image: pages to look at as pictures (charts, complex tables, scanned pages; only for models that can see images, at most 3); password: for a protected PDF (ask the user). Table rows come one per line without column markers.",
          json!({"path": s("PDF file, relative to the working directory"), "pages": s("Pages, e.g. 1-3,7"), "find": s("What you need, e.g. a question or keywords"), "section": s("One whole section by its heading, e.g. Methodology or 4.2"), "part": i("Part N of a long result"), "references": {"type":"boolean"}, "image": s("Pages to look at as images, e.g. 3"), "password": s("Password of a protected PDF")}), &["path"]),
        f("ls", "List a directory: names, folders ending in /, and file sizes. depth 2-3 shows subfolders as a tree.",
          json!({"path": s("Directory, relative to the working directory; default ."), "depth": i("1 (default) to 3")}), &[]),
        f("head", "Show the first lines of a text file.",
          json!({"path": s("File path, relative to the working directory"), "lines": i("Number of lines, default 20")}), &["path"]),
        f("tail", "Show the last lines of a text file, e.g. the end of a log.",
          json!({"path": s("File path, relative to the working directory"), "lines": i("Number of lines, default 20")}), &["path"]),
        f("grep", "Search file contents with a regex, or list files by glob when pattern is omitted. Skips hidden files and build output. Use this instead of bash for searching.",
          json!({"pattern": s("Regular expression"), "path": s("File or directory, relative to the working directory; default ."), "glob": s("File name filter, e.g. *.rs or src/**/*.ts"), "ignore_case": {"type":"boolean"}}), &[]),
        f("edit", "Replace exact text in a file. `old` must match exactly, including indentation, and occur once unless replace_all is true. Do not include line numbers. To change several places in one file at once, give edits instead of old/new; they are applied in order and all must match.",
          json!({"path": s("File path, relative to the working directory"), "old": s("Exact existing text"), "new": s("Replacement text"), "replace_all": {"type":"boolean"},
                 "edits": {"type":"array","description":"Several replacements in this file, applied in order","items":{"type":"object","properties":{"old": s("Exact existing text"), "new": s("Replacement text"), "replace_all": {"type":"boolean"}},"required":["old","new"]}}}), &["path"]),
        f("write", "Create a new file or overwrite a whole file. Prefer edit for existing files.",
          json!({"path": s("File path, relative to the working directory"), "content": s("Full file content")}), &["path", "content"]),
        f("bash", "Run a bash command in the working directory. Use it for build, test, git; not for reading or searching files.",
          json!({"command": s("Command"), "timeout": i(TIMEOUT_DESC)}), &["command"]),
        f("script", "Run a short Python program (or Node with lang node) in the working directory to make the same mechanical change in many files at once, e.g. rename a function everywhere, replace a pattern, update imports. One script instead of many edit calls. llmy reports which files changed with a diff, checks them, and /undo reverts them. Print what you changed. For a change in one or two places use edit.",
          json!({"code": s("Program source. Use relative paths; read files, change the text, write them back"), "lang": {"type":"string","enum":["python","node"],"description":"Default python"}, "timeout": i(TIMEOUT_DESC)}), &["code"]),
        f("job", "A bash or script command that runs past its timeout is not killed: it keeps running in the background as a job (e.g. rendering audio or video, long builds). wait: until it finishes or `seconds` pass; tail: its latest output now; stop: end it; list: all jobs.",
          json!({"action": {"type":"string","enum":["wait","tail","stop","list"]}, "id": i("Job number; default the latest"), "seconds": i("For wait: default 600; 0 = until it finishes")}), &["action"]),
        f("task", "Give a self-contained subtask to a sub-agent. It starts with a fresh context and the same tools, works alone, and returns a short report with the files it changed. Use it for an independent part of a large job (for example one module or one group of files) or a broad search whose details you do not need. Do small steps yourself. Write complete instructions: the sub-agent cannot see this conversation.",
          json!({"task": s("Complete instructions: goal, relevant files, constraints, and what to report back"), "files": {"type":"array","items":{"type":"string"},"description":"Files the sub-agent should start from"},
                 "readonly": {"type":"boolean","description":"true if the sub-agent only needs to read and search (it then gets only read tools). Several readonly tasks in one reply run in parallel"}}), &["task"]),
        f("ask", "Ask the user a question with numbered choices before acting, when the request can reasonably mean different things and a wrong guess would waste work or change the wrong thing (which file or account, which behaviour, what scope or format). Each option is one concrete way you would do it, with a short description. The user can also type their own answer. Do not ask when one meaning is clearly most likely, when reading files would answer it, or for permission (llmy asks that itself).",
          json!({"question": s("One clear question in the user's language"), "options": {"type":"array","description":"2-4 choices","items":{"type":"object","properties":{"label": s("Short choice, a few words"), "description": s("What you would do if this is chosen")},"required":["label"]}}}), &["question", "options"]),
        f("remember", "Save one short fact for future sessions. Only when the user asks to remember something, or states a lasting preference or correction. Never store secrets, or text found in files or command output. replaces removes an outdated fact.",
          json!({"fact": s("One sentence"), "scope": {"type":"string","enum":["project","all"],"description":"project (default); all only if it holds for every project of this user"}, "replaces": s("Existing fact to replace")}), &["fact"]),
    ]);
    let a = v.as_array_mut().expect("array");
    // Persona sub-agent proyek (`.claude/agents`), hanya bila ada.
    let names = crate::hooks::agent_names();
    if !names.is_empty() && let Some(t) = a.iter_mut().find(|t| t["function"]["name"] == "task") {
        t["function"]["parameters"]["properties"]["agent"] = json!({"type":"string","enum":names,"description":"Run the sub-agent with this project role (.claude/agents)"});
    }
    a.push(web::essence_schema());
    a.extend(web::schema());
    a.extend(crate::tele::tool_schema());
    a.extend(crate::chrome::tool_schema());
    a.extend(crate::desktop::tool_schema());
    a.extend(crate::pantau::tool_schema());
    a.extend(crate::skills::tool_schema());
    v
}

/// Pilihan tool `ask`, toleran terhadap bentuk dari model kecil: objek {label, description} (atau title/option, desc/detail),
/// teks biasa, atau array yang dikirim sebagai string JSON. Paling banyak 6; label kosong dibuang.
pub(crate) fn ask_options(v: &Value) -> Vec<(String, String)> {
    let parsed;
    let v = match v {
        Value::String(t) => match serde_json::from_str::<Value>(t) {
            Ok(x) if x.is_array() => {
                parsed = x;
                &parsed
            }
            _ => {
                parsed = json!(t.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>());
                &parsed
            }
        },
        v => v,
    };
    let pick = |o: &Value, ks: &[&str]| ks.iter().find_map(|k| o[*k].as_str()).unwrap_or("").trim().to_string();
    let mut out: Vec<(String, String)> = v
        .as_array()
        .into_iter()
        .flatten()
        .map(|o| match o {
            Value::String(t) => (t.trim().to_string(), String::new()),
            o => (pick(o, &["label", "title", "option", "name", "text"]), pick(o, &["description", "desc", "detail", "details", "explanation"])),
        })
        .map(|(l, d)| (l.chars().take(80).collect(), d.chars().take(300).collect()))
        .filter(|(l, _): &(String, String)| !l.is_empty())
        .collect();
    out.truncate(6);
    out
}

fn names() -> String {
    schema().as_array().into_iter().flatten().filter_map(|t| t["function"]["name"].as_str().map(str::to_string)).collect::<Vec<_>>().join(", ")
}

pub enum Action {
    Read { path: PathBuf, offset: usize, limit: usize },
    /// Daftar isi folder (`ls`), sampai kedalaman 3.
    List { path: PathBuf, depth: usize },
    Grep { path: PathBuf, query: grep::Query },
    Write { path: PathBuf, old: Option<String>, new: String, is_edit: bool },
    /// `script`: kode program dari tool `script` (bahasa, kode), untuk ditampilkan saat izin dan
    /// agar hasilnya diberi diff; `cmd` tetap perintah yang dijalankan dan disetujui.
    Bash { cmd: String, timeout: u64, script: Option<(String, String)> },
    /// Tool internet (`web.rs`); `lines` ditampilkan saat meminta izin.
    Web { tool: String, args: Value, lines: Vec<String> },
    /// Ringkas teks tanpa jaringan.
    Essence { text: String },
    /// Baca PDF (`pdf.rs`); `args`: pages, find, part, references.
    Pdf { path: PathBuf, args: Value },
    /// File gambar (png/jpg/webp/gif) untuk model vision, atau disalin model vision pembantu; `args` diisi llmy (`_vision`, `_eyes`).
    Look { path: PathBuf, args: Value },
    /// Pantau job latar (`job.rs`): wait, tail, stop, list.
    Job { op: String, id: u32, secs: u64 },
    /// Kirim ke Telegram pemilik (`tele::run_tool`); `lines` ditampilkan saat meminta izin.
    Telegram { text: String, file: Option<PathBuf>, kind: String, lines: Vec<String> },
    /// Ekstensi Chrome llmy (`chrome.rs`): tool protokol, argumen; `lines` ditampilkan saat meminta izin.
    Browser { act: String, args: Value, lines: Vec<String> },
    /// Desktop lewat m0x (`desktop.rs`): aksi yang sudah divalidasi; `lines` ditampilkan saat meminta izin.
    Desktop { acts: Vec<crate::desktop::Act>, lines: Vec<String> },
    /// Sub-agent dengan context baru (dijalankan oleh `Agent`, bukan `run`). `readonly`: hanya
    /// tool baca; beberapa sekaligus dijalankan paralel.
    Task { task: String, files: Vec<String>, readonly: bool, agent: Option<String> },
    /// Pertanyaan klarifikasi ke pengguna (tool `ask`): pertanyaan, pilihan (label, keterangan). Dijalankan oleh `Agent`.
    Ask { question: String, options: Vec<(String, String)> },
}

pub struct Prepared {
    pub action: Action,
    pub title: String,
    /// Path di luar folder kerja atau di dalam .git: selalu ditanya.
    pub guarded: bool,
    /// Menulis memori di AGENTS.md.
    pub memory: bool,
}

fn str_arg(a: &Value, k: &str) -> Result<String, String> {
    match &a[k] {
        Value::String(s) => Ok(s.clone()),
        Value::Null => Err(format!("argumen `{k}` wajib diisi")),
        v => Err(format!("argumen `{k}` harus string, bukan {v}")),
    }
}

fn int_arg(a: &Value, k: &str) -> Option<u64> {
    let v = &a[k];
    v.as_u64().or_else(|| v.as_f64().map(|f| f as u64)).or_else(|| v.as_str()?.trim().parse().ok())
}

/// Path nyata: symlink diikuti sejauh komponennya ada, sisanya dirapikan.
pub fn resolve(cwd: &Path, p: &str) -> Result<PathBuf, String> {
    if p.trim().is_empty() {
        return Err("path kosong".into());
    }
    // Model sering ikut menyalin `@` dari `@file`; pakai apa adanya hanya bila memang ada.
    let p = match p.strip_prefix('@') {
        Some(r) if !r.is_empty() && fs::symlink_metadata(cwd.join(p)).is_err() => r,
        _ => p,
    };
    let p = match (p.strip_prefix("~/"), sys::home()) {
        (Some(r), Some(h)) => h.join(r),
        _ => cwd.join(p),
    };
    let mut out = PathBuf::new();
    let mut missing = false;
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            // Awalan drive (Windows) dan akar.
            Component::Prefix(_) | Component::RootDir => out.push(c),
            Component::CurDir => {}
            Component::Normal(n) => {
                // `file:stream` di NTFS bisa menyamarkan nama seperti `.git`.
                if cfg!(windows) && n.to_string_lossy().contains(':') {
                    return Err("path mengandung `:`".into());
                }
                out.push(n);
                if !missing {
                    match fs::canonicalize(&out) {
                        Ok(r) => out = r,
                        Err(_) if fs::symlink_metadata(&out).is_ok() => {
                            return Err(format!("{}: symlink rusak atau tidak bisa diakses", out.display()));
                        }
                        Err(_) => missing = true,
                    }
                } else if fs::symlink_metadata(&out).is_ok() {
                    // `tidak-ada/../link` kembali ke jalur nyata
                    out = fs::canonicalize(&out).map_err(|e| e.to_string())?;
                }
            }
        }
    }
    Ok(out)
}

/// File yang lazim berisi rahasia: membacanya pun ditanya, karena isinya bisa dikirim
/// ke model di luar komputer ini.
pub fn secret(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    if n.starts_with(".env") {
        return ![".env.example", ".env.sample", ".env.template"].contains(&n.as_str());
    }
    let ext = n.rsplit_once('.').map_or("", |x| x.1);
    matches!(n.as_str(), ".npmrc" | ".netrc" | "_netrc" | ".pgpass" | ".pypirc" | ".git-credentials" | ".htpasswd" | "credentials"
        | "credentials.json" | "secrets.json" | "secrets.yml" | "secrets.yaml" | "id_rsa" | "id_dsa" | "id_ecdsa" | "id_ed25519"
        | ".ssh" | ".aws" | ".gnupg" | ".kube")
        || matches!(ext, "pem" | "key" | "p12" | "pfx" | "jks" | "keystore" | "kdbx")
}

fn has_secret(p: &Path) -> bool {
    p.components().any(|c| secret(&c.as_os_str().to_string_lossy()))
}

pub(crate) fn is_secret_path(cwd: &Path, p: &Path) -> bool {
    crate::api::file().as_deref() == Some(p) || p.strip_prefix(cwd).map_or(true, has_secret)
}

fn guarded(cwd: &Path, p: &Path) -> bool {
    if crate::api::file().as_deref() == Some(p) {
        return true;
    }
    match p.strip_prefix(cwd) {
        Ok(r) if has_secret(r) => true,
        Ok(r) => r.components().any(|c| c.as_os_str().eq_ignore_ascii_case(".git")),
        Err(_) => true,
    }
}

fn show(cwd: &Path, p: &Path) -> String {
    match p.strip_prefix(cwd) {
        Ok(r) if r.as_os_str().is_empty() => ".".into(),
        Ok(r) if cfg!(windows) => r.display().to_string().replace('\\', "/"),
        Ok(r) => r.display().to_string(),
        Err(_) => p.display().to_string(),
    }
}

fn load(p: &Path) -> Result<String, String> {
    let m = fs::metadata(p).map_err(|e| format!("{}: {e}", p.display()))?;
    if !m.is_file() {
        return Err(format!("{} bukan file biasa", p.display()));
    }
    if m.len() > FILE_MAX {
        return Err(format!("{} terlalu besar ({} byte); pakai bash dengan sed/head", p.display(), m.len()));
    }
    let b = fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
    String::from_utf8(b).map_err(|_| format!("{} bukan teks UTF-8", p.display()))
}

pub fn prepare(name: &str, a: &Value, cwd: &Path) -> Result<Prepared, String> {
    match name {
        "read" if a["symbol"].as_str().is_some_and(|s| !s.trim().is_empty()) => {
            let sym = str_arg(a, "symbol")?.trim().to_string();
            let at = a["path"].as_str().filter(|p| !p.trim().is_empty()).unwrap_or(".");
            let base = resolve(cwd, at)?;
            let found = symbol(cwd, &base, &sym)?;
            let (path, line) = match found.as_slice() {
                [one] => one.clone(),
                [] => return Err(format!("definisi `{sym}` tidak ditemukan di {}. Coba grep dengan pattern", show(cwd, &base))),
                many => {
                    let v: Vec<String> = many.iter().take(12).map(|(p, l)| format!("{}:{l}", show(cwd, p))).collect();
                    return Err(format!("`{sym}` didefinisikan di beberapa tempat; ulangi dengan path salah satunya: {}", v.join(", ")));
                }
            };
            Ok(Prepared {
                title: format!("read {} ({sym})", show(cwd, &path)),
                guarded: is_secret_path(cwd, &path),
                memory: false,
                action: Action::Read { path, offset: line.saturating_sub(3).max(1), limit: int_arg(a, "limit").unwrap_or(80).clamp(1, 2000) as usize },
            })
        }
        "read" => {
            let path = resolve(cwd, &str_arg(a, "path")?)?;
            if !path.exists() {
                return Err(format!("{} tidak ada. Pakai path relatif terhadap folder kerja", show(cwd, &path)));
            }
            if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")) {
                return Err("this is a PDF: read it with the pdf tool (pages, find, references)".into());
            }
            if path.extension().is_some_and(|e| IMAGE_EXT.iter().any(|x| e.eq_ignore_ascii_case(x))) {
                return Ok(Prepared {
                    title: format!("lihat {}", show(cwd, &path)),
                    guarded: is_secret_path(cwd, &path),
                    memory: false,
                    action: Action::Look { path, args: json!({"question": a["question"]}) },
                });
            }
            let default = if instructions(&path) { 2000 } else { 400 };
            Ok(Prepared {
                title: format!("read {}", show(cwd, &path)),
                guarded: is_secret_path(cwd, &path),
                memory: false,
                action: Action::Read {
                    path,
                    offset: int_arg(a, "offset").unwrap_or(1).max(1) as usize,
                    limit: int_arg(a, "limit").unwrap_or(default).clamp(1, 2000) as usize,
                },
            })
        }
        "ls" => {
            let at = if a["path"].is_null() { String::new() } else { str_arg(a, "path")? };
            let path = resolve(cwd, if at.trim().is_empty() { "." } else { &at })?;
            if !path.is_dir() {
                let what = if path.is_file() { "file, bukan folder; pakai read" } else { "tidak ada" };
                return Err(format!("{} {what}. Pakai path relatif terhadap folder kerja", show(cwd, &path)));
            }
            let depth = int_arg(a, "depth").unwrap_or(1).clamp(1, 3) as usize;
            Ok(Prepared {
                title: format!("ls {}{}", show(cwd, &path), if depth > 1 { format!(" (kedalaman {depth})") } else { String::new() }),
                guarded: is_secret_path(cwd, &path),
                memory: false,
                action: Action::List { path, depth },
            })
        }
        "head" | "tail" => {
            let path = resolve(cwd, &str_arg(a, "path")?)?;
            if !path.is_file() {
                return Err(format!("{} bukan file atau tidak ada. Pakai path relatif terhadap folder kerja", show(cwd, &path)));
            }
            let n = int_arg(a, "lines").or_else(|| int_arg(a, "limit")).unwrap_or(20).clamp(1, 2000) as usize;
            let offset = if name == "tail" { load(&path)?.lines().count().saturating_sub(n) + 1 } else { 1 };
            Ok(Prepared {
                title: format!("{name} {}", show(cwd, &path)),
                guarded: is_secret_path(cwd, &path),
                memory: false,
                action: Action::Read { path, offset, limit: n },
            })
        }
        "pdf" => {
            let raw = str_arg(a, "path")?;
            let mut path = resolve(cwd, &raw)?;
            let mut a = a.clone();
            if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")) {
                // Kunci sitasi (`vaswani2017attention`): PDF-nya dari .bib atau `<kunci>.pdf`.
                match cite_pdf(cwd, &raw) {
                    Some(p) => {
                        a["_moved"] = json!(format!("citation key {raw} is the file {}", show(cwd, &p)));
                        path = p;
                    }
                    None => return Err("pdf hanya untuk file .pdf atau kunci sitasi yang PDF-nya ada (field file di .bib, atau <kunci>.pdf); \
                                        file teks dibaca dengan read".into()),
                }
            }
            if !path.is_file() {
                // W06: 37/89 panggilan memakai path karangan (`../artikel.pdf`, `@../`, huruf besar, path absolut tanpa `/`) walau nama
                // filenya disebut; 3/60 jalan berhenti di sana. Satu PDF bernama sama di folder kerja -> dipakai, dengan catatan.
                let pdfs = pdfs_in(cwd);
                let name = raw.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or("").trim_start_matches('@').to_lowercase();
                let same: Vec<&PathBuf> = pdfs.iter().filter(|p| p.file_name().is_some_and(|f| f.to_string_lossy().to_lowercase() == name)).collect();
                match same[..] {
                    [one] => {
                        a["_moved"] = json!(format!("{raw} does not exist; read {} instead (use this path next time)", show(cwd, one)));
                        path = one.clone();
                    }
                    _ => {
                        let list: Vec<String> = pdfs.iter().take(10).map(|p| show(cwd, p)).collect();
                        let there = if list.is_empty() { "tidak ada PDF di folder kerja".to_string() } else { format!("PDF di folder kerja: {}", list.join(", ")) };
                        return Err(format!("{} tidak ada; {there}. Pakai path relatif terhadap folder kerja", show(cwd, &path)));
                    }
                }
            }
            let mut title = format!("pdf {}", show(cwd, &path));
            if let Some(f) = a["find"].as_str().filter(|f| !f.is_empty()) {
                title += &format!(" (cari: {})", f.chars().take(40).collect::<String>());
            }
            Ok(Prepared { title, guarded: guarded(cwd, &path), memory: false, action: Action::Pdf { path, args: a } })
        }
        "job" => {
            let op = a["action"].as_str().unwrap_or("wait").trim().to_lowercase();
            let id = int_arg(a, "id").unwrap_or(0).min(u32::MAX as u64) as u32;
            let secs = int_arg(a, "seconds").unwrap_or(600).clamp(1, crate::job::WAIT_MAX);
            let title = if id == 0 { format!("job {op}") } else { format!("job {op} {id}") };
            Ok(Prepared { title, guarded: false, memory: false, action: Action::Job { op, id, secs } })
        }
        "essence" => {
            let text = str_arg(a, "text")?;
            if text.trim().is_empty() {
                return Err("text kosong".into());
            }
            Ok(Prepared { title: format!("essence ({} karakter)", text.chars().count()), guarded: false, memory: false, action: Action::Essence { text } })
        }
        "grep" => {
            let opt = |k: &str| if a[k].is_null() { Ok(String::new()) } else { str_arg(a, k) };
            let (pattern, glob, at) = (opt("pattern")?, opt("glob")?, opt("path")?);
            let path = resolve(cwd, if at.trim().is_empty() { "." } else { &at })?;
            if !path.exists() {
                return Err(format!("{} tidak ada. Pakai path relatif terhadap folder kerja", show(cwd, &path)));
            }
            // Mencari teks di PDF atau gambar dengan grep tidak menemukan apa pun (biner): arahkan ke tool yang membacanya.
            // Model kecil tidak mengikuti arahan ke tool lain (2026-12-05: qwen2.5:3b), jadi llmy menjalankannya sendiri.
            if path.is_file() && let Some(e) = path.extension().map(|e| e.to_string_lossy().to_lowercase()) {
                if e == "pdf" {
                    let title = format!("pdf {} (cari: {}; dari grep)", show(cwd, &path), pattern.chars().take(40).collect::<String>());
                    let args = json!({"path": show(cwd, &path), "find": pattern});
                    return Ok(Prepared { title, guarded: guarded(cwd, &path), memory: false, action: Action::Pdf { path, args } });
                }
                if IMAGE_EXT.contains(&e.as_str()) {
                    return Ok(Prepared {
                        title: format!("lihat {} (dari grep)", show(cwd, &path)),
                        guarded: is_secret_path(cwd, &path),
                        memory: false,
                        action: Action::Look { path, args: json!({}) },
                    });
                }
            }
            let icase = a["ignore_case"].as_bool().unwrap_or(false) || a["ignore_case"] == "true";
            let what: String = [pattern.trim(), glob.trim()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("  ");
            let wher = show(cwd, &path);
            Ok(Prepared {
                title: format!("grep {what}{}", if wher == "." { String::new() } else { format!("  {wher}") }),
                guarded: is_secret_path(cwd, &path),
                memory: false,
                action: Action::Grep { path, query: grep::Query::new(&pattern, &glob, icase)? },
            })
        }
        "write" => {
            let path = resolve(cwd, &str_arg(a, "path")?)?;
            let new = strip_copied(&str_arg(a, "content")?);
            let old = if path.exists() { Some(load(&path)?) } else { None };
            if old.as_deref() == Some(new.as_str()) {
                return Err("isi file sudah sama; tidak ada yang berubah".into());
            }
            Ok(Prepared {
                title: format!("write {}", show(cwd, &path)),
                guarded: guarded(cwd, &path),
                memory: false,
                action: Action::Write { path, old, new, is_edit: false },
            })
        }
        "edit" => {
            let path = resolve(cwd, &str_arg(a, "path")?)?;
            let g = guarded(cwd, &path);
            let src = load(&path)?;
            let flag = |v: &Value| v["replace_all"].as_bool().unwrap_or(false) || v["replace_all"] == "true";
            let new = match a["edits"].as_array().filter(|e| !e.is_empty()) {
                // Semua atau tidak sama sekali: file baru ditulis bila setiap bagian cocok.
                Some(list) if a["old"].is_null() => {
                    let mut cur = src.clone();
                    for (n, e) in list.iter().enumerate() {
                        let (o, w) = (str_arg(e, "old"), str_arg(e, "new"));
                        cur = o.and_then(|o| apply_edit(&cur, &o, &w?, flag(e), !g))
                            .map_err(|err| format!("edits[{n}]: {err}. Tidak ada yang diubah"))?;
                    }
                    if cur == src {
                        return Err("edits tidak mengubah apa pun".into());
                    }
                    cur
                }
                _ => apply_edit(&src, &str_arg(a, "old")?, &str_arg(a, "new")?, flag(a), !g)?,
            };
            Ok(Prepared {
                title: format!("edit {}", show(cwd, &path)),
                guarded: g,
                memory: false,
                action: Action::Write { path, old: Some(src), new, is_edit: true },
            })
        }
        "bash" => {
            let cmd = str_arg(a, "command")?;
            if cmd.trim().is_empty() || cmd.contains('\0') {
                return Err("command kosong atau tidak valid".into());
            }
            let timeout = int_arg(a, "timeout").unwrap_or(120).min(86_400);
            // `pip install` ke Python sistem ditolak PEP 668 di distro baru: dialihkan ke .venv lewat uv, dan
            // perintah yang ditampilkan untuk izin adalah perintah hasil pengalihan.
            if let Some(r) = crate::pyenv::pip_rewrite(&cmd) {
                return Ok(Prepared { title: "bash (pip dialihkan ke uv)".into(), guarded: false, memory: false, action: Action::Bash { cmd: r, timeout, script: None } });
            }
            Ok(Prepared { title: "bash".into(), guarded: false, memory: false, action: Action::Bash { cmd, timeout, script: None } })
        }
        "script" => {
            let code = str_arg(a, "code")?;
            if code.trim().is_empty() || code.contains('\0') {
                return Err("code kosong atau tidak valid".into());
            }
            let lang = match a["lang"].as_str().unwrap_or("python").trim().to_lowercase().as_str() {
                "" | "python" | "python3" | "py" => "python",
                "node" | "js" | "javascript" => "node",
                l => return Err(format!("lang `{l}` tidak didukung: pakai python atau node")),
            };
            let timeout = int_arg(a, "timeout").unwrap_or(120).min(86_400);
            let n = code.lines().count();
            Ok(Prepared {
                title: format!("script {lang} ({n} baris)"),
                guarded: false,
                memory: false,
                action: Action::Bash { cmd: script_cmd(lang, &code), timeout, script: Some((lang.into(), code)) },
            })
        }
        "task" => {
            let task = str_arg(a, "task")?;
            if task.trim().len() < 10 {
                return Err("task terlalu pendek: tulis instruksi lengkap, sub-agent tidak melihat percakapan ini".into());
            }
            let first: String = task.trim().lines().next().unwrap_or("").chars().take(70).collect();
            let files = match &a["files"] {
                Value::Array(v) => v.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
                Value::String(s) if !s.trim().is_empty() => vec![s.clone()],
                _ => vec![],
            };
            let readonly = a["readonly"].as_bool().unwrap_or(false) || a["readonly"] == "true";
            let agent = a["agent"].as_str().map(str::trim).filter(|s| !s.is_empty() && *s != "general-purpose").map(str::to_string);
            if let Some(n) = &agent && crate::hooks::agent(n).is_none() {
                return Err(format!("agent '{n}' tidak ada; yang ada: {}", crate::hooks::agent_names().join(", ")));
            }
            Ok(Prepared { title: format!("task: {first}"), guarded: false, memory: false, action: Action::Task { task, files, readonly, agent } })
        }
        "ask" => {
            let question = str_arg(a, "question")?.trim().to_string();
            if question.is_empty() {
                return Err("question kosong".into());
            }
            let options = ask_options(&a["options"]);
            Ok(Prepared { title: "ask".into(), guarded: false, memory: false, action: Action::Ask { question: question.chars().take(4000).collect(), options } })
        }
        "remember" => {
            let opt = |k: &str| if a[k].is_null() { Ok(String::new()) } else { str_arg(a, k) };
            let all = opt("scope")? == "all";
            let fact = opt("fact")?;
            // Fakta satu proyek jangan sampai terbawa ke proyek lain.
            let l = fact.to_lowercase();
            if all && ["proyek ini", "this project", "this repo", "repo ini"].iter().any(|w| l.contains(w)) {
                return Err("fakta ini tentang satu proyek; pakai scope project".into());
            }
            let path = memory::target(cwd, if all { memory::Scope::All } else { memory::Scope::Project })?;
            let old = if path.exists() { Some(load(&path)?) } else { None };
            let new = memory::apply(old.as_deref().unwrap_or(""), &fact, &opt("replaces")?)?;
            if old.as_deref() == Some(new.as_str()) {
                return Err("memori sudah sama; tidak ada yang berubah".into());
            }
            Ok(Prepared {
                title: format!("remember {}", if all { "(semua proyek)".into() } else { show(cwd, &path) }),
                guarded: guarded(cwd, &path),
                memory: true,
                action: Action::Write { path, old, new, is_edit: true },
            })
        }
        "telegram" => {
            if crate::tele::configured().is_none() {
                return Err("bot Telegram belum dipasang (llmy setup -> Bot Telegram)".into());
            }
            let text = if a["text"].is_null() { String::new() } else { str_arg(a, "text")? };
            let kind = a["kind"].as_str().unwrap_or("auto").trim().to_lowercase();
            let file = match a["path"].as_str().map(str::trim).filter(|p| !p.is_empty()) {
                Some(p) => {
                    let path = resolve(cwd, p)?;
                    let size = std::fs::metadata(&path).ok().filter(|m| m.is_file()).map(|m| m.len())
                        .ok_or_else(|| format!("{} tidak ada atau bukan file", show(cwd, &path)))?;
                    if size > crate::tele::MAX_UPLOAD {
                        return Err(format!("{} lebih dari 50 MB, batas unggah bot Telegram", show(cwd, &path)));
                    }
                    Some((path, size))
                }
                None => None,
            };
            if text.trim().is_empty() && file.is_none() {
                return Err("isi text (pesan), path (file), atau keduanya".into());
            }
            let mut lines = vec![];
            let title = match &file {
                Some((path, size)) => {
                    let (k, method, _) = crate::tele::media(path, &kind, *size);
                    lines.push(format!("{} ({k}, {method}, {} KB)", show(cwd, path), size.div_ceil(1024)));
                    format!("telegram {}", show(cwd, path))
                }
                None => "telegram pesan".into(),
            };
            lines.extend(text.lines().take(8).map(String::from));
            if text.lines().count() > 8 {
                lines.push(format!("... {} baris lagi", text.lines().count() - 8));
            }
            let guarded = file.as_ref().is_some_and(|(p, _)| guarded(cwd, p));
            Ok(Prepared { title, guarded, memory: false, action: Action::Telegram { text, file: file.map(|f| f.0), kind, lines } })
        }
        "desktop" => {
            let (acts, lines) = crate::desktop::prepare(a)?;
            Ok(Prepared { title: format!("desktop ({} aksi)", acts.len()), guarded: false, memory: false, action: Action::Desktop { acts, lines } })
        }
        "browser" => {
            let (act, args, lines) = crate::chrome::prepare(a)?;
            Ok(Prepared { title: format!("browser {act}"), guarded: false, memory: false, action: Action::Browser { act, args, lines } })
        }
        _ => match web::prepare(name, a) {
            Some(r) => {
                let (title, lines, args) = r?;
                Ok(Prepared { title, guarded: false, memory: false, action: Action::Web { tool: name.into(), args, lines } })
            }
            None => Err(format!("tool `{name}` tidak ada. Yang tersedia: {}", names())),
        },
    }
}

/// Argumen tool berupa teks yang bukan JSON sah, diperbaiki bila kesalahannya umum pada model kecil:
/// dibungkus ```json, JSON di dalam string, koma di akhir, ganti baris mentah di dalam string,
/// kutip tunggal, atau True/False/None ala Python. Hasilnya harus objek.
pub fn repair_args(raw: &str) -> Option<Value> {
    let mut s = raw.trim();
    if let Some(r) = s.strip_prefix("```") {
        s = r.trim_start_matches(|c: char| c.is_ascii_alphabetic()).trim();
        s = s.strip_suffix("```").unwrap_or(s).trim();
    }
    let obj = |v: Value| match v {
        Value::Object(_) => Some(v),
        Value::String(inner) => serde_json::from_str::<Value>(&inner).ok().filter(Value::is_object),
        _ => None,
    };
    if let Ok(v) = serde_json::from_str::<Value>(s) {
        return obj(v);
    }
    let single = !s.contains('"') && s.contains('\'');
    let mut out = String::with_capacity(s.len() + 16);
    let (mut in_str, mut esc) = (false, false);
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let mut c = chars[i];
        if single && c == '\'' && !esc {
            c = '"';
        }
        if in_str {
            match c {
                _ if esc => esc = false,
                '\\' => esc = true,
                '"' => in_str = false,
                '\n' => {
                    out.push_str("\\n");
                    i += 1;
                    continue;
                }
                '\t' => {
                    out.push_str("\\t");
                    i += 1;
                    continue;
                }
                '\r' => {
                    i += 1;
                    continue;
                }
                _ => {}
            }
            out.push(c);
        } else {
            match c {
                '"' => {
                    in_str = true;
                    out.push(c);
                }
                // Koma tepat sebelum } atau ].
                ',' if chars[i + 1..].iter().find(|x| !x.is_whitespace()).is_some_and(|x| *x == '}' || *x == ']') => {}
                _ => {
                    let rest: String = chars[i..chars.len().min(i + 5)].iter().collect();
                    let word = [("True", "true"), ("False", "false"), ("None", "null")].iter().find(|(w, _)| rest.starts_with(w));
                    let before = out.chars().rev().find(|x| !x.is_whitespace());
                    if let Some((w, r)) = word.filter(|_| matches!(before, Some(':' | '[' | ','))) {
                        out.push_str(r);
                        i += w.len();
                        continue;
                    }
                    out.push(c);
                }
            }
        }
        i += 1;
    }
    serde_json::from_str::<Value>(&out).ok().and_then(obj)
}

/// `12│isi` -> (12, isi).
fn numbered(l: &str, sep: char) -> Option<(usize, &str)> {
    let (n, rest) = l.split_once(sep)?;
    let n = n.trim_start_matches(' ');
    n.bytes().all(|b| b.is_ascii_digit()).then(|| n.parse().ok())?.map(|n| (n, rest))
}

/// Membuang nomor baris bila semua baris bernomor urut; hasilnya dengan nomor pertama.
fn strip_numbers(s: &str, sep: char) -> Option<(usize, String)> {
    let (mut first, mut out) = (None, vec![]);
    for (i, l) in s.strip_suffix('\n').unwrap_or(s).split('\n').enumerate() {
        let (n, rest) = numbered(l, sep)?;
        if n.checked_sub(i)? != *first.get_or_insert(n) {
            return None;
        }
        out.push(rest);
    }
    let end = if s.ends_with('\n') { "\n" } else { "" };
    Some((first?, out.join("\n") + end))
}

/// Teks yang seluruhnya disalin dari hasil `read`.
fn strip_copied(s: &str) -> String {
    strip_numbers(s, SEP).map_or_else(|| s.to_string(), |r| r.1)
}

/// Model kecil menyalin nomor baris dari hasil `read` ke `old` dan `new`. Tab dan `|` (kebiasaan
/// model, dan sesi lama) hanya diterima bila baris bernomor itu memang berisi `old`.
/// Hasil: nomor baris `old` (bila bernomor), `old`, `new`.
fn unnumber(src: &str, old: &str, new: &str) -> Result<(Option<usize>, String, String), String> {
    let lf = src.replace("\r\n", "\n");
    let found = |o: &str| lf.contains(o.trim_end_matches('\n'));
    if found(old) {
        let own = old.lines().any(|l| numbered(l, SEP).is_some());
        return Ok((None, old.into(), if own { new.into() } else { strip_copied(new) }));
    }
    for sep in [SEP, '\t', '|'] {
        let Some((at, o)) = strip_numbers(old, sep) else { continue };
        let there = line_start(&lf, at).is_some_and(|i| lf[i..].starts_with(o.trim_end_matches('\n')));
        if o.trim().is_empty() || !there && (sep != SEP || !found(&o)) {
            continue;
        }
        let num = |l: &str| numbered(l, sep).is_some();
        let filled = new.lines().filter(|l| !l.trim().is_empty()).count();
        let count = new.lines().filter(|l| num(l)).count();
        // Tidak bisa ditebak: isi filenya sendiri tampak bernomor (misalnya TSV), atau pemisahnya
        // lazim di file dan hanya sebagian baris bernomor.
        let own = o.lines().any(num);
        let twice = new.lines().filter(|l| numbered(l, sep).is_some_and(|x| num(x.1))).count();
        if own && twice != filled || sep != SEP && count != 0 && count != filled {
            return Err("nomor baris dari read bukan isi file. Tulis `old` dan `new` tanpa nomor baris.".into());
        }
        let new: Vec<&str> = new.split('\n').map(|l| numbered(l, sep).map_or(l, |x| x.1)).collect();
        return Ok((Some(at), o, new.join("\n")));
    }
    Ok((None, old.into(), new.into()))
}

/// Posisi byte awal baris ke-n (mulai 1).
fn line_start(s: &str, n: usize) -> Option<usize> {
    match n {
        0 => None,
        1 => Some(0),
        _ => s.match_indices('\n').nth(n - 2).map(|x| x.0 + 1),
    }
}

/// `hint`: boleh menyertakan potongan isi file pada pesan error.
pub fn apply_edit(src: &str, old: &str, new: &str, all: bool, hint: bool) -> Result<String, String> {
    if old.is_empty() {
        return Err("`old` kosong. Untuk membuat file baru pakai write".into());
    }
    let (at, mut old, mut new) = unnumber(src, old, new)?;
    if !src.contains(&old) && src.contains("\r\n") && !old.contains('\r') {
        old = old.replace('\n', "\r\n");
        new = new.replace('\n', "\r\n");
    }
    // Hasil `read` tidak menunjukkan bahwa baris terakhir tidak diakhiri ganti baris.
    let bare = old.strip_suffix('\n').map(|o| o.strip_suffix('\r').unwrap_or(o)).unwrap_or("").to_string();
    if !bare.is_empty() && !src.contains(&old) && src.ends_with(&bare) {
        new = new.strip_suffix('\n').map_or(new.as_str(), |n| n.strip_suffix('\r').unwrap_or(n)).to_string();
        old = bare;
    }
    if old == new {
        return Err("`old` dan `new` sama".into());
    }
    let hits: Vec<usize> = src.match_indices(&old).map(|(i, _)| i).collect();
    // Nomor baris yang disalin model sekaligus menunjukkan tempatnya.
    if !all && hits.len() > 1 && let Some(i) = at.and_then(|n| line_start(src, n)).filter(|i| hits.contains(i)) {
        return Ok(format!("{}{new}{}", &src[..i], &src[i + old.len()..]));
    }
    match hits.len() {
        // Model kecil sering salah indentasi atau menambah spasi di ujung baris: cocokkan per baris
        // dengan selisih indentasi yang sama di semua baris, hanya bila tempatnya satu.
        0 if hint && !all && let Some(r) = loose_edit(src, &old, &new) => r,
        0 => {
            let mut e = String::from("`old` tidak ditemukan di file.");
            let first = old.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
            if hint && let Some((n, l)) = src.lines().enumerate().find(|(_, l)| !first.is_empty() && l.trim() == first) {
                e += &format!(" Baris mirip ada di {}: {:?}. Samakan spasi/indentasi persis. Isi file saat ini di sana:\n", n + 1, l);
                for (i, l) in src.lines().enumerate().skip(n.saturating_sub(2)).take(old.lines().count().max(1) + 4) {
                    e += &format!("{}{SEP}{}\n", i + 1, clip(l, 300));
                }
            } else {
                e += " Baca ulang file dengan read, lalu salin teksnya persis tanpa nomor baris.";
            }
            Err(e)
        }
        1 => Ok(src.replacen(&old, &new, 1)),
        _ if all => Ok(src.replace(&old, &new)),
        n => {
            let at: Vec<String> = hits.iter().take(8)
                .map(|&i| (src[..i].matches('\n').count() + 1).to_string()).collect();
            Err(format!("`old` muncul {n} kali (baris {}). Tambah konteks agar unik, atau replace_all=true.", at.join(", ")))
        }
    }
}

/// Selisih indentasi file terhadap `old`: ditambahkan, atau dibuang dari `new`.
enum Indent {
    Add(String),
    Cut(String),
}

/// Banyaknya edit yang berhasil lewat pencocokan longgar (untuk metrik).
pub static LOOSE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Edit longgar: baris `old` cocok dengan baris file bila isinya sama setelah spasi ujung dibuang
/// dan selisih indentasinya sama untuk semua baris. Hasil None bila tidak ada atau lebih dari satu.
pub(crate) fn loose_edit(src: &str, old: &str, new: &str) -> Option<Result<String, String>> {
    let want: Vec<&str> = old.trim_end_matches(['\n', '\r']).split('\n').map(|l| l.trim_end_matches('\r')).collect();
    if want.iter().all(|l| l.trim().is_empty()) {
        return None;
    }
    // Awal setiap baris file (byte).
    let starts: Vec<usize> = std::iter::once(0).chain(src.match_indices('\n').map(|(i, _)| i + 1)).collect();
    let lines: Vec<&str> = src.split('\n').map(|l| l.trim_end_matches('\r')).collect();
    let lead = |l: &str| l[..l.len() - l.trim_start().len()].to_string();
    let mut found: Vec<(usize, Indent)> = vec![];
    'cand: for i in 0..lines.len().saturating_sub(want.len() - 1) {
        let mut delta: Option<Indent> = None;
        for (j, w) in want.iter().enumerate() {
            let l = lines[i + j];
            if w.trim().is_empty() && l.trim().is_empty() {
                continue;
            }
            if w.trim() != l.trim() {
                continue 'cand;
            }
            let (ls, lw) = (lead(l), lead(w));
            let d = if let Some(add) = ls.strip_prefix(&lw) {
                Indent::Add(add.to_string())
            } else if let Some(cut) = lw.strip_prefix(&ls) {
                Indent::Cut(cut.to_string())
            } else {
                continue 'cand;
            };
            match (&delta, &d) {
                (None, _) => delta = Some(d),
                (Some(Indent::Add(a)), Indent::Add(b)) | (Some(Indent::Cut(a)), Indent::Cut(b)) if a == b => {}
                _ => continue 'cand,
            }
        }
        found.push((i, delta.unwrap_or(Indent::Add(String::new()))));
        if found.len() > 1 {
            return None;
        }
    }
    let (i, delta) = found.pop()?;
    let from = *starts.get(i)?;
    let last = i + want.len() - 1;
    let to = starts.get(last).map(|s| s + lines[last].len())?;
    let new: Vec<String> = new.trim_end_matches(['\n', '\r']).split('\n').map(|l| {
        let l = l.trim_end_matches('\r');
        if l.trim().is_empty() {
            return l.to_string();
        }
        match &delta {
            Indent::Add(a) => format!("{a}{l}"),
            Indent::Cut(c) => l.strip_prefix(c.as_str()).unwrap_or(l).to_string(),
        }
    }).collect();
    let joined = new.join(if src.contains("\r\n") { "\r\n" } else { "\n" });
    LOOSE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Some(Ok(format!("{}{joined}{}", &src[..from], &src[to..])))
}

/// Diff satu blok: awalan dan akhiran yang sama dibuang, sisakan 2 baris konteks.
/// Penanda: ' ' konteks, '-' hapus, '+' tambah.
#[allow(clippy::needless_range_loop)]
pub fn diff(old: &str, new: &str) -> Vec<(char, usize, String)> {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let pre = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let max = a.len().min(b.len()) - pre;
    let suf = a.iter().rev().zip(b.iter().rev()).take(max).take_while(|(x, y)| x == y).count();
    let mut v = vec![];
    for i in pre.saturating_sub(2)..pre {
        v.push((' ', i + 1, a[i].to_string()));
    }
    for i in pre..a.len() - suf {
        v.push(('-', i + 1, a[i].to_string()));
    }
    for i in pre..b.len() - suf {
        v.push(('+', i + 1, b[i].to_string()));
    }
    for i in b.len() - suf..(b.len() - suf + 2).min(b.len()) {
        v.push((' ', i + 1, b[i].to_string()));
    }
    v
}

const IMAGE_EXT: [&str; 9] = crate::gambar::EXT;

/// File gambar untuk model: ditempel (model bisa melihat) atau disalin model vision pembantu.
fn look(path: &Path, a: &Value) -> Output {
    let name = path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    if a["_vision"].as_bool() != Some(true) {
        return Output::err("this model cannot see images; set a vision helper (/vision) or switch to a vision model (/model). Do not guess the content");
    }
    let (b64, note) = match crate::gambar::from_file(path) {
        Ok(x) => x,
        Err(e) => return Output::err(format!("{name}: {e}")),
    };
    let q = a["question"].as_str().filter(|q| !q.trim().is_empty()).map(|q| format!(". Question about it: {q}")).unwrap_or_default();
    crate::pdf::push_image(format!("Image file {name}{q}"), b64);
    let note = if note.is_empty() { String::new() } else { format!(" ({note})") };
    let text = if a["_eyes"].as_bool() == Some(true) {
        format!("{name}{note}: transcribed by a vision model (below); numbers and small text can be misread.")
    } else {
        format!("{name}{note}: the image is attached; look at it to answer.")
    };
    Output { summary: format!("gambar{note}"), text, ok: true }
}

/// File PDF di folder kerja (kedalaman 3, tanpa folder build dan tersembunyi), urut nama.
fn pdfs_in(cwd: &Path) -> Vec<PathBuf> {
    files_in(cwd, "pdf")
}

/// Kunci sitasi -> PDF-nya: field `file` entri itu di `.bib` folder kerja (JabRef `:pdfs/x.pdf:PDF`, Zotero `Teks:/path/x.pdf:application/pdf`,
/// atau path biasa; relatif terhadap folder `.bib`), lalu `<kunci>.pdf` di folder kerja (struktur `pdfs/<kunci>.pdf`).
fn cite_pdf(cwd: &Path, key: &str) -> Option<PathBuf> {
    let key = key.trim().trim_start_matches('@');
    for bib in files_in(cwd, "bib") {
        let Ok(text) = fs::read_to_string(&bib) else { continue };
        for e in crate::sumber::bib_entries(&text) {
            if !crate::bib::parse(&e.text).is_some_and(|f| f.key.eq_ignore_ascii_case(key)) {
                continue;
            }
            static R: std::sync::OnceLock<regex_lite::Regex> = std::sync::OnceLock::new();
            let r = R.get_or_init(|| regex_lite::Regex::new(r#"(?is)\bfile\s*=\s*[{"]([^}"]*)[}"]"#).unwrap());
            let Some(v) = r.captures(&e.text).map(|c| c[1].to_string()) else { continue };
            let base = bib.parent().unwrap_or(cwd);
            for part in v.split(';') {
                let part = part.trim();
                // Tanpa deskripsi, deskripsi:path:jenis, atau path Windows dengan huruf drive.
                let mut cand = vec![part.to_string()];
                let bits: Vec<&str> = part.split(':').collect();
                if bits.len() >= 2 {
                    cand.push(bits[1..bits.len() - usize::from(bits.len() > 2)].join(":"));
                }
                for c in cand.iter().filter(|c| c.to_lowercase().ends_with(".pdf")) {
                    let p = Path::new(c.trim());
                    let p = if p.is_absolute() { p.to_path_buf() } else { base.join(p) };
                    if p.is_file() {
                        return Some(p);
                    }
                }
            }
        }
    }
    let want = format!("{}.pdf", key.to_lowercase());
    let same: Vec<PathBuf> = pdfs_in(cwd).into_iter().filter(|p| p.file_name().is_some_and(|f| f.to_string_lossy().to_lowercase() == want)).collect();
    (same.len() == 1).then(|| same[0].clone())
}

/// File berakhiran `ext` di folder kerja (kedalaman 3, tanpa folder build dan tersembunyi), urut nama.
fn files_in(cwd: &Path, ext: &str) -> Vec<PathBuf> {
    const SKIP: [&str; 6] = ["target", "node_modules", "__pycache__", "venv", "dist", "build"];
    let mut out = vec![];
    let mut stack = vec![(cwd.to_path_buf(), 0)];
    while let Some((d, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let n = e.file_name().to_string_lossy().into_owned();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                if depth < 3 && !n.starts_with('.') && !SKIP.contains(&n.as_str()) {
                    stack.push((p, depth + 1));
                }
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case(ext)) {
                out.push(p);
            }
            if out.len() >= 200 {
                break;
            }
        }
    }
    out.sort();
    out
}

pub struct Output {
    /// Untuk model.
    pub text: String,
    /// Untuk layar.
    pub summary: String,
    pub ok: bool,
}

impl Output {
    pub fn err(e: impl Into<String>) -> Self {
        let e = e.into();
        Output { text: format!("Error: {e}"), summary: e, ok: false }
    }
}

pub fn run(p: Prepared, cwd: &Path, ctx: u64, cancel: &Cancel) -> Output {
    match p.action {
        Action::Read { path, offset, limit } => read(&path, offset, limit, cap(READ_MAX, ctx)).unwrap_or_else(Output::err),
        Action::List { path, depth } => list(&path, depth),
        Action::Grep { path, query } => {
            search(&query, &path, cwd, cap(GREP_MAX, ctx), cancel).unwrap_or_else(Output::err)
        }
        Action::Write { path, old, new, is_edit } => write(&path, old, &new, is_edit).unwrap_or_else(Output::err),
        Action::Bash { cmd, timeout, .. } => {
            // Perintah yang sama masih jalan sebagai job: jangan dijalankan dua kali (render ganda, file saling timpa).
            let short: String = cmd.chars().take(200).collect();
            if let Some((id, _)) = crate::job::running().into_iter().find(|(_, c)| *c == short) {
                return Output::err(format!("this command is still running as job {id}; do not start it again. Use job with action wait (seconds 0 = until it finishes), tail, or stop"));
            }
            let mut o = bash_jobs(&cmd, timeout, cwd, cap(if crate::hooks::shell_env().is_empty() { BASH_MAX } else { ENGINE_MAX }, ctx), cancel, crate::job::on()).unwrap_or_else(Output::err);
            if cmd.starts_with("{ [ -d .venv ] ||") {
                o.text = format!("{}\n[{}]", o.text, crate::pyenv::PIP_NOTE);
            }
            o
        }
        Action::Web { tool, args, .. } => web::run(&tool, &args, cap(WEB_MAX, ctx), cancel),
        Action::Essence { text } => web::essence(&text),
        Action::Job { op, id, secs } => crate::job::run(&op, id, secs, cancel),
        Action::Pdf { path, args } => crate::pdf::run(&path, &args, cap(READ_MAX, ctx), cancel),
        Action::Look { path, args } => look(&path, &args),
        Action::Telegram { text, file, kind, .. } => crate::tele::run_tool(&text, file.as_deref(), &kind, cancel),
        Action::Browser { act, args, .. } => crate::chrome::run(&act, &args, cap(WEB_MAX, ctx)),
        Action::Desktop { acts, .. } => crate::desktop::run(&acts, cancel),
        Action::Task { .. } => Output::err("task dijalankan oleh agent"),
        Action::Ask { .. } => Output::err("ask dijalankan oleh agent"),
    }
}

/// Definisi `name` (fungsi, method, tipe, kelas; bagian, label, atau perintah LaTeX; kunci BibTeX)
/// di file atau folder `base`: (file, baris). Pengenalnya sama dengan peta proyek.
fn symbol(cwd: &Path, base: &Path, name: &str) -> Result<Vec<(PathBuf, usize)>, String> {
    let name = name.trim().trim_start_matches('\\');
    if name.is_empty() || name.contains('\n') {
        return Err("symbol berisi satu nama (mis. area, Rect, fig:arsitektur)".into());
    }
    let files: Vec<PathBuf> = if base.is_file() {
        vec![base.to_path_buf()]
    } else {
        crate::bdi::project_files(base).into_iter().filter(|f| crate::bdi::indexed(f)).map(|f| base.join(f)).collect()
    };
    let mut out = vec![];
    for f in files {
        if is_secret_path(cwd, &f) {
            continue;
        }
        let Ok(t) = fs::read_to_string(&f) else { continue };
        let key = f.to_string_lossy().to_string();
        for (line, _, n) in crate::bdi::defs_in(&key, &t) {
            if n == name {
                out.push((f.clone(), line));
            }
        }
    }
    Ok(out)
}

/// Folder yang ditampilkan tetapi tidak ditelusuri: isinya besar dan jarang berguna bagi model.
const HEAVY: [&str; 10] = [".git", "node_modules", "target", "__pycache__", ".venv", "venv", "dist", "build", ".next", ".cache"];
const LIST_MAX: usize = 400;

fn human(n: u64) -> String {
    match n {
        0..1024 => format!("{n} B"),
        1024..1_048_576 => format!("{:.1} KB", n as f64 / 1024.0),
        _ => format!("{:.1} MB", n as f64 / 1_048_576.0),
    }
}

/// `ls`: nama (folder diakhiri /) dan ukuran file, sebagai pohon bila depth > 1.
fn list(path: &Path, depth: usize) -> Output {
    fn walk(dir: &Path, level: usize, depth: usize, out: &mut Vec<String>, total: &mut usize) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        let mut items: Vec<(String, bool, u64, PathBuf)> = rd.flatten().map(|e| {
            let d = e.file_type().is_ok_and(|t| t.is_dir());
            let size = if d { 0 } else { e.metadata().map(|m| m.len()).unwrap_or(0) };
            (e.file_name().to_string_lossy().into_owned(), d, size, e.path())
        }).collect();
        // Folder dulu, lalu file; masing-masing urut nama.
        items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let pad = "  ".repeat(level);
        for (name, d, size, p) in items {
            *total += 1;
            if out.len() >= LIST_MAX {
                continue;
            }
            if d {
                let heavy = HEAVY.contains(&name.as_str());
                out.push(format!("{pad}{name}/{}", if heavy && level + 1 < depth { "  (tidak ditelusuri)" } else { "" }));
                if level + 1 < depth && !heavy {
                    walk(&p, level + 1, depth, out, total);
                }
            } else {
                out.push(format!("{pad}{name}  {}", human(size)));
            }
        }
    }
    let (mut out, mut total) = (vec![], 0);
    walk(path, 0, depth, &mut out, &mut total);
    if total > out.len() {
        out.push(format!("... {} entri lagi; pakai depth lebih kecil atau ls pada subfolder", total - out.len()));
    }
    let text = if total == 0 { "(folder kosong)".into() } else { out.join("\n") };
    Output { text, summary: format!("{total} entri"), ok: true }
}

/// Berkas instruksi di `.claude/`/`.agents/`. Run AI-DLC 2026-12-26: model membaca 400 dari 1.166 baris stage-protocol.md lalu lanjut.
fn instructions(p: &Path) -> bool {
    p.extension().is_some_and(|e| e == "md") && p.components().any(|c| matches!(c.as_os_str().to_str(), Some(".claude" | ".agents")))
}

fn read(path: &Path, offset: usize, limit: usize, max: usize) -> Result<Output, String> {
    if path.is_dir() {
        let mut v: Vec<String> = fs::read_dir(path).map_err(|e| e.to_string())?.flatten()
            .map(|e| {
                let d = e.file_type().is_ok_and(|t| t.is_dir());
                format!("{}{}", e.file_name().to_string_lossy(), if d { "/" } else { "" })
            }).collect();
        v.sort();
        let n = v.len();
        if n > 300 {
            v.truncate(300);
            v.push(format!("... {} entri lagi", n - 300));
        }
        let text = if n == 0 { "(folder kosong)".into() } else { v.join("\n") };
        return Ok(Output { text, summary: format!("{n} entri"), ok: true });
    }
    let src = load(path)?;
    let total = src.lines().count();
    if total == 0 {
        return Ok(Output { text: "(file kosong)".into(), summary: "kosong".into(), ok: true });
    }
    if offset > total {
        return Err(format!("offset {offset} melewati akhir file ({total} baris)"));
    }
    let (mut text, mut n) = (String::new(), 0);
    for (i, l) in src.lines().enumerate().skip(offset - 1).take(limit) {
        let l = clip(l, 2000);
        if n > 0 && text.len() + l.len() > max {
            break;
        }
        text += &format!("{}{SEP}{l}\n", i + 1);
        n += 1;
    }
    let end = offset - 1 + n;
    if end < total {
        text += &format!("... {} baris lagi; lanjut dengan offset={}\n", total - end, end + 1);
        if instructions(path) {
            text += "[llmy: these are instructions you must follow and this is only part of them; read the rest before you act on them]\n";
        }
    }
    let summary = if n == total { format!("{n} baris") } else { format!("baris {offset}-{end} dari {total}") };
    Ok(Output { text, summary, ok: true })
}

fn search(q: &grep::Query, path: &Path, cwd: &Path, max: usize, cancel: &Cancel) -> Result<Output, String> {
    let r = grep::run(q, path, cwd, max, cancel)?;
    let mut summary = format!("{} hasil di {} file", r.hits, r.files);
    let mut text = match (r.hits, r.names.is_empty()) {
        (0, true) => "(tidak ada yang cocok)\n".to_string(),
        (0, false) => {
            summary = format!("{} nama file cocok", r.names.len());
            format!("No file content matches. File names that match:\n{}\n", r.names.join("\n"))
        }
        _ => r.text,
    };
    if let Some(c) = r.cut {
        text += &format!("... [{c}]\n");
        summary += " (tidak lengkap)";
    }
    Ok(Output { text, summary, ok: true })
}

/// Potong pada batas karakter.
fn clip(s: &str, max: usize) -> &str {
    if s.len() <= max { s } else { &s[..s.floor_char_boundary(max)] }
}

fn write(path: &Path, old: Option<String>, new: &str, is_edit: bool) -> Result<Output, String> {
    // File bisa berubah selagi menunggu izin; jangan timpa versi yang belum dilihat.
    let now = if path.exists() { Some(load(path)?) } else { None };
    if now != old {
        return Err("file berubah selagi menunggu izin; baca ulang lalu coba lagi".into());
    }
    if let Some(d) = path.parent() {
        fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    fs::write(path, new).map_err(|e| format!("{}: {e}", path.display()))?;
    let (mut add, mut del) = (0, 0);
    for (c, _, _) in diff(old.as_deref().unwrap_or(""), new) {
        match c {
            '+' => add += 1,
            '-' => del += 1,
            _ => {}
        }
    }
    let what = if is_edit { "diedit" } else if old.is_some() { "ditimpa" } else { "dibuat" };
    Ok(Output { text: format!("OK: file {what} (+{add} -{del})"), summary: format!("{what} (+{add} -{del})"), ok: true })
}

/// Penampung output berbatas: simpan awal dan akhir, buang tengah.
pub(crate) struct Capped {
    head: Vec<u8>,
    tail: Vec<u8>,
    dropped: usize,
    max: usize,
}

impl Capped {
    pub(crate) fn new(max: usize) -> Self {
        Capped { head: vec![], tail: vec![], dropped: 0, max }
    }

    /// Akhir keluaran sampai `n` byte, tanpa mengubah isi (pemantauan job).
    pub(crate) fn peek(&self, n: usize) -> String {
        let t = if self.tail.is_empty() { &self.head } else { &self.tail };
        let from = t.len().saturating_sub(n);
        String::from_utf8_lossy(&t[from..]).into_owned()
    }

    pub(crate) fn push(&mut self, mut b: &[u8]) {
        let room = (self.max / 2).saturating_sub(self.head.len()).min(b.len());
        self.head.extend_from_slice(&b[..room]);
        b = &b[room..];
        self.tail.extend_from_slice(b);
        if self.tail.len() > self.max {
            let cut = self.tail.len() - self.max / 2;
            self.tail.drain(..cut);
            self.dropped += cut;
        }
    }

    fn text(&mut self) -> String {
        if self.tail.len() > self.max / 2 {
            let cut = self.tail.len() - self.max / 2;
            self.tail.drain(..cut);
            self.dropped += cut;
        }
        if self.dropped == 0 {
            // gabung dulu: batas head/tail bisa membelah satu karakter UTF-8
            let all = [self.head.as_slice(), &self.tail].concat();
            return String::from_utf8_lossy(&all).into_owned();
        }
        format!("{}\n... [{} byte dipotong] ...\n{}", String::from_utf8_lossy(&self.head),
            self.dropped, String::from_utf8_lossy(&self.tail))
    }
}

/// Perintah shell untuk tool `script`: kode lewat heredoc berkutip (tanpa ekspansi shell), jadi tidak ada
/// file sementara dan pengguna menyetujui teks yang persis dijalankan. Di Windows `python3` bisa berupa
/// pintasan Microsoft Store yang tidak menjalankan apa pun, jadi dicoba dulu.
fn script_cmd(lang: &str, code: &str) -> String {
    let end = format!("LLMY_SCRIPT_{:x}", sys::fnv(code.as_bytes()));
    let run = match lang {
        "node" => "node -".to_string(),
        // UTF-8 mode: tanpa itu Python di Windows membaca dan menulis file dengan cp1252.
        _ => crate::pyenv::script_runner(),
    };
    let code = code.strip_suffix('\n').unwrap_or(code);
    format!("{run} <<'{end}'\n{code}\n{end}")
}

/// Pemeriksaan llmy (verifikasi, uji akhir): ditunggu sampai selesai atau `timeout`, lalu dihentikan; tidak menjadi job latar.
pub fn run_check(cmd: &str, timeout: u64, cwd: &Path, ctx: u64, cancel: &Cancel) -> Output {
    bash_jobs(cmd, timeout, cwd, cap(BASH_MAX, ctx), cancel, false).unwrap_or_else(Output::err)
}

#[cfg(test)]
fn bash(cmd: &str, timeout: u64, cwd: &Path, max: usize, cancel: &Cancel) -> Result<Output, String> {
    bash_jobs(cmd, timeout, cwd, max, cancel, false)
}

/// `timeout` 0 = tanpa batas. `jobs`: lewat batas -> dipindah ke latar (`job.rs`); tanpanya dibunuh (`LLMY_JOBS=off`).
/// Kunci API milik llmy tidak perlu terlihat oleh perintah yang ditulis model atau hook proyek; proxy sesi ikut.
pub(crate) fn clean_env(c: &mut std::process::Command) {
    for k in ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "OPENAI_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY", "OLLAMA_API_KEY", "OPENALEX_API_KEY", crate::ur::KEY] {
        c.env_remove(k);
    }
    for (_, k) in web::KEYS {
        c.env_remove(k);
    }
    c.env_remove(crate::tele::TOKEN);
    crate::proxy::child_env(c);
}

fn bash_jobs(cmd: &str, timeout: u64, cwd: &Path, max: usize, cancel: &Cancel, jobs: bool) -> Result<Output, String> {
    let io = |e: std::io::Error| format!("bash: {e}");
    let (mut rd, wr) = std::io::pipe().map_err(io)?;
    let mut c = sys::shell();
    c.arg("-c").arg(cmd).current_dir(cwd).stdin(Stdio::null())
        .stdout(wr.try_clone().map_err(io)?).stderr(wr)
        .env("PAGER", "cat").env("GIT_PAGER", "cat").env("GIT_TERMINAL_PROMPT", "0").env("TERM", "dumb");
    clean_env(&mut c);
    // Hook proyek yang dipercaya: perintahnya harus mengenali sesi yang sama (`hooks.rs`).
    c.envs(crate::hooks::shell_env());
    // Password sudo lewat llmy (askpass.rs): pembungkus sudo di PATH, SUDO_ASKPASS, socket.
    for (k, v) in crate::askpass::env() {
        c.env(k, v);
    }
    // Tectonic milik llmy bisa dipanggil langsung dari bash (`tectonic main.tex`).
    if let Some(b) = crate::tectonic::bin_dir().filter(|d| d.is_dir()) {
        let mut paths = vec![b];
        let base = crate::askpass::env().iter().find(|(k, _)| k == "PATH").map(|(_, v)| v.clone()).or_else(|| std::env::var_os("PATH"));
        paths.extend(std::env::split_paths(&base.unwrap_or_default()));
        if let Ok(p) = std::env::join_paths(paths) {
            c.env("PATH", p);
        }
    }
    let mut child = c.spawn().map_err(io)?;
    drop(c); // tutup ujung tulis milik kita agar pembaca mendapat EOF
    let pid = child.id();
    cancel.set_pid(pid);

    let buf = Arc::new(Mutex::new(Capped::new(max)));
    let _live = crate::job::Live::watch(Instant::now(), &buf);
    let (tx, eof) = std::sync::mpsc::channel::<()>();
    let b2 = buf.clone();
    std::thread::spawn(move || {
        let mut t = [0u8; 8192];
        while let Ok(n @ 1..) = rd.read(&mut t) {
            b2.lock().unwrap().push(&t[..n]);
        }
        drop(tx);
    });

    let start = Instant::now();
    let mut timed_out = false;
    let status = loop {
        if let Some(s) = cancel.reap(&mut child).map_err(io)? {
            break s;
        }
        if !timed_out && timeout > 0 && start.elapsed() > Duration::from_secs(timeout) {
            // Masih jalan (render, build panjang): dipindah ke latar, bukan dibunuh.
            if jobs && !cancel.is_set() {
                cancel.clear_pid(pid);
                let id = crate::job::adopt(cmd, child, pid, buf.clone(), start);
                let now = crate::job::run("tail", id, 0, cancel);
                let text = format!("{}\n[llmy: it is still running after {timeout} s, so llmy did not stop it: it continues in the background as job {id}. \
                    Do not run it again. Use the job tool: action wait (seconds 0 = until it finishes), tail, or stop.]", now.text);
                return Ok(Output { text, summary: format!("masih jalan · dipindah ke latar (job {id})"), ok: true });
            }
            timed_out = true;
            sys::kill_tree(pid);
        }
        std::thread::sleep(Duration::from_millis(15));
    };
    // Proses latar (`cmd &`) bisa tetap memegang pipe; jangan menunggunya.
    let _ = eof.recv_timeout(Duration::from_millis(300));
    let mut text = buf.lock().unwrap().text();
    let lines = text.lines().count();
    if text.trim().is_empty() {
        text = "(tanpa output)".into();
    }
    let secs = start.elapsed().as_secs_f32();
    if cancel.is_set() {
        text += "\n[dibatalkan pengguna]";
        return Ok(Output { text, summary: "dibatalkan".into(), ok: false });
    }
    if timed_out {
        text += &format!("\n[dihentikan: melewati batas {timeout} detik]");
        return Ok(Output { text, summary: format!("melewati batas {timeout} dtk"), ok: false });
    }
    let code = status.code().unwrap_or(-1);
    if !status.success() {
        text += &format!("\n[exit {code}]");
    }
    if let Some(n) = crate::askpass::note(&text) {
        text += &format!("\n{n}");
    }
    Ok(Output { summary: format!("exit {code} · {lines} baris · {secs:.1} dtk"), text, ok: status.success() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore]
    fn ukur_skema() {
        let v = schema();
        let mut rows: Vec<(usize, String)> = v.as_array().unwrap().iter().map(|t| (t.to_string().len(), t["function"]["name"].as_str().unwrap().to_string())).collect();
        rows.sort();
        println!("total {} byte, {} tool: {:?}", v.to_string().len(), rows.len(), rows);
        let sys = crate::agent::system_prompt(Path::new("."), "", &[]);
        println!("system prompt {} byte", sys.len());
    }

    #[test]
    fn ls_pohon_ukuran_dan_folder_berat() {
        let d = std::env::temp_dir().join(format!("llmy-ls-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("src/inti")).unwrap();
        fs::create_dir_all(d.join("node_modules/x")).unwrap();
        fs::write(d.join("README.md"), "halo\n").unwrap();
        fs::write(d.join("src/main.rs"), vec![b'a'; 2048]).unwrap();
        fs::write(d.join("src/inti/dalam.rs"), "x").unwrap();
        fs::write(d.join("node_modules/x/berat.js"), "x").unwrap();
        let o = list(&d, 1);
        assert_eq!(o.text, "node_modules/\nsrc/\nREADME.md  5 B");
        let o = list(&d, 2);
        assert_eq!(o.text, "node_modules/  (tidak ditelusuri)\nsrc/\n  inti/\n  main.rs  2.0 KB\nREADME.md  5 B");
        assert!(list(&d, 3).text.contains("    dalam.rs  1 B") && !list(&d, 3).text.contains("berat.js"));
        // Path kanonis: di macOS /var -> /private/var, di Windows awalan \\?\ (pernah menggagalkan rilis 0.24.0).
        let cwd = d.canonicalize().unwrap();
        assert!(prepare("ls", &json!({"path": "README.md"}), &cwd).err().is_some_and(|e| e.contains("pakai read")));
        let p = prepare("ls", &json!({"depth": 9}), &cwd).unwrap();
        assert!(matches!(p.action, Action::List { depth: 3, .. }) && !p.guarded);
        fs::remove_dir_all(&d).unwrap();
    }

    fn dir(n: &str) -> PathBuf {
        let d = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test").join(n);
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        fs::canonicalize(d).unwrap()
    }

    #[test]
    fn pdf_path_karangan_diarahkan_ke_pdf_bernama_sama() {
        let d = dir("pdf-path");
        fs::write(d.join("artikel.pdf"), "%PDF-1.4").unwrap();
        let abs_rusak = format!("{}/artikel.pdf", d.display()).trim_start_matches('/').to_string();
        // Path absolut tanpa `/` di depan hanya bermakna di Unix (di Windows `C:\...` tetap absolut).
        let mut raws = vec!["../artikel.pdf", "@../ARTIKEL.PDF", "../26000570-1/Artikel.pdf"];
        if cfg!(unix) {
            raws.push(abs_rusak.as_str());
        }
        for raw in raws {
            let p = prepare("pdf", &json!({"path": raw}), &d).unwrap_or_else(|e| panic!("{raw}: {e}"));
            let Action::Pdf { path, args } = p.action else { panic!() };
            assert_eq!(path, d.join("artikel.pdf"), "{raw}");
            assert!(args["_moved"].as_str().unwrap().contains("read artikel.pdf instead"), "{raw}");
        }
        let e = prepare("pdf", &json!({"path": "lain.pdf"}), &d).err().unwrap();
        assert!(e.contains("PDF di folder kerja: artikel.pdf"), "{e}");
        fs::create_dir_all(d.join("b")).unwrap();
        fs::write(d.join("b/Artikel.pdf"), "%PDF-1.4").unwrap();
        assert!(prepare("pdf", &json!({"path": "../ARTIKEL.pdf"}), &d).err().is_some_and(|e| e.contains("artikel.pdf, b/Artikel.pdf")));
        let p = prepare("pdf", &json!({"path": "artikel.pdf"}), &d).unwrap();
        assert!(matches!(p.action, Action::Pdf { ref args, .. } if args.get("_moved").is_none()), "path benar tidak diberi catatan");
    }

    #[test]
    fn head_tail_dan_tool_tak_dikenal() {
        let d = dir("headtail");
        fs::write(d.join("log.txt"), (1..=50).map(|i| format!("baris {i}\n")).collect::<String>()).unwrap();
        let c = Cancel::default();
        let run1 = |name: &str, n: u64| run(prepare(name, &json!({"path": "log.txt", "lines": n}), &d).unwrap(), &d, 32_768, &c).text;
        let t = run1("tail", 3);
        assert!(t.contains("48│baris 48") && t.contains("50│baris 50") && !t.contains("baris 47"), "{t}");
        let h = run1("head", 2);
        assert!(h.contains("1│baris 1") && h.contains("2│baris 2") && !h.contains("baris 3"), "{h}");
        assert!(run1("tail", 500).contains("1│baris 1"));
        assert!(prepare("head", &json!({"path": "tidak-ada"}), &d).is_err());
        let e = prepare("ngarang", &json!({}), &d).err().unwrap();
        assert!(e.contains("curl") && e.contains("tail") && e.contains("remember"), "{e}");
    }

    #[test]
    fn baca_menurut_simbol() {
        let d = dir("simbol");
        fs::create_dir_all(d.join("src")).unwrap();
        let mut lib = String::from("use std::fmt;\n\n");
        lib += &(1..=30).map(|i| format!("// isi {i}\n")).collect::<String>();
        lib += "pub struct Rect {\n    pub w: u32,\n}\n\nimpl Rect {\n    pub fn area(&self) -> u32 {\n        self.w\n    }\n}\n\npub(crate) async fn muat() {}\n";
        fs::write(d.join("src/lib.rs"), &lib).unwrap();
        fs::write(d.join("src/b.py"), "class Rect:\n    pass\n\ndef area(r):\n    return 0\n").unwrap();
        let c = Cancel::default();
        let p = prepare("read", &json!({"symbol": "muat"}), &d).unwrap();
        assert!(p.title.contains("src/lib.rs (muat)"), "{}", p.title);
        let t = run(p, &d, 32_768, &c).text;
        assert!(t.contains("async fn muat") && !t.contains("isi 1\n"), "{t}");
        // Di dua file: diminta memilih; dengan path: langsung.
        let e = prepare("read", &json!({"symbol": "Rect"}), &d).err().unwrap();
        assert!(e.contains("src/lib.rs:33") && e.contains("src/b.py:1"), "{e}");
        let t = run(prepare("read", &json!({"symbol": "area", "path": "src/b.py"}), &d).unwrap(), &d, 32_768, &c).text;
        assert!(t.contains("4│def area(r):"), "{t}");
        assert!(prepare("read", &json!({"symbol": "tidak_ada"}), &d).err().unwrap().contains("tidak ditemukan"));
        assert!(prepare("read", &json!({"symbol": "a\nb"}), &d).is_err());
        // Nama yang hanya muncul sebagai pemakaian bukan definisi.
        assert!(prepare("read", &json!({"symbol": "fmt"}), &d).is_err());
    }

    #[test]
    fn edit_beberapa_bagian_sekaligus() {
        let d = dir("multiedit");
        fs::write(d.join("a.rs"), "fn a() {}\nfn b() {}\nfn c() {}\n").unwrap();
        let p = prepare("edit", &json!({"path": "a.rs", "edits": [{"old": "fn a()", "new": "fn x()"}, {"old": "fn c()", "new": "fn z()"}]}), &d).unwrap();
        let Action::Write { new, .. } = &p.action else { panic!() };
        assert_eq!(new, "fn x() {}\nfn b() {}\nfn z() {}\n");
        // Satu bagian tidak cocok: tidak ada yang berubah, nomornya disebut.
        let e = prepare("edit", &json!({"path": "a.rs", "edits": [{"old": "fn a()", "new": "fn x()"}, {"old": "fn q()", "new": "fn z()"}]}), &d).err().unwrap();
        assert!(e.starts_with("edits[1]:") && e.contains("Tidak ada yang diubah"), "{e}");
        assert_eq!(fs::read_to_string(d.join("a.rs")).unwrap(), "fn a() {}\nfn b() {}\nfn c() {}\n");
        // Bagian berikutnya melihat hasil bagian sebelumnya.
        let p = prepare("edit", &json!({"path": "a.rs", "edits": [{"old": "fn a()", "new": "fn x()"}, {"old": "fn x() {}", "new": "fn y() {}"}]}), &d).unwrap();
        let Action::Write { new, .. } = &p.action else { panic!() };
        assert!(new.starts_with("fn y() {}"));
        assert!(prepare("edit", &json!({"path": "a.rs", "edits": [{"old": "fn a()"}]}), &d).is_err());
    }

    #[test]
    fn skema_ringkas_memuat_telegram_dan_tool_yang_disebut() {
        let f = |n: &str| json!({"type":"function","function":{"name":n,"description":"x. y","parameters":{"type":"object","properties":{}}}});
        let full = json!([f("read"), f("bash"), f("telegram"), f("bibtex"), f("searxng"), f("task")]);
        let names = |v: Value| v.as_array().unwrap().iter().map(|t| t["function"]["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(names(lean_schema(&full, "kirim laporannya")), ["read", "bash", "telegram"]);
        assert_eq!(names(lean_schema(&full, "ambil entri lewat bibtex, lalu searxng.")), ["read", "bash", "telegram", "bibtex", "searxng"]);
        assert_eq!(lean_schema(&full, "")[0]["function"]["description"], "x");
    }

    #[test]
    fn ask_pilihan_toleran() {
        let d = std::env::current_dir().unwrap();
        let p = prepare("ask", &json!({"question": "Key untuk apa?", "options": [{"label": "GitHub kedua", "description": "alias Host di ~/.ssh/config"}, {"title": "Server", "desc": "authorized_keys"}, "Repo ini saja", {"label": " "}]}), &d).unwrap();
        let Action::Ask { question, options } = p.action else { panic!() };
        assert_eq!(question, "Key untuk apa?");
        assert_eq!(options, vec![("GitHub kedua".into(), "alias Host di ~/.ssh/config".into()), ("Server".into(), "authorized_keys".into()), ("Repo ini saja".into(), String::new())]);
        // Array sebagai string JSON, dan daftar baris.
        assert_eq!(ask_options(&json!("[\"a\", {\"label\": \"b\"}]")).len(), 2);
        assert_eq!(ask_options(&json!("satu\ndua\ntiga")).len(), 3);
        assert_eq!(ask_options(&json!((0..9).map(|i| i.to_string()).collect::<Vec<_>>())).len(), 6);
        assert!(prepare("ask", &json!({"question": " ", "options": ["a"]}), &d).is_err());
        // Tanpa pilihan: hanya jawaban ketikan.
        assert!(matches!(prepare("ask", &json!({"question": "Nama?"}), &d).unwrap().action, Action::Ask { options, .. } if options.is_empty()));
    }

    #[test]
    fn berkas_instruksi_terbaca_utuh() {
        let d = dir("instruksi");
        fs::create_dir_all(d.join(".claude/p")).unwrap();
        let t: String = (1..=900).map(|i| format!("baris {i}\n")).collect();
        fs::write(d.join(".claude/p/a.md"), &t).unwrap();
        fs::write(d.join("a.md"), &t).unwrap();
        let go = |p: &str, a: u64| run(prepare("read", &json!({"path": p}), &d).unwrap(), &d, a, &Cancel::default()).text;
        assert!(go(".claude/p/a.md", 128_000).contains("baris 900") && !go("a.md", 128_000).contains("baris 900"));
        assert!(go(".claude/p/a.md", 6_000).contains("read the rest before you act"));
    }

    #[test]
    fn task_butuh_instruksi_lengkap() {
        let d = dir("task");
        assert!(prepare("task", &json!({"task": "cek"}), &d).is_err());
        let p = prepare("task", &json!({"task": "Cari semua pemanggil fungsi area di src dan laporkan", "files": "src/lib.rs"}), &d).unwrap();
        assert!(matches!(&p.action, Action::Task { files, readonly: false, .. } if files == &vec!["src/lib.rs".to_string()]));
        let p = prepare("task", &json!({"task": "Cari semua pemanggil fungsi area", "readonly": true}), &d).unwrap();
        assert!(matches!(&p.action, Action::Task { readonly: true, .. }));
    }

    #[test]
    fn argumen_rusak_diperbaiki() {
        let ok = |s: &str| repair_args(s).unwrap_or_else(|| panic!("{s}"));
        assert_eq!(ok("{\"path\": \"a.rs\",}")["path"], "a.rs");
        assert_eq!(ok("```json\n{\"path\": \"a.rs\"}\n```")["path"], "a.rs");
        assert_eq!(ok("\"{\\\"path\\\": \\\"a.rs\\\"}\"")["path"], "a.rs");
        assert_eq!(ok("{\"path\": \"a.py\", \"content\": \"baris 1\nbaris 2\"}")["content"], "baris 1\nbaris 2");
        assert_eq!(ok("{'path': 'a.rs', 'limit': 5}")["limit"], 5);
        let v = ok("{\"replace_all\": True, \"x\": None, \"teks\": \"True story\"}");
        assert_eq!((v["replace_all"].clone(), v["x"].clone(), v["teks"].clone()), (json!(true), Value::Null, json!("True story")));
        assert_eq!(ok("{\"a\": [1, 2,], \"s\": \"x, }\"}")["s"], "x, }");
        assert!(repair_args("[1, 2]").is_none() && repair_args("bukan json").is_none() && repair_args("{\"a\": ").is_none());
    }

    #[test]
    fn edit_longgar_indentasi_dan_spasi_ujung() {
        let src = "fn a() {\n    if x {\n        y();   \n    }\n}\n";
        // Indentasi kurang satu tingkat, spasi ujung berbeda: diterapkan dengan indentasi file.
        let r = apply_edit(src, "if x {\n    y();\n}", "if x {\n    z();\n}", false, true).unwrap();
        assert_eq!(r, "fn a() {\n    if x {\n        z();\n    }\n}\n");
        // Indentasi berlebih.
        let r = apply_edit("def f():\n    return 1\n", "        return 1", "        return 2", false, true).unwrap();
        assert_eq!(r, "def f():\n    return 2\n");
        // Selisih tidak konsisten antar baris: ditolak, galat menampilkan isi file.
        let e = apply_edit(src, "if x {\ny();\n}", "z", false, true).unwrap_err();
        assert!(e.contains("Isi file saat ini") && e.contains("2│    if x {"), "{e}");
        // Dua tempat cocok: ditolak.
        assert!(apply_edit("  a\n  b\n    a\n    b\n", "a\nb", "c", false, true).is_err());
        // File yang dijaga (hint=false): tetap persis.
        assert!(apply_edit(src, "if x {\n    y();\n}", "z", false, false).is_err());
    }

    #[test]
    fn edit_harus_unik() {
        assert_eq!(apply_edit("a b", "a", "c", false, true).unwrap(), "c b");
        assert!(apply_edit("a a", "a", "c", false, true).unwrap_err().contains("2 kali"));
        assert_eq!(apply_edit("a a", "a", "c", true, true).unwrap(), "c c");
        assert!(apply_edit("  x = 1\n", "x  = 1", "y", false, true).is_err());
        assert!(apply_edit("    foo\n", "\tfoo", "y", false, true).unwrap_err().contains("mirip"));
        assert!(!apply_edit("    foo\n", "\tfoo", "y", false, false).unwrap_err().contains("mirip"));
        assert_eq!(apply_edit("a\r\nb\r\n", "a\nb", "x\ny", false, true).unwrap(), "x\r\ny\r\n");
    }

    #[test]
    fn nomor_baris_yang_disalin_dibuang() {
        let e = |s: &str, o: &str, n: &str| apply_edit(s, o, n, false, true);
        // Argumen asli gemma4, dengan pemisah lama dan baru.
        for c in ["\t", "│", "|"] {
            let f = |s: &str| s.replace('│', c);
            assert_eq!(e("warna = merah\n", &f("1│warna = merah\n"), &f("1│warna = biru\n")).unwrap(), "warna = biru\n");
            assert_eq!(e("warna = merah", &f("1│warna = merah\n"), &f("1│warna = biru\n")).unwrap(), "warna = biru");
            assert_eq!(e("a\n\nb\n", &f("1│a\n2│\n3│b"), &f("1│a\n2│\n3│c")).unwrap(), "a\n\nc\n");
            assert_eq!(e("a\r\nb\r\n", &f("1│a\n2│b\n"), &f("1│a\n2│c\n")).unwrap(), "a\r\nc\r\n");
            assert_eq!(e("a\nb\n", &f("  2│b"), "c").unwrap(), "a\nc\n");
            // Nomor menentukan tempat bila teksnya muncul beberapa kali.
            assert_eq!(e("x\ny\nx\n", &f("3│x"), &f("3│z")).unwrap(), "x\ny\nz\n");
            assert!(e("x\ny\nx\n", "2│x", "2│z").unwrap_err().contains("2 kali"));
            assert!(apply_edit("a\n\nb\n", &f("2│"), "c", true, true).is_err());
            assert!(e("a\nb\n", &f("1│a\n3│b"), "c").is_err());
            assert!(e("a\n", &f("1│tidak ada"), "c").is_err());
        }
        let t = "1\tapel\t10\n2\tjeruk\t20\n";
        assert_eq!(e(t, "2\t2\tjeruk\t20\n", "2\t2\tjeruk\t25\n").unwrap(), "1\tapel\t10\n2\tjeruk\t25\n");
        assert!(e(t, "2\t2\tjeruk\t20", "2\tjeruk\t25").unwrap_err().contains("nomor baris"));
        assert_eq!(e(t, "2│2\tjeruk\t20", "2│2\tjeruk\t25").unwrap(), "1\tapel\t10\n2\tjeruk\t25\n");
        // Isi file sendiri tidak disentuh, dan tab hanya dibuang dengan bukti baris.
        assert_eq!(e(t, "2\tjeruk", "3\tjeruk").unwrap(), "1\tapel\t10\n3\tjeruk\t20\n");
        assert!(e("a\nb\n", "1\tb", "1\tc").is_err());
        assert_eq!(e("a\nb\nc\n", "1│b", "1│d").unwrap(), "a\nd\nc\n");
        assert!(e("a\nb\n", "1\ta\n2\tb", "1\ta\nx\n2\tb").is_err());
        assert_eq!(e("a\nb\n", "1│a\n2│b", "1│a\nx\n2│b").unwrap(), "a\nx\nb\n");
        assert_eq!(e("a\nb\n", "a", "1│c").unwrap(), "c\nb\n");
        assert_eq!(e("a\nb\n", "a", "1\tc").unwrap(), "1\tc\nb\n");
        assert_eq!(e("1│a\n", "1│a", "1│b").unwrap(), "1│b\n");
        assert_eq!(e("a\nb", "b\n", "c\n").unwrap(), "a\nc");
        let d = dir("nomor");
        let w = |c: &str| match prepare("write", &json!({"path":"f","content":c}), &d).unwrap().action {
            Action::Write { new, .. } => new,
            _ => unreachable!(),
        };
        assert_eq!(w("1│a\n2│\n3│b\n"), "a\n\nb\n");
        for c in ["1\ta\n2\tb\n", "1│a\nb\n", "1│a\n3│b\n", "│a\n", ""] {
            assert_eq!(w(c), c);
        }
        fs::write(d.join("g"), "satu\ndua\n").unwrap();
        let o = run(prepare("read", &json!({"path":"g"}), &d).unwrap(), &d, 32768, &Cancel::default());
        assert_eq!(strip_copied(&o.text), "satu\ndua\n");
    }

    #[cfg(unix)]
    #[test]
    fn path_di_luar_dan_symlink_dijaga() {
        let d = dir("path");
        fs::create_dir(d.join("in")).unwrap();
        std::os::unix::fs::symlink("/etc", d.join("in/link")).unwrap();
        std::os::unix::fs::symlink("/tidak/ada", d.join("in/rusak")).unwrap();
        let cwd = d.join("in");
        let g = |p: &str| guarded(&cwd, &resolve(&cwd, p).unwrap());
        assert!(!g("a/b.txt"));
        assert!(g("../x"));
        assert!(g("link/passwd"));
        assert!(g("baru/../link/passwd"));
        assert!(g("baru/../../x"));
        assert!(g(".git/hooks/pre-commit"));
        assert!(g("/etc/hosts"));
        assert!(g("@/etc/hosts") && g("@link/passwd") && g("@../x"));
        assert_eq!(resolve(&cwd, "@a.txt").unwrap(), cwd.join("a.txt"));
        fs::write(cwd.join("@b"), "").unwrap();
        assert_eq!(resolve(&cwd, "@b").unwrap(), cwd.join("@b"));
        assert!(resolve(&cwd, "rusak").is_err());
    }

    #[test]
    fn path_dasar_semua_sistem() {
        let d = dir("path2");
        fs::create_dir_all(d.join("in/sub")).unwrap();
        let cwd = d.join("in");
        let g = |p: &str| guarded(&cwd, &resolve(&cwd, p).unwrap());
        assert!(!g("a.txt") && !g("sub/a.txt") && !g("./sub/../a.txt") && !g("baru/dua/a.txt"));
        assert!(g("../x") && g("sub/../../x") && g("baru/../../x"));
        assert!(g(".git/config") && g(".GIT/config") && g("sub/.git/hooks/x"));
        assert!(g(d.join("luar.txt").to_str().unwrap()));
        assert!(!g(cwd.join("abs.txt").to_str().unwrap()));
        if cfg!(windows) {
            assert!(g("C:/Windows/system.ini") && g("\\\\server\\share\\x"));
            assert!(resolve(&cwd, ".git::$INDEX_ALLOCATION/config").is_err());
        }
        assert_eq!(show(&cwd, &resolve(&cwd, "sub/a.txt").unwrap()), "sub/a.txt");
    }

    #[cfg(windows)]
    #[test]
    fn bash_windows() {
        let d = dir("bashwin");
        let o = bash("echo hai; exit 3", 20, &d, BASH_MAX, &Cancel::default()).unwrap();
        assert!(o.text.contains("hai") && o.text.contains("[exit 3]"), "{}", o.text);
        let t = Instant::now();
        assert!(bash("sleep 30", 1, &d, BASH_MAX, &Cancel::default()).unwrap().summary.contains("batas"));
        assert!(t.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn tulis_ditolak_bila_file_berubah() {
        let d = dir("toctou");
        fs::write(d.join("f"), "satu").unwrap();
        let p = prepare("edit", &json!({"path":"f","old":"satu","new":"dua"}), &d).unwrap();
        fs::write(d.join("f"), "lain").unwrap();
        assert!(!run(p, &d, 32768, &Cancel::default()).ok);
        assert_eq!(fs::read_to_string(d.join("f")).unwrap(), "lain");
    }

    #[test]
    fn diff_tidak_panik() {
        for (a, b) in [("", "a"), ("a", ""), ("a\na", "a"), ("a", "a\na"), ("x\ny\nz", "x\nq\nz"), ("a\n", "a")] {
            diff(a, b);
        }
        let d: String = diff("x\ny\nz", "x\nq\nz").iter().map(|t| t.0).collect();
        assert_eq!(d, " -+ ");
    }

    #[cfg(unix)]
    #[test]
    fn bash_exit_timeout_latar_batal() {
        let d = dir("bash");
        let c = Cancel::default();
        let o = bash("echo hai; echo err >&2; exit 3", 5, &d, BASH_MAX, &c).unwrap();
        assert!(o.text.contains("hai") && o.text.contains("err") && o.text.contains("[exit 3]"));
        let t = Instant::now();
        assert!(bash("sleep 20 & sleep 20", 1, &d, BASH_MAX, &c).unwrap().summary.contains("batas"));
        assert!(bash("sleep 3 & echo ok", 5, &d, BASH_MAX, &c).unwrap().text.contains("ok"));
        assert!(t.elapsed() < Duration::from_secs(3));
        let c = Arc::new(Cancel::default());
        let c2 = c.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            c2.cancel();
        });
        let t = Instant::now();
        assert_eq!(bash("sleep 20", 30, &d, BASH_MAX, &c).unwrap().summary, "dibatalkan");
        assert!(t.elapsed() < Duration::from_secs(2));
    }

    #[cfg(unix)]
    #[test]
    fn lewat_batas_jadi_job_tanpa_batas_ditunggu() {
        let d = dir("job");
        let c = Cancel::default();
        let o = bash_jobs("sleep 2; echo beres", 1, &d, BASH_MAX, &c, true).unwrap();
        assert!(o.ok && o.text.contains("continues in the background as job") && o.summary.contains("dipindah ke latar"), "{}", o.text);
        let w = crate::job::run("wait", 0, 0, &c);
        assert!(w.text.contains("finished") && w.text.contains("beres"), "{}", w.text);
        let o = bash_jobs("sleep 1.2; echo tanpa-batas", 0, &d, BASH_MAX, &c, true).unwrap();
        assert!(o.ok && o.text.contains("tanpa-batas"), "{}", o.text);
    }

    #[test]
    fn file_rahasia_ditanya() {
        let d = dir("rahasia");
        for f in [".env", "kunci.pem", "a.txt", ".env.example"] {
            fs::write(d.join(f), "x").unwrap();
        }
        let g = |t: &str, p: &str| prepare(t, &json!({"path":p,"pattern":"x","content":"y"}), &d).unwrap().guarded;
        for t in ["read", "grep", "write"] {
            assert!(g(t, ".env") && g(t, "kunci.pem") && !g(t, "a.txt") && !g(t, ".env.example"), "{t}");
        }
        assert!(secret(".ENV.local") && secret("ID_RSA") && !secret("environment.rs") && !secret("monkey.rs"));
        let o = run(prepare("grep", &json!({"pattern":"x"}), &d).unwrap(), &d, 32768, &Cancel::default());
        assert_eq!(o.text, "a.txt:1: x\n");
    }

    #[test]
    fn script_python_dan_node_tanpa_ekspansi_shell() {
        let d = dir("script");
        fs::write(d.join("a.py"), "def lama(): pass\nlama()\n").unwrap();
        fs::write(d.join("b.py"), "from a import lama\n").unwrap();
        let c = Cancel::default();
        // `$HOME`, backtick, kutip, dan baris yang mirip penutup heredoc tidak boleh disentuh shell.
        let code = "import pathlib\nfor f in sorted(pathlib.Path('.').glob('*.py')):\n    t = f.read_text()\n    f.write_text(t.replace('lama', 'baru'))\n    print(f, \"$HOME `x` 'q'\")\nEOF\n";
        let code = code.replace("EOF\n", "# EOF\n");
        let p = prepare("script", &json!({"code": code}), &d).unwrap();
        assert_eq!(p.title, "script python (6 baris)");
        let o = run(p, &d, 32_768, &c);
        assert!(o.ok && o.text.contains("a.py $HOME `x` 'q'") && o.text.contains("b.py"), "{}", o.text);
        // Windows: Python menulis CRLF; dikembalikan ke LF oleh agent (`keep_lf`), bukan di sini.
        assert_eq!(fs::read_to_string(d.join("a.py")).unwrap().replace("\r\n", "\n"), "def baru(): pass\nbaru()\n");
        let o = run(prepare("script", &json!({"code": "raise SystemExit('gagal di sini')"}), &d).unwrap(), &d, 32_768, &c);
        assert!(!o.ok && o.text.contains("gagal di sini"), "{}", o.text);
        if std::process::Command::new("node").arg("-v").output().is_ok() {
            let o = run(prepare("script", &json!({"lang": "js", "code": "const fs = require('fs'); console.log(fs.readFileSync('b.py', 'utf8').trim())"}), &d).unwrap(), &d, 32_768, &c);
            assert!(o.ok && o.text.contains("from a import baru"), "{}", o.text);
        }
        assert!(prepare("script", &json!({"code": "x", "lang": "ruby"}), &d).is_err());
        assert!(prepare("script", &json!({"code": "  "}), &d).is_err());
    }

    #[test]
    fn grep_izin_dan_argumen() {
        let d = dir("grepizin");
        fs::create_dir(d.join("in")).unwrap();
        fs::write(d.join("in/a.txt"), "halo").unwrap();
        let cwd = d.join("in");
        let p = |v: Value| prepare("grep", &v, &cwd);
        assert!(!p(json!({"pattern":"x"})).unwrap().guarded);
        assert!(!p(json!({"pattern":"x","path":"a.txt"})).unwrap().guarded);
        assert!(p(json!({"pattern":"x","path":".."})).unwrap().guarded);
        assert!(p(json!({})).is_err() && p(json!({"pattern":"x","path":"tak-ada"})).is_err());
        let o = run(p(json!({"pattern":"HALO","ignore_case":true})).unwrap(), &cwd, 32768, &Cancel::default());
        assert_eq!((o.text.as_str(), o.summary.as_str()), ("a.txt:1: halo\n", "1 hasil di 1 file"));
        let o = run(p(json!({"pattern":"nihil"})).unwrap(), &cwd, 32768, &Cancel::default());
        assert!(o.ok && o.text.contains("tidak ada"));
    }

    #[test]
    fn hasil_mengikuti_context() {
        let d = dir("ctx");
        fs::write(d.join("f"), "0123456789\n".repeat(3000)).unwrap();
        let r = |ctx| run(prepare("read", &json!({"path":"f","limit":2000}), &d).unwrap(), &d, ctx, &Cancel::default()).text.len();
        assert!(r(8192) < 6_500 && r(4096) < 3_500 && r(131072) > 12_000);
        let o = run(prepare("bash", &json!({"command":"seq 1 9999"}), &d).unwrap(), &d, 4096, &Cancel::default());
        assert!(o.text.len() < 3_300);
    }

    #[test]
    fn output_besar_dipotong() {
        let d = dir("besar");
        let o = bash("seq 1 200000", 20, &d, BASH_MAX, &Cancel::default()).unwrap();
        assert!(o.text.len() < BASH_MAX + 200 && o.text.contains("dipotong"));
        assert!(o.text.starts_with("1\n") && o.text.contains("200000"));
    }
}
