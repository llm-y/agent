//! Perbedaan antar sistem operasi, dikumpulkan di satu tempat.

use std::path::PathBuf;
use std::process::Command;

fn abs(k: &str) -> Option<PathBuf> {
    std::env::var_os(k).map(PathBuf::from).filter(|p| p.is_absolute())
}

/// Subperintah yang hanya mencetak (`pdf`, `bib`, `stats`, daftar sesi): keluaran ke pipa yang ditutup (`| head`) mengakhiri llmy
/// diam-diam seperti `cat`, bukan panic "Broken pipe". Tidak untuk mode agent: di sana llmy menulis ke stdin proses anak.
pub fn quiet_sigpipe() {
    #[cfg(unix)]
    // SAFETY: mengembalikan aksi bawaan sinyal sebelum thread lain dibuat.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
}

/// Program di PATH.
pub fn which(name: &str) -> Option<PathBuf> {
    crate::tectonic::on_path(name)
}

/// Proses berjalan sebagai root (Unix).
pub fn is_root() -> bool {
    #[cfg(unix)]
    {
        // SAFETY: geteuid tidak punya prasyarat dan tidak gagal.
        unsafe { libc::geteuid() == 0 }
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// FNV-1a 64 bit; hasilnya sama di semua versi dan sistem.
pub fn fnv(b: &[u8]) -> u64 {
    b.iter().fold(0xcbf29ce484222325, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3))
}

pub fn home() -> Option<PathBuf> {
    abs("HOME").or_else(|| abs("USERPROFILE"))
}

pub fn state_dir() -> Option<PathBuf> {
    abs("XDG_STATE_HOME")
        .or_else(|| if cfg!(windows) { abs("LOCALAPPDATA") } else { None })
        .or_else(|| home().map(|h| h.join(".local/state")))
        .map(|p| p.join("llmy"))
}

pub fn config_dir() -> Option<PathBuf> {
    abs("XDG_CONFIG_HOME")
        .or_else(|| if cfg!(windows) { abs("APPDATA") } else { None })
        .or_else(|| home().map(|h| h.join(".config")))
        .map(|p| p.join("llmy"))
}

/// Matikan proses beserta turunannya.
#[cfg(unix)]
pub fn kill_tree(pid: u32) {
    // Anak dijalankan sebagai pemimpin grup, jadi pid = pgid.
    // SAFETY: kill() tidak menyentuh memori; pid > 1 sehingga -pid hanya grup itu.
    if pid > 1 {
        unsafe { libc::kill(-(pid as i32), libc::SIGKILL) };
    }
}

#[cfg(windows)]
pub fn kill_tree(pid: u32) {
    let _ = Command::new("taskkill")
        .args(["/T", "/F", "/PID", &pid.to_string()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

/// `bash` di sesi sendiri (`setsid`, juga pemimpin grup proses: `kill_tree` tetap kena semua anaknya), tanpa terminal pengendali:
/// `sudo`, `ssh`, editor yang membuka /dev/tty dulu menulis ke terminal llmy lalu berhenti (SIGTTIN, grup latar) selamanya
/// (2026-12-08, `sudo` macet di status T). Kini gagal cepat, atau sudo meminta password lewat llmy (`askpass.rs`).
#[cfg(unix)]
pub fn shell() -> Command {
    use std::os::unix::process::CommandExt;
    let mut c = Command::new("bash");
    // SAFETY: setsid aman dipanggil di antara fork dan exec (async-signal-safe), tanpa alokasi.
    unsafe {
        c.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    c
}

/// `bash` di PATH Windows bisa berarti WSL, yang melihat sistem berkas berbeda.
/// Utamakan Git Bash.
#[cfg(windows)]
pub fn shell() -> Command {
    let git = ["ProgramFiles", "ProgramW6432", "LOCALAPPDATA"].iter().filter_map(|k| abs(k)).flat_map(|p| {
        [p.join("Git/bin/bash.exe"), p.join("Programs/Git/bin/bash.exe")]
    });
    let path = abs("LLMY_BASH").into_iter().chain(git).find(|p| p.is_file());
    Command::new(path.unwrap_or_else(|| "bash".into()))
}

/// Jalankan proses yang tetap hidup setelah llmy keluar dan tidak ikut terkena Ctrl-C di terminal
/// (server SearXNG milik llmy). Di Unix jadi pemimpin grup sendiri, jadi `kill_tree(pid)` mematikannya.
#[cfg(unix)]
pub fn spawn_detached(c: &mut Command) -> std::io::Result<std::process::Child> {
    use std::os::unix::process::CommandExt;
    c.process_group(0).spawn()
}

/// Windows mewariskan semua handle yang bisa diwariskan ke proses anak, termasuk stdout/stderr llmy
/// sendiri. Server yang hidup lebih lama dari llmy lalu memegang pipa itu, dan program yang membaca
/// keluaran `llmy -p` menunggu selamanya (terlihat di CI). Selama spawn, ketiga handle itu dibuat tidak
/// diwariskan, lalu dipulihkan.
#[cfg(windows)]
pub fn spawn_detached(c: &mut Command) -> std::io::Result<std::process::Child> {
    use std::os::windows::process::CommandExt;
    type Handle = *mut std::ffi::c_void;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(n: u32) -> Handle;
        fn GetHandleInformation(h: Handle, flags: *mut u32) -> i32;
        fn SetHandleInformation(h: Handle, mask: u32, flags: u32) -> i32;
    }
    // Bukan DETACHED_PROCESS: proses tanpa konsol yang menjalankan program konsol (peluncur `venv\Scripts\python.exe`
    // menjalankan python.exe asli sebagai anak) membuat Windows membuka jendela konsol baru yang terlihat. CREATE_NO_WINDOW
    // memberi konsol tersembunyi yang diwarisi anak-anaknya, tetap terpisah dari konsol llmy (Ctrl+C tidak sampai).
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const HANDLE_FLAG_INHERIT: u32 = 1;
    let mut off = vec![];
    for n in [-10i32, -11, -12] {
        // SAFETY: GetStdHandle tidak menyentuh memori; flags menunjuk ke variabel lokal yang valid.
        unsafe {
            let h = GetStdHandle(n as u32);
            let mut flags = 0u32;
            if !h.is_null() && h as isize != -1 && GetHandleInformation(h, &mut flags) != 0 && flags & HANDLE_FLAG_INHERIT != 0 {
                SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0);
                off.push(h);
            }
        }
    }
    let r = c.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP).spawn();
    for h in off {
        // SAFETY: handle yang sama, masih milik proses ini.
        unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) };
    }
    r
}

/// Proses pemasang dalam grup sendiri, supaya pembatalan mematikan turunannya juga.
#[cfg(unix)]
pub fn own_group(c: &mut Command) {
    use std::os::unix::process::CommandExt;
    c.process_group(0);
}

#[cfg(windows)]
pub fn own_group(_: &mut Command) {}

/// Sinyal berhenti: jalankan `f`, lalu keluar. Di Windows Ctrl-C sudah sampai ke
/// seluruh proses di konsol yang sama, jadi tidak perlu apa-apa.
/// Tutup fd warisan di atas stderr. `s` membocorkan master pty (`/dev/ptmx`) ke program di dalamnya: bila server `s` mati,
/// llmy sendiri memegang master itu, terminalnya tidak pernah putus, dan tulisan ke layar tertahan selamanya (proses uji
/// yatim 2026-11 dan 2026-12-04). Dipanggil paling awal di `main`, sebelum file atau thread apa pun dibuka.
#[cfg(unix)]
pub fn close_inherited() {
    for fd in 3..1024 {
        // SAFETY: belum ada fd milik program ini di atas 2 saat dipanggil.
        unsafe { libc::close(fd) };
    }
}

#[cfg(not(unix))]
pub fn close_inherited() {}

/// Ujung tulis pipe sinyal (self-pipe) untuk `on_signal`.
#[cfg(unix)]
static SIG_FD: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);

#[cfg(unix)]
extern "C" fn sig_handler(sig: libc::c_int) {
    let fd = SIG_FD.load(std::sync::atomic::Ordering::Relaxed);
    if fd >= 0 {
        let b = sig as u8;
        // SAFETY: write(2) aman dipanggil dari handler sinyal; pointer ke byte lokal.
        unsafe { libc::write(fd, (&b as *const u8).cast(), 1) };
    }
}

/// SIGINT/SIGTERM/SIGHUP -> `f`, lalu keluar 128+sinyal. Handler + self-pipe, bukan sigwait dengan mask terblokir: mask yang diblokir diwarisi
/// proses anak lewat exec (terbukti 2026-12-20: anak `bash` llmy ber-SigBlk 0x4003, jadi server/skrip/jiggle yang dijalankan llmy kebal
/// SIGTERM, Ctrl+C, dan `timeout`). Handler sinyal yang ditangkap kembali ke bawaan di proses anak saat exec.
#[cfg(unix)]
pub fn on_signal(f: impl FnOnce() + Send + 'static) {
    let mut fds = [0 as libc::c_int; 2];
    // SAFETY: `fds` dua elemen; fcntl/sigaction dengan argumen yang diinisialisasi.
    unsafe {
        if libc::pipe(fds.as_mut_ptr()) != 0 {
            return;
        }
        for fd in fds {
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        }
        SIG_FD.store(fds[1], std::sync::atomic::Ordering::Relaxed);
        let mut sa = std::mem::zeroed::<libc::sigaction>();
        sa.sa_sigaction = sig_handler as *const () as usize;
        sa.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&mut sa.sa_mask);
        for s in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            libc::sigaction(s, &sa, std::ptr::null_mut());
        }
    }
    let rd = fds[0];
    std::thread::spawn(move || {
        let mut b = 0u8;
        loop {
            // SAFETY: membaca satu byte ke variabel lokal.
            let n = unsafe { libc::read(rd, (&mut b as *mut u8).cast(), 1) };
            if n == 1 {
                break;
            }
            if n < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            return;
        }
        f();
        std::process::exit(128 + i32::from(b));
    });
}

#[cfg(windows)]
pub fn on_signal(_: impl FnOnce() + Send + 'static) {}

/// Buat folder dan file yang hanya bisa dibaca pemiliknya (di Windows mengikuti
/// izin folder profil pengguna).
pub fn private_dir(p: &std::path::Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.recursive(true).create(p)
}

pub fn private_file(p: &std::path::Path) -> std::io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    // `read` perlu agar penguncian berfungsi di semua sistem.
    o.read(true).append(true).create_new(true).open(p)
}
