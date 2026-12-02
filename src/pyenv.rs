//! Python lewat uv bila tersedia (2026-12-02, usul pengguna): gerbang uji (pytest selalu ada, dependensi proyek
//! dari `.venv`/`uv.lock`/`requirements.txt`), tool `script`, dan `pip install` di `bash` yang dialihkan ke `.venv`
//! folder kerja (pip ke Python sistem ditolak PEP 668 di distro baru). Setiap perintah uv didahului probe cepat dan
//! punya cadangan `python3`, jadi tanpa uv atau tanpa jaringan perilakunya sama dengan sebelumnya.
//! `LLMY_PYTHON=system` mematikan semua ini.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Perintah uv untuk shell (`uv` di PATH atau uv milik llmy), atau None.
pub fn uv() -> Option<&'static str> {
    static UV: OnceLock<Option<String>> = OnceLock::new();
    UV.get_or_init(|| {
        if crate::provider::env("LLMY_PYTHON").as_deref() == Some("system") {
            return None;
        }
        let ok = |c: &str| {
            std::process::Command::new(c).arg("--version").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success())
        };
        if ok("uv") {
            return Some("uv".into());
        }
        let name = if cfg!(windows) { "uv.exe" } else { "uv" };
        let own: PathBuf = crate::searx::dir()?.join("bin").join(name);
        (own.is_file() && ok(&own.to_string_lossy())).then(|| own.to_string_lossy().into_owned())
    })
    .as_deref()
}

fn q(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Argumen uv untuk lingkungan proyek di `dir`: `.venv` yang ada, proyek uv (`uv.lock`), `requirements.txt`, atau
/// lingkungan sementara (`--no-project`, di cache uv; tidak menulis apa pun ke folder proyek).
pub fn env_args(dir: &Path) -> String {
    if dir.join(".venv").is_dir() {
        let py = if cfg!(windows) { ".venv/Scripts/python.exe" } else { ".venv/bin/python" };
        return format!("--no-project --python {py}");
    }
    if dir.join("uv.lock").is_file() {
        return String::new();
    }
    if dir.join("requirements.txt").is_file() {
        return "--no-project --with-requirements requirements.txt".into();
    }
    "--no-project".into()
}

/// Perintah uji Python: lewat uv bila probe berhasil, selain itu `fallback` (perilaku lama).
pub fn pytest_cmd(dir: &Path, fallback: &str) -> String {
    let Some(uv) = uv() else { return fallback.into() };
    let run = format!("{} run --quiet {} --with pytest", q(uv), env_args(dir));
    format!("if {run} python -c 'import pytest' >/dev/null 2>&1; then {run} python -m pytest -q -x 2>&1; else {fallback}; fi")
}

/// Pembuka perintah `script` Python (kode lewat stdin): uv bila probe berhasil, selain itu python3/python.
pub fn script_runner() -> String {
    let sys = "if python3 -c '' 2>/dev/null; then P=python3; else P=python; fi; PYTHONUTF8=1 \"$P\" -";
    match uv() {
        Some(uv) => {
            let run = format!("{} run --quiet --no-project", q(uv));
            format!("if {run} python -c '' >/dev/null 2>&1; then PYTHONUTF8=1 {run} python -; else {sys}; fi")
        }
        None => sys.into(),
    }
}

/// `pip install ...` sederhana -> `uv pip install` ke `.venv` folder kerja. None bila bukan pip install yang sederhana
/// (ada pipa, `;`, substitusi, dsb.) atau uv tidak ada. Flag yang memaksa Python sistem dibuang.
pub fn pip_rewrite(cmd: &str) -> Option<String> {
    let uv = uv()?;
    let c = cmd.trim();
    if c.contains(['|', ';', '`', '$', '>', '<', '&', '\n']) {
        return None;
    }
    let w: Vec<&str> = c.split_whitespace().collect();
    let rest = match w.as_slice() {
        ["pip" | "pip3", "install", r @ ..] => r,
        ["python" | "python3", "-m", "pip", "install", r @ ..] => r,
        _ => return None,
    };
    let args: Vec<String> = rest
        .iter()
        .filter(|a| !matches!(**a, "--break-system-packages" | "--user" | "-U" | "--upgrade" | "-q" | "--quiet"))
        .map(|a| q(a))
        .collect();
    if args.is_empty() || args.iter().any(|a| a.starts_with("'-") && a != "'-r'" && a != "'-e'") {
        return None;
    }
    let py = if cfg!(windows) { ".venv/Scripts/python.exe" } else { ".venv/bin/python" };
    Some(format!("{{ [ -d .venv ] || {u} venv --quiet .venv; }} && {u} pip install --python {py} {}", args.join(" "), u = q(uv)))
}

/// Catatan untuk model sesudah `pip install` dialihkan.
pub const PIP_NOTE: &str = "llmy ran this with uv: the packages are in ./.venv (pip into the system Python is blocked on many systems). \
Run Python with `uv run --no-project --python .venv/bin/python <file>` or `.venv/bin/python <file>`; tests run in .venv automatically.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pip_dialihkan_hanya_yang_sederhana() {
        // Tanpa uv (env uji tidak menjamin), uji bentuk perintah lewat argumen langsung.
        if uv().is_none() {
            assert!(pip_rewrite("pip install requests").is_none());
            return;
        }
        let r = pip_rewrite("pip install --break-system-packages requests==2.32 numpy").unwrap();
        assert!(r.contains("pip install --python") && r.contains("'requests==2.32' 'numpy'") && !r.contains("break-system"), "{r}");
        assert!(pip_rewrite("python3 -m pip install -r requirements.txt").unwrap().contains("'-r' 'requirements.txt'"));
        for c in ["pip install x | tee log", "pip install x; rm -rf y", "pip list", "pip install --index-url http://x y", "pip install"] {
            assert!(pip_rewrite(c).is_none(), "{c}");
        }
    }

    #[test]
    fn lingkungan_menurut_isi_folder() {
        let d = std::env::temp_dir().join(format!("llmy-pyenv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(env_args(&d), "--no-project");
        std::fs::write(d.join("requirements.txt"), "requests\n").unwrap();
        assert_eq!(env_args(&d), "--no-project --with-requirements requirements.txt");
        std::fs::write(d.join("uv.lock"), "").unwrap();
        assert_eq!(env_args(&d), "");
        std::fs::create_dir_all(d.join(".venv")).unwrap();
        assert!(env_args(&d).starts_with("--no-project --python .venv"));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
