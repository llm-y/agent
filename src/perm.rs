//! Kebijakan izin. Ini bukan sandbox: perintah bash yang disetujui berjalan
//! dengan hak akses pengguna.

use crate::tools::{Action, Prepared};
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Default)]
pub struct Perm {
    pub allow_edit: bool,
    pub allow_bash: bool,
    pub allow_memory: bool,
    pub allow_web: bool,
    /// Kirim ke Telegram pemilik (tool `telegram`); tidak ikut `allow_web`.
    pub allow_telegram: bool,
    pub allow_browser: bool,
    /// Desktop lewat m0x (tool `desktop`): mouse, keyboard, tangkapan layar komputer pengguna. Tidak ikut mode auto.
    pub allow_desktop: bool,
    /// Mode auto: semua disetujui kecuali path yang dijaga. Dibagi dengan UI agar
    /// Shift+Tab berlaku seketika, juga di tengah giliran.
    pub all: Arc<AtomicBool>,
    bash_exact: HashSet<String>,
    /// `--allow-bash`: awalan perintah yang boleh tanpa tanya (laporan pengguna 2026-12-16, job cron: `--allow bash` terlalu luas).
    pub bash_allow: Vec<String>,
    /// `permissions.allow` di `.claude/settings.json` yang dipercaya pengguna (`hooks.rs`): awalan, dan perintah persis.
    pub hook_allow: Vec<String>,
    pub hook_exact: Vec<String>,
    /// `--deny-bash`: awalan yang selalu ditolak, juga di mode auto dan `--allow bash`. Penjaga kesalahan model, bukan sandbox:
    /// `bash -c`, `eval`, skrip, atau alias bisa melewatinya.
    pub bash_deny: Vec<String>,
}

/// Pecah perintah shell menjadi perintah sederhana: pemisah `;` `&` `|` `&&` `||`, baris baru, `(` `)` `{` `}` dan backtick di luar
/// kutip; `$(` dan `<(`/`>(` juga memulai perintah baru. Kata kunci shell di depan (`do`, `then`, `if`, `!`, ...) dan penetapan
/// variabel (`A=1 cmd`) dibuang. Bukan parser shell lengkap: heredoc dan kutip bersarang bisa terpecah lebih banyak dari aslinya
/// (lebih ketat, tidak lebih longgar).
pub fn split_cmd(cmd: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let (mut sq, mut dq) = (false, false);
    let cs: Vec<char> = cmd.chars().collect();
    let mut i = 0;
    let push = |cur: &mut String, out: &mut Vec<String>| {
        let t = strip_head(cur.trim());
        if !t.is_empty() {
            out.push(t);
        }
        cur.clear();
    };
    while i < cs.len() {
        let c = cs[i];
        match c {
            '\\' if !sq && i + 1 < cs.len() => {
                cur.push(c);
                cur.push(cs[i + 1]);
                i += 2;
                continue;
            }
            '\'' if !dq => sq = !sq,
            '"' if !sq => dq = !dq,
            // Substitusi perintah berjalan juga di dalam kutip ganda.
            '$' | '<' | '>' if !sq && cs.get(i + 1) == Some(&'(') => {
                push(&mut cur, &mut out);
                i += 2;
                continue;
            }
            '`' if !sq => {
                push(&mut cur, &mut out);
                i += 1;
                continue;
            }
            // `2>&1`, `&>`, `>&2`, `<&3`, `>|` adalah pengalihan, bukan pemisah perintah.
            '&' if !sq && !dq && (i > 0 && matches!(cs[i - 1], '>' | '<') || cs.get(i + 1) == Some(&'>')) => {}
            '|' if !sq && !dq && i > 0 && cs[i - 1] == '>' => {}
            ';' | '&' | '|' | '\n' | '(' | ')' | '{' | '}' if !sq && !dq => {
                push(&mut cur, &mut out);
                i += 1;
                continue;
            }
            _ => {}
        }
        cur.push(c);
        i += 1;
    }
    push(&mut cur, &mut out);
    out
}

/// Buang kata kunci shell dan penetapan variabel di depan perintah.
fn strip_head(s: &str) -> String {
    let mut w: Vec<&str> = s.split_whitespace().collect();
    loop {
        match w.first() {
            Some(&("do" | "then" | "else" | "elif" | "if" | "while" | "until" | "!" | "time" | "exec" | "command" | "builtin")) => {
                w.remove(0);
            }
            Some(x) if x.contains('=') && !x.starts_with('=') && x.split('=').next().is_some_and(|n| n.chars().all(|c| c.is_alphanumeric() || c == '_')) => {
                w.remove(0);
            }
            _ => break,
        }
    }
    match w.first() {
        None | Some(&("done" | "fi" | "esac")) => String::new(),
        _ => w.join(" "),
    }
}

/// Bentuk baku perintah sederhana untuk `--deny-bash` (laporan pengguna 2026-12-16: `git -C . push`, `git -c k=v push`, `env git push`,
/// `/usr/bin/git push` lolos dari `--deny-bash 'git push'`): kutip di sekitar kata dibuang, pembungkus (`env`, `sudo`, `doas`, `nice`,
/// `nohup`, `timeout`, `stdbuf`, `ionice`, `time`, `command`, `exec`) dan penetapan variabel di depan dilewati, path absolut atau relatif
/// program jadi nama dasarnya, dan opsi global git (`-C <dir>`, `-c <k=v>`, `--git-dir`, `--work-tree`, `--no-pager`, `-P`, ...) dilewati
/// sehingga yang dicocokkan subperintahnya. Alias git dan skrip tetap tidak terbaca: ini penjaga kesalahan model, bukan sandbox.
pub fn normalize(seg: &str) -> String {
    let w: Vec<String> = seg.split_whitespace().map(|x| x.trim_matches(|c| c == '"' || c == '\'').to_string()).collect();
    let mut i = 0;
    let assign = |x: &str| x.split_once('=').is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_alphanumeric() || c == '_'));
    // Lewati opsi pembungkus; `with_arg`: opsi yang memakan kata berikutnya.
    let skip_opts = |i: &mut usize, with_arg: &[&str]| {
        while *i < w.len() && w[*i].starts_with('-') && w[*i] != "--" {
            let o = w[*i].as_str();
            *i += if with_arg.contains(&o) { 2 } else { 1 };
        }
        if *i < w.len() && w[*i] == "--" {
            *i += 1;
        }
    };
    loop {
        if i >= w.len() {
            return String::new();
        }
        let x = w[i].as_str();
        let base = x.rsplit('/').next().unwrap_or(x);
        match base {
            _ if assign(x) => i += 1,
            "env" => {
                i += 1;
                skip_opts(&mut i, &["-u", "-C", "-S", "--unset", "--chdir", "--split-string"]);
                while i < w.len() && assign(&w[i]) {
                    i += 1;
                }
            }
            "sudo" | "doas" => {
                i += 1;
                skip_opts(&mut i, &["-u", "-g", "-C", "-D", "-h", "-p", "-r", "-t", "-U", "-T", "--user", "--group", "--chdir", "--prompt"]);
            }
            "nice" | "ionice" | "stdbuf" | "nohup" | "time" | "command" | "builtin" | "exec" => {
                i += 1;
                skip_opts(&mut i, &["-n", "-c", "-p", "-i", "-o", "-e", "-a", "--adjustment", "--classdata", "--class"]);
            }
            "timeout" => {
                i += 1;
                skip_opts(&mut i, &["-s", "-k", "--signal", "--kill-after"]);
                i += 1; // durasi
            }
            _ => break,
        }
    }
    let mut out = vec![w[i].rsplit('/').next().unwrap_or(&w[i]).to_string()];
    i += 1;
    if out[0] == "git" {
        let with_arg = ["-C", "-c", "--git-dir", "--work-tree", "--namespace", "--super-prefix", "--config-env", "--exec-path", "--list-cmds"];
        while i < w.len() && w[i].starts_with('-') {
            i += if with_arg.contains(&w[i].as_str()) { 2 } else { 1 };
        }
    }
    out.extend(w[i.min(w.len())..].iter().cloned());
    out.join(" ")
}

/// Perintah sederhana yang menulis ke berkas lewat pengalihan (`>`, `>>`, `&>`, `2>`, `>|`, `1>`) selain `/dev/null`; `2>&1`, `>&2`
/// (salin fd) tidak. Untuk `--allow-bash` (laporan pengguna 2026-12-16: `./cek.sh > hasil.txt` lolos dan membuat berkas).
pub fn writes_file(seg: &str) -> bool {
    let cs: Vec<char> = seg.chars().collect();
    let (mut sq, mut dq) = (false, false);
    let mut i = 0;
    while i < cs.len() {
        match cs[i] {
            '\\' if !sq => i += 1,
            '\'' if !dq => sq = !sq,
            '"' if !sq => dq = !dq,
            '>' if !sq && !dq => {
                let mut j = i + 1;
                while j < cs.len() && matches!(cs[j], '>' | '|') {
                    j += 1;
                }
                if cs.get(j) == Some(&'&') {
                    // `>&2`, `>&-`: salin/tutup fd; `>& berkas` (bash) tetap menulis.
                    if cs.get(j + 1).is_some_and(|c| c.is_ascii_digit() || *c == '-') {
                        i = j + 2;
                        continue;
                    }
                    j += 1;
                }
                while j < cs.len() && cs[j] == ' ' {
                    j += 1;
                }
                let target: String = cs[j..].iter().take_while(|c| !c.is_whitespace() && !matches!(c, ';' | '|' | '&')).collect();
                if target.trim_matches(|c| c == '"' || c == '\'') != "/dev/null" {
                    return true;
                }
                i = j + target.len();
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    false
}

/// `pola` cocok dengan perintah sederhana `seg` bila sama, atau `seg` diawali `pola` lalu spasi.
fn listed(cmd: &str, allow: &[String], exact: &[String]) -> bool {
    if allow.is_empty() && exact.is_empty() || cmd.contains("$(") || cmd.contains('`') || cmd.contains("<(") || cmd.contains(">(") {
        return false;
    }
    let segs = split_cmd(cmd);
    !segs.is_empty()
        && segs.iter().all(|s| s.starts_with("for ") || (!writes_file(s) && (exact.contains(s) || allow.iter().any(|p| starts(s, p)))))
}

fn starts(seg: &str, pola: &str) -> bool {
    let pola = pola.split_whitespace().collect::<Vec<_>>().join(" ");
    !pola.is_empty() && (seg == pola || seg.starts_with(&format!("{pola} ")))
}

/// Daftar awalan dipisah koma (`--allow-bash`, `--deny-bash`, `LLMY_ALLOW_BASH`, `LLMY_DENY_BASH`).
pub fn prefixes(s: &str) -> Vec<String> {
    s.split(',').map(|x| x.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|x| !x.is_empty()).collect()
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Answer {
    Yes,
    Always,
    No,
}

impl Perm {
    pub fn is_all(&self) -> bool {
        self.all.load(Ordering::Relaxed)
    }

    pub fn auto(&self, p: &Prepared) -> bool {
        match &p.action {
            // Mengklik dan mengetik di desktop pengguna: hanya dengan --allow desktop atau "selalu", juga di mode auto.
            Action::Desktop { .. } => self.allow_desktop,
            // Di luar folder kerja, .git, atau file rahasia: tetap ditanya, juga di mode auto.
            _ if self.is_all() && (p.memory || !p.guarded) => true,
            Action::Read { .. } | Action::List { .. } | Action::Grep { .. } | Action::Essence { .. } | Action::Job { .. } | Action::Pdf { .. } | Action::Look { .. } => !p.guarded,
            // Tiap tool sub-agent ditanya sendiri.
            Action::Task { .. } | Action::Ask { .. } => true,
            Action::Web { .. } => self.allow_web,
            Action::Telegram { .. } => self.allow_telegram && !p.guarded,
            Action::Browser { .. } => self.allow_browser,
            // Memori untuk semua proyek tidak ikut izin edit folder ini.
            Action::Write { .. } if p.memory && self.allow_memory => true,
            Action::Write { .. } => self.allow_edit && !p.guarded,
            Action::Bash { cmd, .. } => self.allow_bash || self.bash_exact.contains(cmd) || self.bash_listed(cmd) || listed(cmd, &self.hook_allow, &self.hook_exact),
        }
    }

    /// Semua perintah sederhana diawali salah satu awalan `--allow-bash`. Header `for x in a b c` (tanpa substitusi) boleh: ia
    /// tidak menjalankan apa pun. Substitusi perintah (`$(`, backtick, `<(`) menolak, karena isinya tidak bisa dibaca dengan pasti.
    pub fn bash_listed(&self, cmd: &str) -> bool {
        listed(cmd, &self.bash_allow, &[])
    }

    /// Alasan `cmd` tidak cocok dengan `--allow-bash`, untuk model dan pengguna (laporan pengguna 2026-12-16: tanpa itu model kecil
    /// menebak-nebak dan menyerah sebelum menjalankan perintah yang sebenarnya boleh). None bila cocok atau tidak ada daftar izin.
    pub fn bash_why_unlisted(&self, cmd: &str) -> Option<String> {
        if self.bash_allow.is_empty() || self.bash_listed(cmd) {
            return None;
        }
        let allowed = format!("allowed commands start with: {}", self.bash_allow.join(", "));
        if cmd.contains("$(") || cmd.contains('`') || cmd.contains("<(") || cmd.contains(">(") {
            return Some(format!("command substitution ($(...), backticks, <(...)) is never allowed here; {allowed}"));
        }
        for s in split_cmd(cmd) {
            if s.starts_with("for ") {
                continue;
            }
            let listed = self.bash_allow.iter().any(|p| starts(&s, p));
            if listed && writes_file(&s) {
                return Some(format!("`{s}` writes to a file with a redirect (only > /dev/null and 2>&1 are allowed); {allowed}"));
            }
            if !listed {
                return Some(format!("`{s}` is not allowed; {allowed}"));
            }
        }
        Some(allowed)
    }

    /// Awalan `--deny-bash` yang cocok, juga di dalam `bash -c "..."`/`sh -c`/`eval` (teksnya dipecah lagi).
    pub fn bash_denied(&self, cmd: &str) -> Option<&str> {
        if self.bash_deny.is_empty() {
            return None;
        }
        let mut segs = split_cmd(cmd);
        let mut i = 0;
        while i < segs.len() && i < 200 {
            let s = segs[i].clone();
            for pre in ["bash -c ", "sh -c ", "zsh -c ", "eval "] {
                if let Some(rest) = s.strip_prefix(pre) {
                    segs.extend(split_cmd(rest.trim_matches(|c| c == '"' || c == '\'')));
                }
            }
            let n = normalize(&s);
            if let Some(p) = self.bash_deny.iter().find(|p| starts(&s, p) || starts(&n, &normalize(p))) {
                return Some(p);
            }
            i += 1;
        }
        None
    }

    /// Teks opsi "selalu", atau None bila tidak ditawarkan.
    pub fn always_label(p: &Prepared) -> Option<&'static str> {
        match &p.action {
            _ if p.memory => Some("Ya, selalu simpan memori selama sesi"),
            _ if p.guarded => None,
            Action::Read { .. } | Action::List { .. } | Action::Grep { .. } | Action::Essence { .. } | Action::Job { .. } | Action::Pdf { .. } | Action::Look { .. } | Action::Task { .. } | Action::Ask { .. } => None,
            Action::Web { .. } => Some("Ya, selalu untuk akses internet selama sesi"),
            Action::Telegram { .. } => Some("Ya, selalu untuk kirim ke Telegram saya selama sesi"),
            Action::Browser { .. } => Some("Ya, selalu untuk browser (ekstensi llmy) selama sesi"),
            Action::Desktop { .. } => Some("Ya, selalu untuk mouse dan keyboard (m0x) selama sesi"),
            Action::Write { .. } => Some("Ya, selalu untuk edit di folder ini selama sesi"),
            Action::Bash { .. } => Some("Ya, selalu untuk perintah persis ini selama sesi"),
        }
    }

    pub fn remember(&mut self, p: &Prepared) {
        match &p.action {
            _ if p.memory => self.allow_memory = true,
            _ if p.guarded => {}
            Action::Read { .. } | Action::List { .. } | Action::Grep { .. } | Action::Essence { .. } | Action::Job { .. } | Action::Pdf { .. } | Action::Look { .. } | Action::Task { .. } | Action::Ask { .. } => {}
            Action::Web { .. } => self.allow_web = true,
            Action::Telegram { .. } => self.allow_telegram = true,
            Action::Browser { .. } => self.allow_browser = true,
            Action::Desktop { .. } => self.allow_desktop = true,
            Action::Write { .. } => self.allow_edit = true,
            Action::Bash { cmd, .. } => {
                self.bash_exact.insert(cmd.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bash(c: &str) -> Prepared {
        Prepared { action: Action::Bash { cmd: c.into(), timeout: 1, script: None }, title: "".into(), guarded: false, memory: false }
    }
    fn write(guarded: bool) -> Prepared {
        Prepared {
            action: Action::Write { path: "x".into(), old: None, new: "".into(), is_edit: false },
            title: "".into(),
            guarded,
            memory: false,
        }
    }

    #[test]
    fn selalu_dibatasi() {
        let mut p = Perm::default();
        assert!(!p.auto(&bash("ls")));
        p.remember(&bash("ls"));
        assert!(p.auto(&bash("ls")) && !p.auto(&bash("ls; rm -rf x")));
        p.remember(&write(true));
        assert!(!p.auto(&write(false)));
        let mut m = write(true);
        m.memory = true;
        assert!(!p.auto(&m));
        p.remember(&m);
        assert!(p.auto(&m) && !p.auto(&write(false)) && !p.auto(&write(true)));
        p.remember(&write(false));
        assert!(p.auto(&write(false)) && !p.auto(&write(true)));
    }

    #[test]
    fn izin_bash_per_awalan_dan_larangan() {
        let mut p = Perm { bash_allow: prefixes("./cekinbox.sh, ./cari.sh,./notif.sh"), bash_deny: prefixes("git push,git commit"), ..Default::default() };
        for ok in ["./cekinbox.sh", "./cekinbox.sh tandai 3", "./cari.sh x | ./notif.sh", "for i in 19 18 1; do ./cekinbox.sh tandai $i; done",
                   "A=1 ./cari.sh 'a; b'", "./cekinbox.sh && ./notif.sh \"selesai | ok\""] {
            assert!(p.auto(&bash(ok)), "{ok}");
        }
        // Pengalihan ke berkas menulis berkas apa saja; /dev/null dan salin fd tidak.
        for ok in ["./cekinbox.sh > /dev/null", "./cekinbox.sh 2>&1", "./cekinbox.sh >/dev/null 2>&1 | ./notif.sh", "./cekinbox.sh &>/dev/null",
                   "./notif.sh 'a > b'", "./cekinbox.sh 2> /dev/null"] {
            assert!(p.auto(&bash(ok)), "{ok}");
        }
        for no in ["./cekinbox.sh > hasil.txt", "./cekinbox.sh >> log", "./cekinbox.sh 2>err.txt", "./cekinbox.sh &> semua", "./cekinbox.sh >| x",
                   "./cekinbox.sh 1>x", "./cekinbox.sh >& x", "./cekinbox.sh | tee x"] {
            assert!(!p.auto(&bash(no)), "{no}");
        }
        for no in ["./cekinbox.sh; rm -rf x", "./cekinbox.shx", "rm x", "./cari.sh $(rm x)", "./cari.sh `id`", "for i in $(ls); do ./cari.sh $i; done",
                   "./cari.sh > >(sh)", "./cari.sh || curl x", "./cari.sh $(./cari.sh x)", "./cari.sh \"`./cari.sh`\"", ""] {
            assert!(!p.auto(&bash(no)), "{no}");
        }
        assert_eq!(p.bash_denied("git push origin main"), Some("git push"));
        assert_eq!(p.bash_denied("cd x && GIT_X=1 git  commit -m 'a'"), Some("git commit"));
        assert_eq!(p.bash_denied("echo $(git push)"), Some("git push"));
        assert_eq!(p.bash_denied("bash -c \"git push\""), Some("git push"));
        assert_eq!(p.bash_denied("if true; then git push; fi"), Some("git push"));
        assert_eq!(p.bash_denied("git status; ./notif.sh 'git push nanti'"), None);
        assert_eq!(p.bash_denied("git pushx"), None);
        // Laporan pengguna 2026-12-16 (v0.55.0): bentuk lain dari perintah yang sama.
        for v in ["git -C . push --dry-run origin HEAD", "git -c core.pager=cat push --dry-run origin HEAD", "env git push --dry-run origin HEAD",
                  "/usr/bin/git push --dry-run origin HEAD", "env -i A=1 git push", "sudo -u x git push", "nice -n 5 nohup git push", "timeout 30 git push",
                  "timeout -s KILL 30s /usr/bin/git --no-pager --git-dir=.git push", "git --work-tree . --git-dir .git push", "\"git\" push", "command git push"] {
            assert_eq!(p.bash_denied(v), Some("git push"), "{v}");
        }
        assert_eq!(p.bash_denied("git -C push status"), None);
        // Alasan penolakan --allow-bash: bagian yang tidak cocok dan daftar yang diizinkan.
        let why = |c: &str| p.bash_why_unlisted(c).unwrap_or_default();
        assert_eq!(why("./cekinbox.sh tandai 1; date"), "`date` is not allowed; allowed commands start with: ./cekinbox.sh, ./cari.sh, ./notif.sh");
        assert!(why("./cekinbox.sh > x").starts_with("`./cekinbox.sh > x` writes to a file"), "{}", why("./cekinbox.sh > x"));
        assert!(why("./cari.sh $(id)").starts_with("command substitution"));
        assert_eq!(p.bash_why_unlisted("./cekinbox.sh | ./notif.sh"), None);
        assert_eq!(p.bash_denied("env | grep push"), None);
        // Larangan juga berlaku di mode auto (diperiksa sebelum izin di agent), daftar izin tidak menimpanya.
        p.allow_bash = true;
        assert!(p.bash_denied("git push").is_some());
    }

    #[test]
    fn mode_auto_tidak_meloloskan_path_dijaga() {
        let p = Perm::default();
        let web = Prepared { action: Action::Web { tool: "curl".into(), args: serde_json::json!({}), lines: vec![] }, title: "".into(), guarded: false, memory: false };
        assert!(!p.auto(&bash("make")) && !p.auto(&write(false)) && !p.auto(&web));
        p.all.store(true, Ordering::Relaxed);
        assert!(p.auto(&bash("make")) && p.auto(&write(false)) && p.auto(&web));
        assert!(!p.auto(&write(true)));
        let mut m = write(true);
        m.memory = true;
        assert!(p.auto(&m));
        p.all.store(false, Ordering::Relaxed);
        assert!(!p.auto(&bash("make")));
    }
}
