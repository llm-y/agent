//! Hook proyek bergaya Claude Code (`.claude/settings.json`), agar metodologi yang dipasang untuk Claude Code (AI-DLC:
//! `aidlc config --harness claude`) berjalan di llmy tanpa penyesuaian. Usul pengguna 2026-12-24.
//!
//! Yang dibaca dari `settings.json` dan `settings.local.json`: `hooks` (tipe `command`), `env`, `disableAllHooks`, dan entri `Bash(...)`
//! di `permissions.allow`/`deny`. Hook menjalankan perintah apa pun dari repo, jadi tidak ada yang jalan sebelum pengguna memercayai isinya:
//! persetujuan disimpan per folder + SHA-256 isi (`<state>/hooks.json`), isi berubah = ditanya lagi. Keputusan "allow" dari hook tidak
//! pernah melewati izin llmy; hook hanya bisa menolak, meminta ditanya, mengubah masukan, atau menambah konteks.

use crate::cancel::Cancel;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Batas bawaan Claude Code untuk hook tanpa `timeout`.
const TIMEOUT: u64 = 60;
/// Konteks dari satu peristiwa hook yang diteruskan ke model.
const CONTEXT_MAX: usize = 32 * 1024;

#[derive(Clone, Debug, PartialEq)]
struct Hook {
    event: String,
    matcher: String,
    command: String,
    timeout: u64,
}

#[derive(Clone, Debug)]
pub struct Hooks {
    /// Folder yang memuat `.claude/` (CLAUDE_PROJECT_DIR).
    pub root: PathBuf,
    pub hash: String,
    list: Vec<Hook>,
    env: Vec<(String, String)>,
    /// Awalan `Bash(x *)` dan perintah persis `Bash(x)`.
    pub allow: Vec<String>,
    pub exact: Vec<String>,
    pub deny: Vec<String>,
    pub session: String,
}

/// Gabungan hasil semua hook untuk satu peristiwa.
#[derive(Default, Debug)]
pub struct Out {
    /// Exit 2, `decision: block`, atau `permissionDecision: deny`.
    pub block: Option<String>,
    /// `continue: false`: giliran dihentikan.
    pub halt: Option<String>,
    /// `permissionDecision: ask`: pengguna ditanya walau izin sudah diberikan.
    pub ask: bool,
    pub context: String,
    /// `updatedInput` (nama argumen Claude Code).
    pub input: Option<Value>,
    /// Untuk pengguna: `systemMessage`, hook yang gagal.
    pub notes: Vec<String>,
}

/// Env untuk `bash` selama hook dipercaya: mesin yang dipanggil model harus mengenali sesi yang sama dengan hook.
static SHELL_ENV: Mutex<Vec<(String, String)>> = Mutex::new(vec![]);
static FORCED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn shell_env() -> Vec<(String, String)> {
    SHELL_ENV.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub fn clear_env() {
    SHELL_ENV.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// `--hooks`: percaya hook proyek untuk run ini.
pub fn force() {
    FORCED.store(true, std::sync::atomic::Ordering::Relaxed);
}

pub fn forced() -> bool {
    FORCED.load(std::sync::atomic::Ordering::Relaxed) || crate::provider::env("LLMY_HOOKS").as_deref() == Some("on")
}

/// Hook proyek ini; None bila tidak ada atau `LLMY_HOOKS=off`.
pub fn load(cwd: &Path) -> Option<Hooks> {
    if crate::provider::env("LLMY_HOOKS").as_deref() == Some("off") {
        return None;
    }
    let top = crate::rules::top(cwd);
    let root = cwd.ancestors().take_while(|d| d.starts_with(top)).find(|d| {
        ["settings.json", "settings.local.json"].iter().any(|f| d.join(".claude").join(f).is_file())
    })?;
    let read = |f: &str| std::fs::read_to_string(root.join(".claude").join(f)).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
    parse(root, &[read("settings.json"), read("settings.local.json")].into_iter().flatten().collect::<Vec<_>>())
}

fn parse(root: &Path, files: &[Value]) -> Option<Hooks> {
    if files.iter().any(|v| v["disableAllHooks"] == true) {
        return None;
    }
    let mut h = Hooks {
        root: root.to_path_buf(), hash: String::new(), list: vec![], env: vec![], allow: vec![], exact: vec![], deny: vec![], session: String::new(),
    };
    for v in files {
        for (event, groups) in v["hooks"].as_object().into_iter().flatten() {
            for g in groups.as_array().into_iter().flatten() {
                for k in g["hooks"].as_array().into_iter().flatten() {
                    let Some(c) = k["command"].as_str().filter(|c| !c.trim().is_empty() && k["type"].as_str().unwrap_or("command") == "command") else { continue };
                    let n = Hook {
                        event: event.clone(),
                        matcher: g["matcher"].as_str().unwrap_or("").to_string(),
                        command: c.to_string(),
                        timeout: k["timeout"].as_u64().unwrap_or(TIMEOUT).max(1),
                    };
                    if !h.list.contains(&n) {
                        h.list.push(n);
                    }
                }
            }
        }
        for (k, x) in v["env"].as_object().into_iter().flatten() {
            if let Some(x) = x.as_str() {
                h.env.retain(|(o, _)| o != k);
                h.env.push((k.clone(), x.to_string()));
            }
        }
        for r in v["permissions"]["allow"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            match bash_rule(r) {
                Some((c, true)) => h.allow.push(c),
                Some((c, false)) => h.exact.push(c),
                None => {}
            }
        }
        // Larangan persis pun dijadikan awalan: lebih ketat, tidak pernah lebih longgar.
        h.deny.extend(v["permissions"]["deny"].as_array().into_iter().flatten().filter_map(Value::as_str).filter_map(bash_rule).map(|x| x.0));
    }
    if h.list.is_empty() {
        return None;
    }
    let text = format!("{:?}\n{:?}\n{:?}\n{:?}\n{:?}", h.list, h.env, h.allow, h.exact, h.deny);
    h.hash = crate::update::hex(&crate::update::sha256(text.as_bytes()));
    Some(h)
}

/// `Bash(x *)`/`Bash(x:*)` -> (x, awalan); `Bash(x)` -> (x, persis). `Bash`, `Bash(*)`, dan pola dengan `*` di tengah tidak diambil.
fn bash_rule(r: &str) -> Option<(String, bool)> {
    let x = r.trim().strip_prefix("Bash(")?.strip_suffix(')')?.trim();
    let (c, wide) = match x.strip_suffix(":*").or_else(|| x.strip_suffix(" *")) {
        Some(c) => (c.trim(), true),
        None => (x, false),
    };
    (!c.is_empty() && !c.contains('*')).then(|| (c.to_string(), wide))
}

// ---- kepercayaan ----

fn trust_file() -> Option<PathBuf> {
    crate::sys::state_dir().map(|d| d.join("hooks.json"))
}

fn trust_map() -> Value {
    trust_file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str(&t).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}))
}

impl Hooks {
    fn key(&self) -> String {
        std::fs::canonicalize(&self.root).unwrap_or_else(|_| self.root.clone()).to_string_lossy().to_string()
    }

    pub fn trusted(&self) -> bool {
        forced() || trust_map()[self.key()] == self.hash.as_str()
    }

    pub fn trust(&self) -> Result<(), String> {
        let f = trust_file().ok_or("folder state tidak ditemukan")?;
        let mut m = trust_map();
        m[self.key()] = json!(self.hash);
        let e = |e: std::io::Error| e.to_string();
        crate::sys::private_dir(f.parent().unwrap_or(&f)).map_err(e)?;
        let tmp = f.with_extension(format!("part-{}", std::process::id()));
        crate::sys::private_file(&tmp).map_err(e)?.write_all(m.to_string().as_bytes()).map_err(e)?;
        std::fs::rename(&tmp, &f).map_err(e)
    }

    /// Isi lengkap yang disetujui pengguna.
    pub fn describe(&self) -> String {
        let mut cmds: Vec<(&str, Vec<&str>)> = vec![];
        for h in &self.list {
            match cmds.iter_mut().find(|(c, _)| *c == h.command) {
                Some((_, ev)) if !ev.contains(&h.event.as_str()) => ev.push(&h.event),
                Some(_) => {}
                None => cmds.push((&h.command, vec![&h.event])),
            }
        }
        let mut s = format!("Proyek ini punya hook di {}/.claude (perintah yang dijalankan otomatis, tanpa ditanya satu per satu):", self.root.display());
        for (c, ev) in cmds {
            s += &format!("\n  {c}  [{}]", ev.join(", "));
        }
        if !self.env.is_empty() {
            s += &format!("\nVariabel: {}", self.env.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(", "));
        }
        let ok: Vec<String> = self.allow.iter().map(|c| format!("{c} …")).chain(self.exact.iter().cloned()).collect();
        if !ok.is_empty() {
            s += &format!("\nPerintah bash yang tidak lagi ditanya: {}", ok.join(", "));
        }
        s
    }

    /// Env `bash` mengikuti sesi ini.
    pub fn export(&self) {
        *SHELL_ENV.lock().unwrap_or_else(|e| e.into_inner()) = self.vars();
    }

    fn vars(&self) -> Vec<(String, String)> {
        let mut v = self.env.clone();
        v.push(("CLAUDE_PROJECT_DIR".into(), plain(&self.root)));
        v.push(("CLAUDE_CODE_SESSION_ID".into(), self.session.clone()));
        v.push(("CLAUDECODE".into(), "1".into()));
        v
    }

    /// Jalankan semua hook yang cocok bersamaan (seperti Claude Code). `subject`: nama tool, sumber sesi, atau jenis agen.
    pub fn fire(&self, event: &str, subject: &str, mut payload: Value, cancel: &Cancel) -> Out {
        let mut cmds: Vec<&Hook> = vec![];
        for h in self.list.iter().filter(|h| h.event == event && matches(&h.matcher, subject)) {
            if !cmds.iter().any(|c| c.command == h.command) {
                cmds.push(h);
            }
        }
        let mut out = Out::default();
        if cmds.is_empty() {
            return out;
        }
        payload["hook_event_name"] = json!(event);
        payload["session_id"] = json!(self.session);
        payload["cwd"] = json!(plain(&self.root));
        payload["permission_mode"] = json!("default");
        let (text, vars) = (payload.to_string(), self.vars());
        let res: Vec<(i32, String, String)> = std::thread::scope(|s| {
            let hs: Vec<_> = cmds.iter().map(|h| s.spawn(|| run(h, &self.root, &vars, &text, cancel))).collect();
            hs.into_iter().map(|h| h.join().unwrap_or((1, String::new(), "thread hook gagal".into()))).collect()
        });
        for (h, (code, stdout, stderr)) in cmds.iter().zip(res) {
            merge(&mut out, event, &h.command, code, &stdout, &stderr);
        }
        if out.context.len() > CONTEXT_MAX {
            out.context.truncate(out.context.floor_char_boundary(CONTEXT_MAX));
            out.context += "\n[cut]";
        }
        out
    }
}

fn merge(out: &mut Out, event: &str, cmd: &str, code: i32, stdout: &str, stderr: &str) {
    let mut add = |t: &str| {
        if !t.trim().is_empty() {
            if !out.context.is_empty() {
                out.context.push_str("\n\n");
            }
            out.context.push_str(t.trim());
        }
    };
    match code {
        0 => {}
        2 => {
            let why = if stderr.trim().is_empty() { format!("hook `{cmd}` refused this") } else { stderr.trim().to_string() };
            out.block.get_or_insert(why);
            return;
        }
        n => {
            let l = stderr.lines().find(|l| !l.trim().is_empty()).unwrap_or("").chars().take(200).collect::<String>();
            out.notes.push(format!("Hook {event} gagal (exit {n}): {cmd}{}{l}", if l.is_empty() { "" } else { " · " }));
            return;
        }
    }
    let t = stdout.trim();
    let Some(v) = t.starts_with('{').then(|| serde_json::from_str::<Value>(t).ok()).flatten() else {
        if matches!(event, "SessionStart" | "UserPromptSubmit") {
            add(t);
        }
        return;
    };
    let hs = &v["hookSpecificOutput"];
    add(hs["additionalContext"].as_str().unwrap_or(""));
    let why = |a: &Value| a.as_str().filter(|s| !s.trim().is_empty()).unwrap_or("refused by a project hook").to_string();
    if v["decision"] == "block" {
        out.block.get_or_insert(why(&v["reason"]));
    }
    match hs["permissionDecision"].as_str() {
        Some("deny") => {
            out.block.get_or_insert(why(&hs["permissionDecisionReason"]));
        }
        Some("ask") => out.ask = true,
        _ => {}
    }
    if v["continue"] == false {
        out.halt.get_or_insert(why(&v["stopReason"]));
    }
    if hs["updatedInput"].is_object() {
        out.input = Some(hs["updatedInput"].clone());
    }
    if let Some(m) = v["systemMessage"].as_str().filter(|m| !m.trim().is_empty()) {
        out.notes.push(m.trim().to_string());
    }
}

/// Kosong atau `*` = semua; selain itu regex atas seluruh nama. Regex rusak = hook dijalankan (penjaga jangan hilang diam-diam).
fn matches(m: &str, subject: &str) -> bool {
    m.is_empty() || m == "*" || regex_lite::Regex::new(&format!("^(?:{m})$")).map_or(true, |r| r.is_match(subject))
}

fn run(h: &Hook, root: &Path, vars: &[(String, String)], payload: &str, cancel: &Cancel) -> (i32, String, String) {
    let mut c = crate::sys::shell();
    c.arg("-c").arg(&h.command).current_dir(root).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    crate::tools::clean_env(&mut c);
    c.envs(vars.iter().map(|(k, v)| (k, v)));
    let mut child = match c.spawn() {
        Ok(c) => c,
        Err(e) => return (1, String::new(), e.to_string()),
    };
    // Hook boleh tidak membaca stdin: galat tulis diabaikan, dan penulisan tidak menahan pembacaan keluaran.
    if let Some(mut i) = child.stdin.take() {
        let p = payload.to_string();
        std::thread::spawn(move || {
            let _ = i.write_all(p.as_bytes());
        });
    }
    let read = |r: Option<Box<dyn Read + Send>>| {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut b = vec![];
            if let Some(r) = r {
                let _ = r.take(1 << 20).read_to_end(&mut b);
            }
            let _ = tx.send(String::from_utf8_lossy(&b).to_string());
        });
        rx
    };
    let so = read(child.stdout.take().map(|x| Box::new(x) as Box<dyn Read + Send>));
    let se = read(child.stderr.take().map(|x| Box::new(x) as Box<dyn Read + Send>));
    let t0 = Instant::now();
    let code = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s.code().unwrap_or(1),
            Ok(None) => {}
            Err(_) => break 1,
        }
        let late = t0.elapsed() > Duration::from_secs(h.timeout);
        if late || cancel.is_set() {
            crate::sys::kill_tree(child.id());
            let _ = child.wait();
            return (1, String::new(), if late { format!("melewati {} dtk", h.timeout) } else { "dibatalkan".into() });
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    // Anak yang ditinggal hook bisa tetap memegang pipa: jangan ditunggu selamanya.
    let w = Duration::from_secs(1);
    (code, so.recv_timeout(w).unwrap_or_default(), se.recv_timeout(w).unwrap_or_default())
}

// ---- nama dan argumen tool: llmy <-> Claude Code ----

/// Untuk skill yang ditulis bagi Claude Code: nama tool di instruksinya -> tool llmy.
pub const NAMES: &str = "[llmy: these instructions were written for Claude Code. Tool names in them mean your tools: Bash = bash, Read = read, \
    Write = write, Edit = edit, Grep = grep, Glob = grep with glob, LS = ls, Task/Agent = task (subagent_type = agent), AskUserQuestion = ask \
    (one question per call, exact option labels; an \"own answer\" choice is always added), Skill = skill. Tools that do not exist here \
    (TodoWrite, TaskCreate, TaskUpdate) are optional: skip them.]";

/// Model yang meniru nama tool Claude Code: diterjemahkan, bukan ditolak.
pub fn native(name: &str, args: &Value) -> Option<(&'static str, Value)> {
    let n = match name {
        "Bash" => "bash",
        "Read" => "read",
        "Write" => "write",
        "Edit" | "MultiEdit" => "edit",
        "Grep" | "Glob" => "grep",
        "LS" => "ls",
        "Task" | "Agent" => "task",
        "AskUserQuestion" => "ask",
        "Skill" => "skill",
        _ => return None,
    };
    let mut a = back(n, args, &json!({}));
    if name == "Glob" && let Some(o) = a.as_object_mut() && let Some(p) = o.remove("pattern") {
        o.insert("glob".into(), p);
    }
    Some((n, a))
}

const PAIRS: [(&str, &str, &str); 11] = [
    ("read", "path", "file_path"),
    ("head", "path", "file_path"),
    ("tail", "path", "file_path"),
    ("write", "path", "file_path"),
    ("edit", "path", "file_path"),
    ("edit", "old", "old_string"),
    ("edit", "new", "new_string"),
    ("task", "task", "prompt"),
    ("task", "agent", "subagent_type"),
    ("skill", "name", "skill"),
    ("script", "code", "command"),
];

/// Argumen Claude Code -> argumen llmy, di atas argumen asli.
pub fn back(tool: &str, input: &Value, orig: &Value) -> Value {
    let mut a = orig.as_object().cloned().unwrap_or_default();
    for (k, v) in input.as_object().into_iter().flatten() {
        let k2 = PAIRS.iter().find(|(t, _, c)| *t == tool && c == k).map_or(k.as_str(), |p| p.1);
        a.insert(k2.to_string(), v.clone());
    }
    if let Some(e) = a.get_mut("edits").and_then(Value::as_array_mut) {
        for x in e.iter_mut().filter(|x| x.is_object()) {
            *x = json!({"old": x.get("old").or(x.get("old_string")), "new": x.get("new").or(x.get("new_string")), "replace_all": x["replace_all"] == true});
        }
    }
    Value::Object(a)
}

/// Path seperti yang dikirim Claude Code: tanpa awalan `\\?\` hasil canonicalize di Windows (uji rilis v0.74.0: hook menerima
/// `\\?\D:\...`, tidak cocok dengan path yang dihitungnya sendiri).
fn plain(p: &Path) -> String {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\UNC\") {
        Some(r) => format!(r"\\{r}"),
        None => s.strip_prefix(r"\\?\").unwrap_or(&s).to_string(),
    }
}

/// Nama dan masukan tool ini seperti yang dilihat hook Claude Code.
pub fn claude(tool: &str, args: &Value, cwd: &Path) -> (String, Value) {
    let name = match tool {
        "bash" | "script" => "Bash",
        "read" | "head" | "tail" => "Read",
        "write" => "Write",
        "edit" => "Edit",
        "grep" => "Grep",
        "ls" => "LS",
        "task" => "Task",
        "ask" => "AskUserQuestion",
        "skill" => "Skill",
        t => return (t.to_string(), args.clone()),
    };
    if tool == "ask" {
        let q = if args["questions"].is_array() { args["questions"].clone() } else { json!([question(args)]) };
        return (name.into(), json!({"questions": q}));
    }
    let mut a = serde_json::Map::new();
    for (k, v) in args.as_object().into_iter().flatten() {
        let k2 = PAIRS.iter().find(|(t, l, _)| *t == tool && l == k).map_or(k.as_str(), |p| p.2);
        let abs = (k == "path").then(|| v.as_str().and_then(|p| crate::tools::resolve(cwd, p).ok())).flatten();
        a.insert(k2.to_string(), abs.map_or_else(|| v.clone(), |p| json!(plain(&p))));
    }
    if tool == "edit" && let Some(e) = args["edits"].as_array() {
        let e: Vec<Value> = e.iter().map(|x| json!({"old_string": x["old"], "new_string": x["new"], "replace_all": x["replace_all"] == true})).collect();
        if let Some(f) = e.first() {
            a.entry("old_string").or_insert(f["old_string"].clone());
            a.entry("new_string").or_insert(f["new_string"].clone());
        }
        a.insert("edits".into(), json!(e));
    }
    (name.into(), Value::Object(a))
}

/// Satu pertanyaan `ask` dalam bentuk AskUserQuestion.
pub fn question(a: &Value) -> Value {
    let ops: Vec<Value> = crate::tools::ask_options(&a["options"]).into_iter().map(|(l, d)| json!({"label": l, "description": d})).collect();
    json!({"question": a["question"].as_str().unwrap_or("").trim(), "header": a["header"].as_str().unwrap_or(""), "multiSelect": a["multiSelect"] == true, "options": ops})
}

/// `tool_response` untuk PostToolUse.
pub fn response(name: &str, input: &Value, text: &str) -> Value {
    match name {
        "Bash" => json!({"stdout": text, "stderr": "", "interrupted": false}),
        "Write" | "Edit" => json!({"filePath": input["file_path"], "success": true}),
        "Task" => json!({"status": "completed", "content": [{"type": "text", "text": text}]}),
        _ => json!({"content": text}),
    }
}

// ---- sub-agent bernama (`.claude/agents/*.md`) ----

static AGENTS: Mutex<Vec<(String, String)>> = Mutex::new(vec![]);

/// Persona sub-agent proyek: (nama, isi tanpa frontmatter). Dibaca bersama skill (`skills::init`).
pub fn load_agents(cwd: &Path) {
    let top = crate::rules::top(cwd);
    let mut v = vec![];
    let mut files: Vec<PathBuf> = std::fs::read_dir(top.join(".claude/agents")).into_iter().flatten().flatten().map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "md") && std::fs::canonicalize(p).is_ok_and(|r| std::fs::canonicalize(top).is_ok_and(|t| r.starts_with(t))))
        .collect();
    files.sort();
    for t in files.iter().take(60).filter_map(|p| std::fs::read_to_string(p).ok()) {
        if let Some((n, _)) = crate::skills::meta(&t).filter(|(n, _)| crate::skills::valid_name(n)) {
            v.push((n, crate::skills::body(&t).to_string()));
        }
    }
    *AGENTS.lock().unwrap_or_else(|e| e.into_inner()) = v;
}

pub fn agent_names() -> Vec<String> {
    AGENTS.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|a| a.0.clone()).collect()
}

pub fn agent(name: &str) -> Option<String> {
    AGENTS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|a| a.0 == name).map(|a| a.1.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn hooks(root: &Path, list: Value) -> Hooks {
        let mut h = parse(root, &[json!({"hooks": list, "env": {"WARNA": "biru"}})]).unwrap();
        h.session = "s1".into();
        h
    }

    #[test]
    fn matcher_seperti_claude_code() {
        assert!(matches("", "Bash") && matches("*", "Bash") && matches("Task|Agent", "Task") && matches("mcp__.*", "mcp__x"));
        assert!(!matches("Write|Edit", "MultiEdit") && !matches("Read", "ReadX"));
        assert!(matches("(", "Bash"), "regex rusak tidak mematikan penjaga");
    }

    #[test]
    fn izin_bash_dari_settings() {
        assert_eq!(bash_rule("Bash(aidlc engine *)"), Some(("aidlc engine".into(), true)));
        assert_eq!(bash_rule("Bash(npm run:*)"), Some(("npm run".into(), true)));
        assert_eq!(bash_rule("Bash(aidlc version)"), Some(("aidlc version".into(), false)));
        for r in ["Bash", "Bash(*)", "Bash( *)", "Bash(git * main)", "Edit(/**)"] {
            assert_eq!(bash_rule(r), None, "{r}");
        }
    }

    #[test]
    fn hash_mengikuti_isi_hook() {
        let p = |c: &str, e: &str| parse(Path::new("/x"), &[json!({"hooks": {"Stop": [{"hooks": [{"type": "command", "command": c}]}]}, "env": {"A": e}})]).unwrap().hash;
        assert_eq!(p("a", "1"), p("a", "1"));
        assert_ne!(p("a", "1"), p("b", "1"));
        assert_ne!(p("a", "1"), p("a", "2"));
        assert!(parse(Path::new("/x"), &[json!({"env": {"A": "1"}})]).is_none(), "tanpa hook tidak ada yang ditanya");
        assert!(parse(Path::new("/x"), &[json!({"disableAllHooks": true, "hooks": {"Stop": [{"hooks": [{"command": "a"}]}]}})]).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn protokol_keluaran_hook() {
        let d = std::env::temp_dir().join(format!("llmy-hook-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let g = |m: &str, c: &str| json!({"matcher": m, "hooks": [{"type": "command", "command": c, "timeout": 5}]});
        let h = hooks(&d, json!({
            "PreToolUse": [
                g("Bash", "cat > masuk.json; echo jangan >&2; exit 2"),
                g("Task", r#"echo '{"hookSpecificOutput":{"updatedInput":{"prompt":"baru"},"additionalContext":"aturan"}}'"#),
                g("Read", r#"echo '{"hookSpecificOutput":{"permissionDecision":"allow"}}'"#),
                g("Write", r#"echo '{"hookSpecificOutput":{"permissionDecision":"deny","permissionDecisionReason":"beku"}}'"#),
                g("Edit", "echo rusak >&2; exit 7")],
            "SessionStart": [g("", "echo \"$WARNA $CLAUDE_PROJECT_DIR $CLAUDE_CODE_SESSION_ID\"")],
            "Stop": [g("", r#"echo '{"decision":"block","reason":"lanjut"}'"#)],
            "SessionEnd": [json!({"hooks": [{"command": "sleep 30", "timeout": 1}]})]
        }));
        let c = Cancel::default();
        let o = h.fire("PreToolUse", "Bash", json!({"tool_name": "Bash"}), &c);
        assert_eq!(o.block.as_deref(), Some("jangan"));
        let v: Value = serde_json::from_str(&std::fs::read_to_string(d.join("masuk.json")).unwrap()).unwrap();
        assert_eq!((v["hook_event_name"].as_str(), v["session_id"].as_str(), v["tool_name"].as_str()), (Some("PreToolUse"), Some("s1"), Some("Bash")));
        let o = h.fire("PreToolUse", "Task", json!({}), &c);
        assert_eq!((o.input.unwrap()["prompt"].as_str(), o.context.as_str()), (Some("baru"), "aturan"));
        let o = h.fire("PreToolUse", "Read", json!({}), &c);
        assert!(o.block.is_none() && !o.ask);
        assert_eq!(h.fire("PreToolUse", "Write", json!({}), &c).block.as_deref(), Some("beku"));
        let o = h.fire("PreToolUse", "Edit", json!({}), &c);
        assert!(o.block.is_none() && o.notes[0].contains("exit 7") && o.notes[0].contains("rusak"));
        assert_eq!(h.fire("SessionStart", "startup", json!({}), &c).context, format!("biru {} s1", d.display()));
        assert_eq!(h.fire("Stop", "", json!({}), &c).block.as_deref(), Some("lanjut"));
        let t = Instant::now();
        assert!(h.fire("SessionEnd", "", json!({}), &c).notes[0].contains("melewati 1 dtk") && t.elapsed().as_secs() < 5);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn path_windows_tanpa_awalan() {
        assert_eq!(plain(Path::new(r"\\?\D:\a\b.rs")), r"D:\a\b.rs");
        assert_eq!(plain(Path::new(r"\\?\UNC\srv\x")), r"\\srv\x");
        assert_eq!(plain(Path::new("/a/b")), "/a/b");
    }

    #[test]
    fn nama_dan_argumen_dua_arah() {
        let d = std::env::current_dir().unwrap();
        let (n, i) = claude("edit", &json!({"path": "a.rs", "edits": [{"old": "x", "new": "y"}]}), &d);
        assert_eq!((n.as_str(), i["old_string"].as_str(), i["file_path"].as_str()), ("Edit", Some("x"), Some(d.join("a.rs").to_string_lossy().as_ref())));
        let (n, i) = claude("task", &json!({"task": "kerjakan", "agent": "arsitek"}), &d);
        assert_eq!((n.as_str(), i["subagent_type"].as_str(), i["prompt"].as_str()), ("Task", Some("arsitek"), Some("kerjakan")));
        assert_eq!(back("task", &json!({"prompt": "baru"}), &json!({"task": "lama", "agent": "arsitek"})), json!({"task": "baru", "agent": "arsitek"}));
        let (n, i) = claude("ask", &json!({"question": "Q?", "options": ["A", {"label": "B", "description": "b"}]}), &d);
        assert_eq!((n.as_str(), i["questions"][0]["options"][1]["label"].as_str()), ("AskUserQuestion", Some("B")));
        assert_eq!(native("Glob", &json!({"pattern": "*.rs"})), Some(("grep", json!({"glob": "*.rs"}))));
        assert_eq!(native("Read", &json!({"file_path": "a"})), Some(("read", json!({"path": "a"}))));
        assert_eq!(native("bash", &json!({})), None);
    }
}
