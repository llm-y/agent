//! Git sebagai bagian harness (2026-11-28): setiap folder kerja adalah repo git. Bila belum, llmy menjalankan
//! `git init` (kecuali di `$HOME` atau `/`). Snapshot memakai repo yang sama tanpa menyentuh milik pengguna:
//! index sementara (`GIT_INDEX_FILE`), `write-tree`, `commit-tree`, lalu `update-ref refs/llmy/<sesi>`. Branch,
//! HEAD, index, `git log`, dan hook pengguna tidak berubah; `git log refs/llmy/<sesi>` menampilkan langkah llmy.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Batas file baru/berubah per snapshot (laporan pengguna 2026-12-06: snapshot menyalin semua file yang tidak di-ignore ke `.git`;
/// folder 268 MB -> `.git` 268 MB pada giliran pertama, video 200 MB yang dibuat ulang +191 MB per giliran). `LLMY_SNAP_MAX` (MB).
pub fn file_max() -> u64 {
    crate::provider::env("LLMY_SNAP_MAX").and_then(|v| v.parse::<u64>().ok()).unwrap_or(10) << 20
}

/// File yang tidak ikut snapshot dari calon (path, ukuran): lebih besar dari `max`, atau melewati anggaran isi baru 10x `max`
/// (file terkecil didahulukan). Hasil: path yang dibuang dan jumlah bytenya.
pub fn too_big(mut c: Vec<(PathBuf, u64)>, max: u64) -> (Vec<PathBuf>, u64) {
    c.sort();
    c.dedup();
    c.sort_by_key(|x| x.1);
    let (mut used, mut out, mut bytes) = (0u64, vec![], 0u64);
    for (p, n) in c {
        if n > max || used + n > max * 10 {
            bytes += n;
            out.push(p);
        } else {
            used += n;
        }
    }
    (out, bytes)
}

/// Snapshot sesi lain yang lebih tua dari ini dihapus saat repo dibuka; paling banyak `KEEP` sesi disimpan.
const KEEP_DAYS: u64 = 14;
const KEEP: usize = 30;

/// Ref sesi lama yang dihapus: (nama, waktu commit ujung). Yang lebih tua dari `KEEP_DAYS`, dan di luar `KEEP` terbaru.
fn stale(mut refs: Vec<(String, u64)>, current: &str, now: u64) -> Vec<String> {
    refs.retain(|r| r.0 != current);
    refs.sort_by_key(|r| std::cmp::Reverse(r.1));
    refs.into_iter().enumerate().filter(|(i, r)| *i + 1 >= KEEP || now.saturating_sub(r.1) > KEEP_DAYS * 86_400).map(|(_, r)| r.0).collect()
}

/// Folder build yang tidak ikut snapshot walau tidak ada di `.gitignore`.
const SKIP: [&str; 8] = ["target", "node_modules", "__pycache__", ".venv", "venv", "dist", "build", ".pytest_cache"];

pub struct Repo {
    pub root: PathBuf,
    git_dir: PathBuf,
    /// `refs/llmy/<sesi>`.
    pub reff: String,
    /// Snapshot pertama sesi (isi asli sebelum llmy mengubah apa pun).
    pub base: Option<String>,
    last: Option<String>,
    /// Snapshot dengan uji lulus terbanyak: (lulus, gagal, commit).
    pub best: Option<(usize, usize, String)>,
    /// Skor uji terakhir yang terlihat.
    pub now: Option<(usize, usize)>,
    /// Folder state llmy (sesi, metrik) bila berada di dalam repo: tidak ikut snapshot.
    skip: Option<String>,
    /// Mesin gitoxide (tanpa program `git`), bukan git CLI.
    pub gix: bool,
    cache: crate::gitx::Cache,
    /// File yang tidak ikut snapshot terakhir karena besar: (jumlah, byte).
    pub big: Option<(usize, u64)>,
}

/// Mesin git: `LLMY_GIT_ENGINE=gix|cli`; bawaan git CLI bila terpasang, selain itu gitoxide di dalam llmy.
pub fn use_gix() -> bool {
    match std::env::var("LLMY_GIT_ENGINE").as_deref() {
        Ok("gix") => true,
        Ok("cli") => false,
        _ => git(Path::new("."), &["--version"], &[]).is_err(),
    }
}

fn git(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Result<String, String> {
    let mut c = Command::new("git");
    c.args(["-c", "core.quotepath=off"]).args(args).current_dir(dir).stdin(Stdio::null());
    for (k, v) in env {
        c.env(k, v);
    }
    let o = c.output().map_err(|e| format!("git tidak bisa dijalankan: {e}"))?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).trim_end().to_string())
    } else {
        Err(String::from_utf8_lossy(&o.stderr).trim().to_string())
    }
}

/// `git` dengan masukan stdin.
fn git_in(dir: &Path, args: &[&str], env: &[(&str, &str)], input: &[u8]) -> Result<String, String> {
    use std::io::Write;
    let mut c = Command::new("git");
    c.args(["-c", "core.quotepath=off"]).args(args).current_dir(dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    for (k, v) in env {
        c.env(k, v);
    }
    let mut ch = c.spawn().map_err(|e| format!("git tidak bisa dijalankan: {e}"))?;
    if let Some(mut i) = ch.stdin.take() {
        let _ = i.write_all(input);
    }
    let o = ch.wait_with_output().map_err(|e| e.to_string())?;
    if o.status.success() { Ok(String::from_utf8_lossy(&o.stdout).trim_end().to_string()) } else { Err(String::from_utf8_lossy(&o.stderr).trim().to_string()) }
}

/// Pesan bila git tidak ada, dengan cara memasangnya.
pub fn missing() -> String {
    let how = if cfg!(windows) {
        "winget install --id Git.Git -e"
    } else if cfg!(target_os = "macos") {
        "xcode-select --install (atau brew install git)"
    } else {
        "sudo apt install git (atau dnf/pacman sesuai distro)"
    };
    format!("llmy membutuhkan git: snapshot, undo, dan pemeriksaan perubahan memakai git. Pasang dengan: {how}")
}

/// Program `git` ada di PATH.
pub fn cli_present() -> bool {
    git(Path::new("."), &["--version"], &[]).is_ok()
}

/// Perintah pemasang git untuk OS ini (ditampilkan ke pengguna) dan apakah butuh root (Linux).
pub fn install_plan() -> Option<(String, bool)> {
    let has = |p: &str| crate::sys::which(p).is_some();
    if cfg!(windows) {
        return has("winget").then(|| ("winget install --id Git.Git -e --silent --accept-package-agreements --accept-source-agreements".into(), false));
    }
    if cfg!(target_os = "macos") {
        return Some((if has("brew") { "brew install git" } else { "xcode-select --install" }.into(), false));
    }
    let pm = [
        ("apt-get", "apt-get update -qq && apt-get install -y -qq git"),
        ("dnf", "dnf install -y git"),
        ("yum", "yum install -y git"),
        ("pacman", "pacman -S --noconfirm git"),
        ("zypper", "zypper install -y git"),
        ("apk", "apk add git"),
    ];
    pm.iter().find(|(p, _)| has(p)).map(|(_, c)| (c.to_string(), true))
}

/// Linux: perlu password sudo (bukan root dan `sudo -n` ditolak).
pub fn needs_password() -> bool {
    if !cfg!(target_os = "linux") || crate::sys::is_root() {
        return false;
    }
    !Command::new("sudo").args(["-n", "true"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .status().is_ok_and(|s| s.success())
}

/// Pasang git dengan manajer paket OS. `password`: untuk `sudo -S` (tidak disimpan, hanya lewat stdin).
pub fn install(password: Option<&str>) -> Result<String, String> {
    use std::io::Write;
    let (cmd, root) = install_plan().ok_or("tidak ada manajer paket yang dikenal; pasang git dari https://git-scm.com")?;
    let mut c = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.args(["/C", &cmd]);
        c
    } else if root && !crate::sys::is_root() {
        let mut c = Command::new("sudo");
        match password {
            Some(_) => c.args(["-S", "-p", "", "sh", "-c", &cmd]),
            None => c.args(["-n", "sh", "-c", &cmd]),
        };
        c
    } else {
        let mut c = Command::new("sh");
        c.args(["-c", &cmd]);
        c
    };
    let mut ch = c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("{cmd}: {e}"))?;
    if let (Some(pw), Some(mut i)) = (password, ch.stdin.take()) {
        let _ = writeln!(i, "{pw}");
    }
    let o = ch.wait_with_output().map_err(|e| e.to_string())?;
    if cmd.starts_with("xcode-select") {
        return Ok("jendela pemasangan Command Line Tools dari Apple dibuka; ikuti sampai selesai".into());
    }
    if !o.status.success() {
        let err = String::from_utf8_lossy(&o.stderr);
        let last = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
        return Err(format!("{cmd} gagal: {}", if last.is_empty() { o.status.to_string() } else { last }));
    }
    // Windows: PATH proses ini belum memuat git yang baru; jalur bawaannya ditambahkan.
    if cfg!(windows)
        && !cli_present()
        && let Some(pf) = std::env::var_os("ProgramFiles")
    {
        {
            let bin = PathBuf::from(pf).join("Git").join("cmd");
            let path = std::env::var_os("PATH").unwrap_or_default();
            let mut v: Vec<PathBuf> = std::env::split_paths(&path).collect();
            v.push(bin);
            if let Ok(p) = std::env::join_paths(v) {
                // SAFETY: dipanggil dari thread UI saat menu pemasangan terbuka; thread lain tidak membaca env saat itu.
                unsafe { std::env::set_var("PATH", p) };
            }
        }
    }
    git(Path::new("."), &["--version"], &[]).map_err(|_| format!("{cmd} selesai, tetapi git belum ada di PATH; buka terminal baru"))
}

/// Folder yang tidak boleh dijadikan repo otomatis.
fn forbidden(cwd: &Path) -> bool {
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    cwd.parent().is_none() || crate::sys::home().is_some_and(|h| canon(&h) == canon(cwd))
}

// Dibuat sekali per proses: ukuran varian tidak penting.
#[allow(clippy::large_enum_variant)]
pub enum Open {
    Repo(Repo),
    /// Git ada tetapi folder ini `$HOME` atau `/`: llmy jalan tanpa fitur git.
    Skipped(String),
}

/// Pastikan `cwd` berada di repo git (init bila belum), lalu siapkan ref sesi. Err: git tidak terpasang.
pub fn open(cwd: &Path, session: &str) -> Result<Open, String> {
    open_with(cwd, session, use_gix())
}

pub fn open_with(cwd: &Path, session: &str, gix: bool) -> Result<Open, String> {
    if gix {
        return open_gix(cwd, session);
    }
    git(cwd, &["--version"], &[]).map_err(|_| missing())?;
    // Akar repo diturunkan dari `cwd` (`--show-cdup` = "../../"), bukan dari `--show-toplevel`: di Windows `cwd`
    // hasil canonicalize berawalan `\\?\` sedangkan git menulis `C:/...`, dan path harus cocok satu sama lain.
    let mut up = git(cwd, &["rev-parse", "--show-cdup"], &[]).ok().map(|s| s.matches("..").count());
    // `.git` kosong atau rusak (folder uji, soal benchmark): git naik ke repo induk. Folder ini dimaksudkan
    // sebagai repo sendiri, jadi di-init di sini.
    if cwd.join(".git").is_dir() && up.is_some_and(|n| n > 0) {
        up = None;
    }
    // Folder yang di-ignore repo induknya (mis. `scratch/`) bukan bagian repo itu: snapshot tidak akan memuatnya.
    if up.is_some_and(|n| n > 0) && git(cwd, &["check-ignore", "-q", "."], &[]).is_ok() {
        up = None;
    }
    let root = match up.and_then(|n| cwd.ancestors().nth(n)) {
        Some(r) => r.to_path_buf(),
        None => {
            if forbidden(cwd) {
                return Ok(Open::Skipped(format!(
                    "{} bukan repo git dan tidak dijadikan repo otomatis; snapshot dan undo berbasis git mati. Jalankan llmy di folder proyek.",
                    cwd.display()
                )));
            }
            git(cwd, &["init", "-q"], &[])?;
            cwd.to_path_buf()
        }
    };
    // Repo dotfiles di $HOME: snapshot akan memuat seluruh home.
    if forbidden(&root) {
        return Ok(Open::Skipped(format!("akar repo git adalah {}; snapshot dan undo berbasis git mati. Jalankan llmy di folder proyek.", root.display())));
    }
    let git_dir = PathBuf::from(git(cwd, &["rev-parse", "--absolute-git-dir"], &[])?);
    let reff = format!("refs/llmy/{}", session.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect::<String>());
    let skip = crate::sys::state_dir().and_then(|s| std::fs::canonicalize(s).ok())
        .and_then(|s| s.strip_prefix(&root).ok().map(|p| p.to_string_lossy().replace('\\', "/")))
        .filter(|s| !s.is_empty());
    let mut r = Repo { root, git_dir, reff, base: None, last: None, best: None, now: None, skip, gix: false, cache: Default::default(), big: None };
    // Sesi yang dilanjutkan: snapshot pertama tetap isi asli.
    if let Ok(tip) = r.git(&["rev-parse", "--verify", "-q", &r.reff], &[]) {
        r.base = r.git(&["rev-list", "--max-parents=0", &tip], &[]).ok().and_then(|s| s.lines().last().map(String::from));
        r.last = Some(tip);
    }
    r.prune();
    Ok(Open::Repo(r))
}

fn session_ref(session: &str) -> String {
    format!("refs/llmy/{}", session.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect::<String>())
}

fn state_skip(root: &Path) -> Option<String> {
    crate::sys::state_dir().and_then(|s| std::fs::canonicalize(s).ok())
        .and_then(|s| s.strip_prefix(std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf())).ok().map(|p| p.to_string_lossy().replace('\\', "/")))
        .filter(|s| !s.is_empty())
}

/// `open` dengan gitoxide: aturan yang sama (folder `.git` rusak dan folder yang di-ignore repo induk jadi repo sendiri,
/// `$HOME`/`/` tidak di-init). Akar diturunkan dari `cwd` (jumlah tingkat), agar bentuk path sama dengan `cwd`.
fn open_gix(cwd: &Path, session: &str) -> Result<Open, String> {
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let mut up = crate::gitx::discover(cwd).and_then(|w| canon(cwd).strip_prefix(canon(&w)).ok().map(|r| r.components().count()));
    if crate::gitx::own_git_broken(cwd) && up.is_some_and(|n| n > 0) {
        up = None;
    }
    if let Some(n) = up.filter(|n| *n > 0) {
        let top = cwd.ancestors().nth(n).map(Path::to_path_buf);
        let rel: PathBuf = cwd.components().skip(cwd.components().count() - n).collect();
        if top.is_some_and(|t| crate::gitx::ignored(&t, &rel)) {
            up = None;
        }
    }
    let root = match up.and_then(|n| cwd.ancestors().nth(n)) {
        Some(r) => r.to_path_buf(),
        None => {
            if forbidden(cwd) {
                return Ok(Open::Skipped(format!(
                    "{} bukan repo git dan tidak dijadikan repo otomatis; snapshot dan undo berbasis git mati. Jalankan llmy di folder proyek.",
                    cwd.display()
                )));
            }
            crate::gitx::init(cwd)?;
            cwd.to_path_buf()
        }
    };
    if forbidden(&root) {
        return Ok(Open::Skipped(format!("akar repo git adalah {}; snapshot dan undo berbasis git mati. Jalankan llmy di folder proyek.", root.display())));
    }
    let git_dir = crate::gitx::git_dir(&root)?;
    let reff = session_ref(session);
    let skip = state_skip(&root);
    let mut r = Repo { root, git_dir, reff, base: None, last: None, best: None, now: None, skip, gix: true, cache: Default::default(), big: None };
    if let Some(tip) = crate::gitx::tip(&r.root, &r.reff) {
        r.base = crate::gitx::first(&r.root, &tip);
        r.last = Some(tip);
    }
    r.prune();
    Ok(Open::Repo(r))
}

impl Repo {
    /// Hapus ref sesi lama (`stale`). Git CLI: objeknya dibuang `git prune` di latar dengan batas umur yang sama (objek tak terjangkau
    /// yang lebih muda, termasuk milik pengguna, tidak tersentuh). Gitoxide: hanya ref; ruangnya kembali saat `git gc`.
    fn prune(&self) {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let refs = if self.gix {
            crate::gitx::session_refs(&self.root)
        } else {
            self.git(&["for-each-ref", "--format=%(refname) %(committerdate:unix)", "refs/llmy/"], &[])
                .unwrap_or_default()
                .lines()
                .filter_map(|l| l.rsplit_once(' ').and_then(|(n, t)| Some((n.to_string(), t.parse().ok()?))))
                .collect()
        };
        let old = stale(refs, &self.reff, now);
        if old.is_empty() {
            return;
        }
        for r in &old {
            let _ = if self.gix { crate::gitx::delete_ref(&self.root, r) } else { self.git(&["update-ref", "-d", r], &[]).map(|_| ()) };
        }
        if !self.gix {
            let mut c = Command::new("git");
            c.args(["prune", &format!("--expire={KEEP_DAYS}.days.ago")]).current_dir(&self.root).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            std::thread::spawn(move || {
                let _ = c.status();
            });
        }
    }

    fn git(&self, args: &[&str], env: &[(&str, &str)]) -> Result<String, String> {
        git(&self.root, args, env)
    }

    /// Simpan keadaan folder kerja sebagai commit di ref sesi. Hanya membaca index pengguna (disalin).
    pub fn snapshot(&mut self, msg: &str) -> Option<String> {
        if self.gix {
            let c = crate::gitx::snapshot(&self.root, &self.reff, self.last.as_deref(), msg, &SKIP, self.skip.as_deref(), &mut self.cache, &mut self.big).ok()?;
            self.last = Some(c.clone());
            if self.base.is_none() {
                self.base = Some(c.clone());
            }
            return Some(c);
        }
        let tmp = self.git_dir.join(format!("llmy-index-{}", std::process::id()));
        let real = self.git_dir.join("index");
        if real.exists() {
            let _ = std::fs::copy(&real, &tmp);
        } else {
            let _ = std::fs::remove_file(&tmp);
        }
        let idx = tmp.to_string_lossy().into_owned();
        let env = [("GIT_INDEX_FILE", idx.as_str())];
        let mut args: Vec<String> = ["add", "-A", "--", "."].iter().map(|s| s.to_string()).collect();
        args.extend(SKIP.iter().map(|d| format!(":(exclude,glob)**/{d}/**")));
        if let Some(s) = &self.skip {
            args.push(format!(":(exclude){s}"));
        }
        // File baru/berubah (tidak di-ignore) yang terlalu besar tidak disalin ke .git: dikecualikan lewat stdin (bisa ribuan path).
        let mut ls: Vec<String> = ["ls-files", "-z", "-o", "-m", "--exclude-standard"].iter().map(|s| s.to_string()).collect();
        ls.extend(args[2..].iter().cloned());
        let l: Vec<&str> = ls.iter().map(String::as_str).collect();
        let cand: Vec<(PathBuf, u64)> = self.git(&l, &env).unwrap_or_default().split('\0').filter(|p| !p.is_empty())
            .filter_map(|p| std::fs::symlink_metadata(self.root.join(p)).ok().filter(|m| m.is_file()).map(|m| (PathBuf::from(p), m.len())))
            .collect();
        let (drop, bytes) = too_big(cand, file_max());
        self.big = (!drop.is_empty()).then_some((drop.len(), bytes));
        let added = if drop.is_empty() {
            let a: Vec<&str> = args.iter().map(String::as_str).collect();
            self.git(&a, &env)
        } else {
            let mut spec = String::new();
            for a in args[3..].iter().map(String::from).chain(drop.iter().map(|p| format!(":(exclude,literal){}", p.to_string_lossy().replace('\\', "/")))) {
                spec.push_str(&a);
                spec.push('\0');
            }
            git_in(&self.root, &["add", "-A", "--pathspec-from-file=-", "--pathspec-file-nul"], &env, spec.as_bytes())
        };
        let tree = added.and_then(|_| self.git(&["write-tree"], &env));
        let _ = std::fs::remove_file(&tmp);
        let tree = tree.ok()?;
        let who = [("GIT_AUTHOR_NAME", "llmy"), ("GIT_AUTHOR_EMAIL", "llmy@localhost"), ("GIT_COMMITTER_NAME", "llmy"), ("GIT_COMMITTER_EMAIL", "llmy@localhost")];
        let mut ct = vec!["commit-tree", tree.as_str(), "-m", msg];
        let parent = self.last.clone();
        if let Some(p) = &parent {
            // Tidak ada yang berubah: tidak perlu commit baru.
            if self.git(&["rev-parse", &format!("{p}^{{tree}}")], &[]).ok().as_deref() == Some(tree.as_str()) {
                return Some(p.clone());
            }
            ct.extend(["-p", p.as_str()]);
        }
        let c = self.git(&ct, &who).ok()?;
        self.git(&["update-ref", &self.reff, &c], &[]).ok()?;
        self.last = Some(c.clone());
        if self.base.is_none() {
            self.base = Some(c.clone());
        }
        Some(c)
    }

    /// Isi mentah `path` di snapshot `commit` (None bila file belum ada saat itu).
    pub fn bytes(&self, commit: &str, path: &Path) -> Option<Vec<u8>> {
        let rel = path.strip_prefix(&self.root).ok()?.to_string_lossy().replace('\\', "/");
        if self.gix {
            return crate::gitx::bytes(&self.root, commit, &rel);
        }
        let o = Command::new("git").args(["cat-file", "blob", &format!("{commit}:{rel}")]).current_dir(&self.root)
            .stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
        o.status.success().then_some(o.stdout)
    }

    /// Isi teks `path` di snapshot `commit`.
    pub fn show(&self, commit: &str, path: &Path) -> Option<String> {
        String::from_utf8(self.bytes(commit, path)?).ok()
    }

    /// File yang berbeda antara dua snapshot.
    pub fn changed(&self, a: &str, b: &str) -> Vec<PathBuf> {
        if self.gix {
            return crate::gitx::changed(&self.root, a, b).unwrap_or_default().iter().map(|l| self.root.join(l)).collect();
        }
        self.git(&["diff", "--name-only", "--no-renames", a, b], &[]).unwrap_or_default()
            .lines().filter(|l| !l.is_empty()).map(|l| self.root.join(l)).collect()
    }

    /// `git diff --stat` antara dua snapshot.
    pub fn stat(&self, a: &str, b: &str) -> String {
        if self.gix {
            return crate::gitx::stat(&self.root, a, b).unwrap_or_default();
        }
        self.git(&["diff", "--stat=100", "--no-renames", a, b], &[]).unwrap_or_default()
    }

    /// Kembalikan `paths` ke isinya di `commit`; file yang belum ada di sana dihapus. Hanya path yang diberikan.
    pub fn restore(&self, commit: &str, paths: &[PathBuf]) -> Vec<PathBuf> {
        let mut done = vec![];
        for p in paths {
            let ok = match self.bytes(commit, p) {
                Some(s) => std::fs::write(p, s).is_ok(),
                None => !p.exists() || std::fs::remove_file(p).is_ok(),
            };
            if ok {
                done.push(p.clone());
            }
        }
        done
    }

    /// Catat skor uji untuk keadaan sekarang; simpan snapshot terbaik.
    pub fn scored(&mut self, score: (usize, usize)) {
        self.now = Some(score);
        let Some(c) = self.snapshot(&format!("uji: {} lulus, {} gagal", score.0, score.1)) else { return };
        if self.best.as_ref().is_none_or(|b| better(score, (b.0, b.1))) {
            self.best = Some((score.0, score.1, c));
        }
    }
}

/// Lebih banyak lulus, atau sama lulus dengan lebih sedikit gagal.
pub fn better(a: (usize, usize), b: (usize, usize)) -> bool {
    a.0 > b.0 || (a.0 == b.0 && a.1 < b.1)
}

/// Jumlah uji (lulus, gagal) dari keluaran cargo test, pytest, jest, node --test, atau unittest.
pub fn score(out: &str) -> Option<(usize, usize)> {
    static RE: std::sync::OnceLock<[regex_lite::Regex; 6]> = std::sync::OnceLock::new();
    let r = RE.get_or_init(|| [
        regex_lite::Regex::new(r"test result: \w+\. (\d+) passed; (\d+) failed").unwrap(),
        regex_lite::Regex::new(r"(?m)^Tests:\s+(?:(\d+) failed, )?(?:\d+ skipped, )?(?:\d+ todo, )?(\d+) passed").unwrap(),
        regex_lite::Regex::new(r"(?m)^=*\s*((?:\d+ (?:passed|failed|errors?|skipped|warnings?|xfailed|xpassed|deselected)(?:, )?)+) in [\d.]+s").unwrap(),
        regex_lite::Regex::new(r"(?m)^# pass (\d+)\s*$").unwrap(),
        regex_lite::Regex::new(r"(?m)^Ran (\d+) tests?").unwrap(),
        regex_lite::Regex::new(r"(?m)^FAILED \((?:failures=(\d+))?(?:, )?(?:errors=(\d+))?").unwrap(),
    ]);
    let n = |m: Option<regex_lite::Match>| m.map_or(0, |m| m.as_str().parse::<usize>().unwrap_or(0));
    // cargo: satu baris per target uji.
    let cargo: Vec<_> = r[0].captures_iter(out).collect();
    if !cargo.is_empty() {
        return Some(cargo.iter().fold((0, 0), |(p, f), c| (p + n(c.get(1)), f + n(c.get(2)))));
    }
    if let Some(c) = r[1].captures(out) {
        return Some((n(c.get(2)), n(c.get(1))));
    }
    if let Some(c) = r[2].captures_iter(out).last() {
        let s = c.get(1).map_or("", |m| m.as_str());
        let k = |w: &str| s.split(", ").filter_map(|x| x.strip_suffix(w)).map(|x| x.trim().parse::<usize>().unwrap_or(0)).sum::<usize>();
        let (p, f) = (k(" passed"), k(" failed") + k(" error") + k(" errors"));
        if p + f > 0 {
            return Some((p, f));
        }
    }
    if let Some(c) = r[3].captures(out) {
        let fail = regex_lite::Regex::new(r"(?m)^# fail (\d+)").ok()?.captures(out).map_or(0, |c| n(c.get(1)));
        return Some((n(c.get(1)), fail));
    }
    if let Some(c) = r[4].captures(out) {
        let total = n(c.get(1));
        let f = r[5].captures(out).map_or(0, |c| n(c.get(1)) + n(c.get(2)));
        return Some((total.saturating_sub(f), f));
    }
    None
}

/// Perintah `bash` yang menjalankan uji (untuk membaca skor dari keluarannya).
pub fn is_test(cmd: &str) -> bool {
    ["cargo test", "pytest", "unittest", "npm test", "npm run test", "node --test", "jest"].iter().any(|k| cmd.contains(k))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skor_dari_keluaran_uji() {
        assert_eq!(score("test result: ok. 3 passed; 0 failed; 0 ignored\ntest result: FAILED. 2 passed; 1 failed;"), Some((5, 1)));
        assert_eq!(score("Tests:       1 failed, 9 passed, 10 total"), Some((9, 1)));
        assert_eq!(score("Tests:       10 passed, 10 total"), Some((10, 0)));
        assert_eq!(score("=========== 2 failed, 7 passed in 0.12s ===========\n"), Some((7, 2)));
        assert_eq!(score("====== 4 passed in 0.01s ======"), Some((4, 0)));
        assert_eq!(score("..F\n1 failed, 2 passed, 1 warning in 0.05s"), Some((2, 1)));
        assert_eq!(score("# tests 3\n# pass 2\n# fail 1\n"), Some((2, 1)));
        assert_eq!(score("Ran 5 tests in 0.001s\n\nFAILED (failures=2)"), Some((3, 2)));
        assert_eq!(score("Ran 5 tests in 0.001s\n\nOK"), Some((5, 0)));
        assert_eq!(score("error[E0425]: cannot find value"), None);
        assert!(is_test("cd /work && python3 -m pytest -q") && !is_test("ls -la"));
    }

    fn repo(n: &str) -> PathBuf {
        let d = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test").join(n);
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn snapshot_tanpa_menyentuh_milik_pengguna() {
        if git(Path::new("."), &["--version"], &[]).is_err() {
            return;
        }
        snapshot_mesin(false);
        snapshot_mesin(true);
    }

    fn snapshot_mesin(gix: bool) {
        let open = |d: &Path, s: &str| open_with(d, s, gix);
        let d = repo(if gix { "git-snapshot-gix" } else { "git-snapshot" });
        // `.git` kosong di dalam repo lain (seperti folder uji): tetap jadi repo sendiri.
        std::fs::create_dir_all(d.join(".git")).unwrap();
        std::fs::write(d.join("a.py"), "A = 1\n").unwrap();
        std::fs::create_dir_all(d.join("target")).unwrap();
        std::fs::write(d.join("target/besar.bin"), "x").unwrap();
        let Open::Repo(mut r) = open(&d, "uji-1").unwrap() else { panic!("harus repo") };
        assert!(d.join(".git/HEAD").is_file() && r.root == d && r.gix == gix);
        let s0 = r.snapshot("awal").unwrap();
        assert_eq!(r.base.as_deref(), Some(s0.as_str()));
        // Snapshot tidak membuat commit di branch, tidak mengisi index pengguna, dan melewati folder build.
        assert!(git(&d, &["rev-parse", "--verify", "-q", "HEAD"], &[]).is_err());
        assert_eq!(git(&d, &["status", "--porcelain"], &[]).unwrap().lines().filter(|l| !l.starts_with("??")).count(), 0);
        assert!(r.show(&s0, &d.join("target/besar.bin")).is_none());
        std::fs::write(d.join("a.py"), "A = 2\n").unwrap();
        std::fs::write(d.join("b.py"), "B = 1\n").unwrap();
        r.scored((3, 1));
        let best = r.best.clone().unwrap();
        std::fs::write(d.join("a.py"), "A = rusak\n").unwrap();
        r.scored((0, 4));
        assert_eq!(r.best.as_ref().unwrap().2, best.2, "skor lebih buruk tidak menggantikan yang terbaik");
        let kini = r.snapshot("kini").unwrap();
        let ch = r.changed(&best.2, &kini);
        assert_eq!(ch, vec![d.join("a.py")]);
        r.restore(&best.2, &ch);
        assert_eq!(std::fs::read_to_string(d.join("a.py")).unwrap(), "A = 2\n");
        // Kembali ke awal: file baru dihapus.
        r.restore(&s0, &[d.join("b.py")]);
        assert!(!d.join("b.py").exists());
        // Folder yang di-ignore repo induk jadi repo sendiri.
        std::fs::write(d.join(".gitignore"), "abaikan/\n").unwrap();
        std::fs::create_dir_all(d.join("abaikan")).unwrap();
        let Open::Repo(r3) = open(&d.join("abaikan"), "uji-2").unwrap() else { panic!() };
        assert!(r3.root == d.join("abaikan") && d.join("abaikan/.git/HEAD").is_file());
        // Sesi dilanjutkan: base tetap snapshot pertama.
        let Open::Repo(r2) = open(&d, "uji-1").unwrap() else { panic!() };
        assert_eq!(r2.base.as_deref(), Some(s0.as_str()));
    }

    /// Snapshot gitoxide = snapshot git CLI: tree hash sama persis untuk folder yang sama, juga sesudah berubah.
    #[test]
    fn file_besar_dan_anggaran_snapshot() {
        let p = |n: &str, s: u64| (PathBuf::from(n), s);
        // Lebih dari batas per file selalu dibuang; sisanya terkecil dulu sampai 10x batas.
        let (out, bytes) = too_big(vec![p("video", 50), p("a", 30), p("b", 40), p("c", 40), p("kecil", 1)], 40);
        assert_eq!((out, bytes), (vec![PathBuf::from("video")], 50));
        let (out, _) = too_big((0..12).map(|i| p(&format!("f{i:02}"), 9 + (i % 2))).collect(), 10);
        assert_eq!(out.len(), 2, "{out:?}");
        let day = 86_400;
        let refs = vec![("refs/llmy/ini".to_string(), 0), ("refs/llmy/baru".into(), 100 * day), ("refs/llmy/lama".into(), 80 * day)];
        assert_eq!(stale(refs, "refs/llmy/ini", 100 * day), vec!["refs/llmy/lama".to_string()]);
        let many: Vec<(String, u64)> = (0..40).map(|i| (format!("refs/llmy/s{i}"), 100 * day - i)).collect();
        assert_eq!(stale(many, "x", 100 * day).len(), 40 - KEEP + 1);
    }

    #[test]
    fn snapshot_file_besar_tidak_disalin() {
        if git(Path::new("."), &["--version"], &[]).is_err() {
            return;
        }
        let d = repo("git-besar");
        git(&d, &["init", "-q"], &[]).unwrap();
        std::fs::write(d.join("a.py"), "A = 1\n").unwrap();
        std::fs::write(d.join("data.bin"), "kecil").unwrap();
        git(&d, &["add", "data.bin"], &[]).unwrap();
        // Data acak (tidak termampatkan), di atas batas 10 MB: baru, dan berkas dilacak yang membesar.
        let acak = |n: usize, s: u64| (0..n).map(|i| (crate::sys::fnv(format!("{s}{i}").as_bytes()) & 0xff) as u8).collect::<Vec<u8>>();
        std::fs::write(d.join("video.mp4"), acak(11 << 20, 1)).unwrap();
        std::fs::write(d.join("data.bin"), acak(11 << 20, 2)).unwrap();
        let tree = |r: &Repo, c: &str| git(&r.root, &["rev-parse", &format!("{c}^{{tree}}")], &[]).unwrap();
        let Open::Repo(mut cli) = open_with(&d, "cli", false).unwrap() else { panic!() };
        let Open::Repo(mut gx) = open_with(&d, "gix", true).unwrap() else { panic!() };
        let (c1, g1) = (cli.snapshot("awal").unwrap(), gx.snapshot("awal").unwrap());
        assert_eq!(tree(&cli, &c1), tree(&gx, &g1), "{}", git(&d, &["ls-tree", "-r", &g1], &[]).unwrap());
        assert!(gx.show(&g1, &d.join("a.py")).is_some() && gx.bytes(&g1, &d.join("video.mp4")).is_none());
        assert_eq!(gx.bytes(&g1, &d.join("data.bin")).as_deref(), Some(&b"kecil"[..]), "versi index, bukan isi besar");
        assert_eq!((cli.big.map(|b| b.0), gx.big.map(|b| b.0)), (Some(2), Some(2)));
        let kb: u64 = git(&d, &["count-objects", "-v"], &[]).unwrap().lines().filter_map(|l| l.strip_prefix("size: ")).map(|v| v.parse::<u64>().unwrap()).sum();
        assert!(kb < 1024, ".git membengkak: {kb} KiB");
    }

    #[test]
    fn snapshot_gix_sama_dengan_git_cli() {
        if git(Path::new("."), &["--version"], &[]).is_err() {
            return;
        }
        let d = repo("git-setara");
        let w = |p: &str, s: &str| {
            let f = d.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, s).unwrap();
        };
        git(&d, &["init", "-q"], &[]).unwrap();
        w(".gitignore", "*.log\nrahasia/\n/akar.txt\n");
        w("a.py", "A = 1\n");
        w("src/b/c.rs", "fn c() {}\n");
        w("src/b/abaikan.log", "x");
        w("rahasia/kunci.txt", "k");
        w("akar.txt", "diabaikan di akar");
        w("src/akar.txt", "tidak diabaikan di subfolder");
        w("dilacak.log", "dilacak walau cocok .gitignore");
        w("target/besar.bin", "x");
        w("node_modules/p/i.js", "x");
        w("spasi dan ünicode.md", "ü\n");
        git(&d, &["add", "-f", "dilacak.log", "a.py"], &[]).unwrap();
        // Repo bersarang: gitlink ke HEAD-nya; tanpa commit: tidak ikut (git CLI melewatinya dengan peringatan).
        w("anak/x.txt", "x");
        git(&d.join("anak"), &["init", "-q"], &[]).unwrap();
        git(&d.join("anak"), &["add", "x.txt"], &[]).unwrap();
        git(&d.join("anak"), &["-c", "user.name=u", "-c", "user.email=u@x", "commit", "-qm", "a"], &[]).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            w("jalan.sh", "#!/bin/sh\n");
            std::fs::set_permissions(d.join("jalan.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
            std::os::unix::fs::symlink("a.py", d.join("tautan")).unwrap();
        }
        let tree = |r: &Repo, c: &str| git(&r.root, &["rev-parse", &format!("{c}^{{tree}}")], &[]).unwrap();
        let Open::Repo(mut cli) = open_with(&d, "cli", false).unwrap() else { panic!() };
        let Open::Repo(mut gx) = open_with(&d, "gix", true).unwrap() else { panic!() };
        let (c1, g1) = (cli.snapshot("awal").unwrap(), gx.snapshot("awal").unwrap());
        assert_eq!(tree(&cli, &c1), tree(&gx, &g1), "{}", git(&d, &["ls-tree", "-r", &g1], &[]).unwrap());
        assert!(gx.show(&g1, &d.join("dilacak.log")).is_some() && gx.show(&g1, &d.join("src/b/abaikan.log")).is_none()
            && gx.show(&g1, &d.join("akar.txt")).is_none() && gx.show(&g1, &d.join("src/akar.txt")).is_some());
        // Berubah: file diubah (ukuran sama), dihapus, ditambah; cache stat tidak boleh menyembunyikan perubahan.
        std::thread::sleep(std::time::Duration::from_millis(20));
        w("a.py", "A = 2\n");
        std::fs::remove_file(d.join("src/b/c.rs")).unwrap();
        w("baru/d.txt", "d\nе\n");
        let (c2, g2) = (cli.snapshot("dua").unwrap(), gx.snapshot("dua").unwrap());
        assert_eq!(tree(&cli, &c2), tree(&gx, &g2));
        assert_eq!(gx.changed(&g1, &g2), cli.changed(&c1, &c2));
        assert_eq!(gx.show(&g1, &d.join("a.py")).as_deref(), Some("A = 1\n"));
        let st = gx.stat(&g1, &g2);
        assert!(st.contains("a.py") && st.contains("3 files changed, 3 insertions(+), 2 deletions(-)"), "{st}\n---\n{}", cli.stat(&c1, &c2));
        // Tanpa perubahan: tidak ada commit baru; ref sesi dan sesi dilanjutkan.
        assert_eq!(gx.snapshot("sama").unwrap(), g2);
        // Repo bersarang tanpa commit: git CLI gagal total ("does not have a commit checked out"), gix melewatinya.
        w("anak-kosong/y.txt", "y");
        git(&d.join("anak-kosong"), &["init", "-q"], &[]).unwrap();
        assert!(cli.snapshot("kosong").is_none());
        assert_eq!(gx.snapshot("kosong").unwrap(), g2);
        std::fs::remove_dir_all(d.join("anak-kosong")).unwrap();
        let Open::Repo(lagi) = open_with(&d, "gix", true).unwrap() else { panic!() };
        assert_eq!((lagi.base.as_deref(), lagi.last.as_deref()), (Some(g1.as_str()), Some(g2.as_str())));
        // Index dan HEAD pengguna tidak berubah.
        assert!(git(&d, &["rev-parse", "--verify", "-q", "HEAD"], &[]).is_err());
        assert_eq!(git(&d, &["diff", "--cached", "--name-only"], &[]).unwrap(), "a.py\ndilacak.log");
    }

    /// Ukur: `LLMY_GIT_UKUR=<salinan repo> cargo test --release ukur_snapshot -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn ukur_snapshot() {
        let d = PathBuf::from(std::env::var("LLMY_GIT_UKUR").unwrap());
        for gix in [false, true] {
            let Open::Repo(mut r) = open_with(&d, if gix { "ukur-gix" } else { "ukur-cli" }, gix).unwrap() else { panic!() };
            let t = std::time::Instant::now();
            let a = r.snapshot("awal").unwrap();
            let t1 = t.elapsed();
            let t = std::time::Instant::now();
            r.snapshot("sama").unwrap();
            let t2 = t.elapsed();
            let f = d.join("ukur-ubah.txt");
            std::fs::write(&f, format!("{}", std::process::id())).unwrap();
            let t = std::time::Instant::now();
            let b = r.snapshot("ubah").unwrap();
            let t3 = t.elapsed();
            let t = std::time::Instant::now();
            let st = r.stat(&a, &b);
            let t4 = t.elapsed();
            std::fs::remove_file(&f).unwrap();
            let n = git(&d, &["ls-tree", "-r", "--name-only", &b], &[]).unwrap().lines().count();
            println!("{} {n} file: pertama {t1:.2?}, tanpa perubahan {t2:.2?}, satu file berubah {t3:.2?}, stat {t4:.2?} ({} baris)",
                if gix { "gix" } else { "cli" }, st.lines().count());
        }
    }
}
