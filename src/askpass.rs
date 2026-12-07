//! Password sudo dari perintah `bash` (usul pengguna 2026-12-08). Dulu `sudo` di `bash` menulis prompt ke terminal llmy (tampilan rusak)
//! lalu berhenti (SIGTTIN, grup proses latar) dan macet selamanya. Kini `bash` berjalan di sesi sendiri tanpa terminal (`sys::shell`), dan
//! di Linux interaktif llmy memasang jembatan:
//! - `sudo` di PATH `bash` = pembungkus yang menambah `-A` (sudo 1.9 tidak memakai `SUDO_ASKPASS` tanpa `-A` walau tanpa terminal);
//!   `-S` (password dari stdin) dan `-A` milik perintah dibiarkan;
//! - `SUDO_ASKPASS` = skrip yang menjalankan `llmy askpass`, yang meneruskan prompt sudo ke socket llmy dan mencetak jawabannya;
//! - llmy menampilkan kotak password tersamar (`Ev::Secret`); password hanya ditulis ke socket itu: tidak ke model, riwayat, sesi, atau disk.
//!
//! Model bisa menulis perintah apa pun, jadi server memeriksa peminta sebelum bertanya (`verify`): prosesnya binary llmy ini, induk
//! langsungnya `sudo` dengan euid 0 (tidak bisa dipalsukan tanpa root), dan stdout-nya pipa anonim yang tidak dipegang proses lain milik
//! pengguna (`exec llmy askpass > file` atau `> >(tee ...)` ditolak). Selain Linux: tanpa jembatan, sudo gagal cepat (tanpa terminal).

use crate::agent::Ev;
#[cfg(target_os = "linux")]
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::sync::mpsc::Sender;

/// Env untuk `bash`: PATH dengan pembungkus sudo di depan, `SUDO_ASKPASS`, alamat socket.
static ENV: OnceLock<Vec<(String, std::ffi::OsString)>> = OnceLock::new();
/// Pengguna menutup kotak password sejak perintah terakhir: hasil `bash` diberi catatan agar model tidak mengulang sudo.
static CANCELLED: AtomicBool = AtomicBool::new(false);
const SOCK_ENV: &str = "LLMY_ASKPASS_SOCK";

pub fn env() -> &'static [(String, std::ffi::OsString)] {
    ENV.get().map(Vec::as_slice).unwrap_or(&[])
}

pub fn take_cancelled() -> bool {
    CANCELLED.swap(false, Ordering::Relaxed)
}

#[cfg(target_os = "linux")]
fn on() -> bool {
    crate::provider::env("LLMY_SUDO").is_none_or(|v| v != "off")
}

/// Catatan untuk model bila sudo gagal karena password (dipanggil dengan keluaran `bash`).
pub fn note(out: &str) -> Option<&'static str> {
    if take_cancelled() {
        return Some("[llmy: the user closed the sudo password prompt. Do not run sudo again; ask the user how to continue.]");
    }
    let need = out.contains("a terminal is required to read the password") || out.contains("sudo: a password is required")
        || out.contains("no askpass program specified");
    need.then_some(if ENV.get().is_some() {
        "[llmy: sudo could not get a password. Do not retry in a loop; tell the user what needs root.]"
    } else {
        "[llmy: sudo needs the user's password, which cannot be typed in this run. Do not retry or pipe passwords; give the user the exact \
         command to run themselves, or find a way without sudo.]"
    })
}

#[cfg(target_os = "linux")]
/// `sudo` pertama di PATH selain pembungkus milik llmy.
fn real_sudo(skip: &Path) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).filter(|d| d != skip).map(|d| d.join("sudo")).find(|p| p.is_file())
}

#[cfg(target_os = "linux")]
fn quote(p: &Path) -> String {
    format!("'{}'", p.to_string_lossy().replace('\'', "'\\''"))
}

/// Pasang jembatan (hanya mode interaktif, Linux). Event UI dikirim lewat `tx`.
#[cfg(target_os = "linux")]
pub fn start(tx: Sender<Ev>) {
    use std::os::unix::fs::PermissionsExt;
    if !on() || ENV.get().is_some() {
        return;
    }
    let Some(dir) = crate::sys::state_dir().map(|d| d.join("askpass")) else { return };
    let bin = dir.join("bin");
    let Some(real) = real_sudo(&bin) else { return };
    let Ok(me) = std::env::current_exe() else { return };
    let me = PathBuf::from(me.to_string_lossy().trim_end_matches(" (deleted)").to_string());
    let ok = (|| -> std::io::Result<std::os::unix::net::UnixListener> {
        std::fs::create_dir_all(&bin)?;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        let sudo = format!(
            "#!/bin/sh\n# llmy: sudo tanpa terminal meminta password lewat llmy (-A); -S dan -A milik perintah dibiarkan.\nskip=0\nfor a in \"$@\"; do\n  \
             if [ $skip = 1 ]; then skip=0; continue; fi\n  case \"$a\" in\n    --) break ;;\n    --stdin|--askpass|-[!-]*S*|-[!-]*A*) exec {r} \"$@\" ;;\n    \
             -[ugpCDRTrtUh]) skip=1 ;;\n    -*) ;;\n    *) break ;;\n  esac\ndone\nexec {r} -A \"$@\"\n",
            r = quote(&real)
        );
        std::fs::write(bin.join("sudo"), sudo)?;
        std::fs::set_permissions(bin.join("sudo"), std::fs::Permissions::from_mode(0o700))?;
        std::fs::write(dir.join("llmy-askpass"), format!("#!/bin/sh\nexec {} askpass \"$@\"\n", quote(&me)))?;
        std::fs::set_permissions(dir.join("llmy-askpass"), std::fs::Permissions::from_mode(0o700))?;
        let sock = dir.join(format!("s-{}", std::process::id()));
        let _ = std::fs::remove_file(&sock);
        std::os::unix::net::UnixListener::bind(&sock)
    })();
    let Ok(listener) = ok else { return };
    let sock = dir.join(format!("s-{}", std::process::id()));
    let mut path = vec![bin];
    path.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()));
    let mut v = vec![("SUDO_ASKPASS".to_string(), dir.join("llmy-askpass").into_os_string()), (SOCK_ENV.to_string(), sock.clone().into_os_string())];
    if let Ok(p) = std::env::join_paths(path) {
        v.push(("PATH".into(), p));
    }
    let _ = ENV.set(v);
    std::thread::spawn(move || {
        let mut last: Option<(u32, u32)> = None;
        for c in listener.incoming().flatten() {
            serve(c, &me, &tx, &mut last);
        }
    });
}

#[cfg(not(target_os = "linux"))]
pub fn start(_tx: Sender<Ev>) {}

/// Hapus socket proses ini saat keluar.
pub fn stop() {
    if let Some((_, s)) = ENV.get().and_then(|v| v.iter().find(|(k, _)| k == SOCK_ENV)) {
        let _ = std::fs::remove_file(s);
    }
}

#[cfg(target_os = "linux")]
fn serve(mut c: std::os::unix::net::UnixStream, me: &Path, tx: &Sender<Ev>, last: &mut Option<(u32, u32)>) {
    use std::io::{BufRead, Read, Write};
    let _ = c.set_read_timeout(Some(std::time::Duration::from_secs(5)));
    // Protokol: prompt\n -> (periksa peminta) "v\n" -> peminta jadi non-dumpable, "r\n" -> (tanpa pelacak) kotak password -> password.
    let mut rd = std::io::BufReader::new((&c).take(1024));
    let mut prompt = String::new();
    let _ = rd.read_line(&mut prompt);
    let prompt = prompt.trim().to_string();
    let Some(pid) = peer_pid(&c) else { return };
    let deny = |why: &str| {
        let _ = tx.send(Ev::Info(format!("Permintaan password sudo ditolak ({why}).")));
    };
    let (sudo, cmd) = match verify(pid, me) {
        Ok(v) => v,
        Err(why) => return deny(why),
    };
    // Sesudah diperiksa (exe dan fd hanya terbaca selama proses masih dumpable), peminta menutup dirinya dari ptrace; pelacak yang
    // sempat menempel sebelumnya tetap menempel, jadi diperiksa di sini.
    let mut ready = String::new();
    if (&c).write_all(b"v\n").is_err() || rd.read_line(&mut ready).is_err() || ready.trim() != "r" {
        return;
    }
    if status(pid, "TracerPid:").as_deref() != Some("0") {
        return deny("proses askpass sedang dilacak");
    }
    // sudo meminta lagi dari proses yang sama = password tadi salah.
    let n = match *last {
        Some((p, n)) if p == sudo => n + 1,
        _ => 1,
    };
    *last = Some((sudo, n));
    let (reply, rx) = std::sync::mpsc::channel();
    if tx.send(Ev::Secret { prompt, cmd, attempt: n, reply }).is_err() {
        return;
    }
    match rx.recv_timeout(std::time::Duration::from_secs(600)) {
        Ok(Some(pw)) => {
            let _ = c.write_all(pw.as_bytes());
        }
        _ => CANCELLED.store(true, Ordering::Relaxed),
    }
}

#[cfg(target_os = "linux")]
fn peer_pid(c: &std::os::unix::net::UnixStream) -> Option<u32> {
    use std::os::fd::AsRawFd;
    let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: cred dan len milik kita, ukurannya benar untuk SO_PEERCRED.
    let r = unsafe { libc::getsockopt(c.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&mut cred as *mut libc::ucred).cast(), &mut len) };
    // SAFETY: getuid tanpa argumen, selalu berhasil.
    (r == 0 && cred.uid == unsafe { libc::getuid() } && cred.pid > 0).then_some(cred.pid as u32)
}

#[cfg(target_os = "linux")]
fn status(pid: u32, key: &str) -> Option<String> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    s.lines().find_map(|l| l.strip_prefix(key).map(|v| v.trim().to_string()))
}

#[cfg(target_os = "linux")]
/// Peminta sah: binary llmy ini, induknya sudo dengan euid 0, stdout pipa yang hanya dipegang dirinya (di antara proses pengguna).
/// Hasil: pid sudo, perintah sudo (dari cmdline-nya, terbaca walau milik root).
fn verify(pid: u32, me: &Path) -> Result<(u32, String), &'static str> {
    let exe = std::fs::read_link(format!("/proc/{pid}/exe")).map_err(|_| "proses tidak terbaca")?;
    if Path::new(exe.to_string_lossy().trim_end_matches(" (deleted)")) != me {
        return Err("bukan llmy askpass");
    }
    let ppid: u32 = status(pid, "PPid:").and_then(|v| v.parse().ok()).ok_or("induk tidak terbaca")?;
    let euid = status(ppid, "Uid:").and_then(|v| v.split_whitespace().nth(1).map(str::to_string));
    if status(ppid, "Name:").as_deref() != Some("sudo") || euid.as_deref() != Some("0") {
        return Err("bukan dari sudo");
    }
    let out = std::fs::read_link(format!("/proc/{pid}/fd/1")).map_err(|_| "stdout tidak terbaca")?;
    let out = out.to_string_lossy().to_string();
    if !out.starts_with("pipe:[") {
        return Err("keluaran bukan ke sudo");
    }
    // Ujung lain pipa dipegang sudo (root, fd-nya tidak terbaca); proses pengguna lain yang memegangnya = penyadap.
    for d in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(p) = d.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { continue };
        if p == pid {
            continue;
        }
        for f in std::fs::read_dir(d.path().join("fd")).into_iter().flatten().flatten() {
            if std::fs::read_link(f.path()).is_ok_and(|l| l.to_string_lossy() == out) {
                return Err("keluaran disadap proses lain");
            }
        }
    }
    let cmd = std::fs::read(format!("/proc/{ppid}/cmdline")).unwrap_or_default();
    let mut cmd: Vec<String> = cmd.split(|b| *b == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
    // Pembungkus llmy memanggil /usr/bin/sudo -A ...: tampilkan seperti yang ditulis (`sudo ...`).
    if let Some(a) = cmd.first_mut() {
        *a = "sudo".into();
    }
    if cmd.get(1).is_some_and(|a| a == "-A") {
        cmd.remove(1);
    }
    Ok((ppid, cmd.join(" ")))
}

/// `llmy askpass <prompt>`: dipanggil sudo (lewat `SUDO_ASKPASS`). Jawaban kosong / tanpa llmy = gagal (sudo: "no password was provided").
pub fn client(args: &[String]) -> i32 {
    #[cfg(unix)]
    {
        use std::io::{Read, Write};
        let Some(sock) = std::env::var_os(SOCK_ENV) else { return 1 };
        let Ok(mut c) = std::os::unix::net::UnixStream::connect(sock) else { return 1 };
        let _ = writeln!(c, "{}", args.join(" ").replace(['\r', '\n'], " "));
        let mut ok = [0u8; 2];
        if c.read_exact(&mut ok).is_err() || &ok != b"v\n" {
            return 1;
        }
        // Sudah diperiksa llmy. Leluhur proses ini (bash yang menjalankan sudo) boleh men-ptrace keturunannya (Yama ptrace_scope 1):
        // tanpa ini password bisa dibaca dari memori. Non-dumpable = hanya root.
        #[cfg(target_os = "linux")]
        // SAFETY: prctl dengan argumen bilangan, tanpa pointer.
        unsafe {
            libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0);
        }
        if c.write_all(b"r\n").is_err() {
            return 1;
        }
        let mut pw = String::new();
        if c.read_to_string(&mut pw).is_err() || pw.is_empty() {
            return 1;
        }
        let mut o = std::io::stdout();
        let _ = o.write_all(pw.as_bytes()).and_then(|_| o.write_all(b"\n")).and_then(|_| o.flush());
        0
    }
    #[cfg(not(unix))]
    {
        let _ = args;
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catatan_sudo_gagal() {
        assert!(note("sudo: a terminal is required to read the password; either use").unwrap().contains("cannot be typed"));
        assert!(note("ok").is_none());
        CANCELLED.store(true, Ordering::Relaxed);
        assert!(note("ok").unwrap().contains("closed the sudo password prompt"));
        assert!(note("ok").is_none());
    }
}
