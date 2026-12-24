//! Proxy jaringan untuk `http.rs` (2026-12-21, usul pengguna): HTTP (CONNECT untuk https, bentuk absolut untuk http), HTTPS (TLS ke
//! proxy lalu CONNECT), SOCKS5 (`socks5://` DNS di komputer ini, `socks5h://` DNS di proxy), login `user:pass@`.
//! Sumber: `--proxy`/`LLMY_PROXY` (ditulis ke variabel standar sehingga curl/git/uv yang dijalankan llmy ikut), lalu `HTTPS_PROXY`,
//! `HTTP_PROXY`, `ALL_PROXY` (huruf besar/kecil) dengan `NO_PROXY`, lalu (Windows) proxy sistem di registry. Alamat komputer ini
//! (Ollama, llama.cpp lokal) tidak pernah lewat proxy. `ur`/`ur:<negara>` = proxy URnetwork milik akun pengguna (`ur.rs`); `/proxy`
//! mengganti proxy di tengah sesi (`set_live`), juga untuk `bash` (`child_env`).

use std::io::{Read, Write};
use std::sync::OnceLock;

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Http,
    Https,
    /// `remote_dns`: nama host dikirim ke proxy (`socks5h`), bukan alamat IP hasil DNS komputer ini.
    Socks5 { remote_dns: bool },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Proxy {
    pub kind: Kind,
    /// Tanpa kurung siku untuk IPv6.
    pub host: String,
    pub port: u16,
    pub auth: Option<(String, String)>,
}

impl Proxy {
    pub fn addr(&self) -> String {
        if self.host.contains(':') { format!("[{}]:{}", self.host, self.port) } else { format!("{}:{}", self.host, self.port) }
    }

    /// Alamat untuk pesan dan layar: tanpa user/password, dan label host yang berupa kredensial disamarkan (`mask_host`).
    pub fn shown(&self) -> String {
        let s = match self.kind {
            Kind::Http => "http",
            Kind::Https => "https",
            Kind::Socks5 { remote_dns: false } => "socks5",
            Kind::Socks5 { remote_dns: true } => "socks5h",
        };
        let p = Proxy { host: mask_host(&self.host), ..self.clone() };
        format!("{s}://{}", p.addr())
    }

    fn basic(&self) -> Option<String> {
        self.auth.as_ref().map(|(u, p)| format!("Basic {}", crate::pdf::b64_of(format!("{u}:{p}").as_bytes())))
    }
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(std::str::from_utf8(&b[i + 1..(i + 3).min(b.len())]).unwrap_or(""), 16)
        {
            out.push(v);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Alamat proxy seperti curl: tanpa skema = http; port bawaan 1080 (https 443).
pub fn parse(url: &str) -> Result<Proxy, String> {
    let u = url.trim();
    let bad = |m: &str| Err(format!("alamat proxy tidak valid ({m}): {}", redact(u)));
    let (scheme, rest) = match u.split_once("://") {
        Some((s, r)) => (s.to_ascii_lowercase(), r),
        None => ("http".to_string(), u),
    };
    let kind = match scheme.as_str() {
        "http" => Kind::Http,
        "https" => Kind::Https,
        "socks5" => Kind::Socks5 { remote_dns: false },
        "socks5h" => Kind::Socks5 { remote_dns: true },
        "socks4" | "socks4a" | "socks" => return bad("SOCKS4 tidak didukung; pakai socks5:// atau socks5h://"),
        _ => return bad("skema harus http, https, socks5, atau socks5h"),
    };
    let rest = rest.split(['/', '?', '#']).next().unwrap_or("");
    let (auth, hostport) = match rest.rsplit_once('@') {
        Some((a, h)) => {
            let (user, pass) = a.split_once(':').unwrap_or((a, ""));
            (Some((pct_decode(user), pct_decode(pass))), h)
        }
        None => (None, rest),
    };
    let (host, port) = if let Some(v6) = hostport.strip_prefix('[') {
        let Some((h, after)) = v6.split_once(']') else { return bad("kurung IPv6") };
        (h.to_string(), after.strip_prefix(':'))
    } else {
        match hostport.rsplit_once(':') {
            Some((h, p)) => (h.to_string(), Some(p)),
            None => (hostport.to_string(), None),
        }
    };
    if host.is_empty() || host.contains(|c: char| c.is_whitespace() || c.is_control()) {
        return bad("host kosong");
    }
    let port = match port {
        Some(p) => match p.parse::<u16>() {
            Ok(n) if n > 0 => n,
            _ => return bad("port"),
        },
        None if kind == Kind::Https => 443,
        None => 1080,
    };
    Ok(Proxy { kind, host: host.to_ascii_lowercase(), port, auth })
}

/// Label host yang berupa kredensial: URnetwork menaruh token proxy HTTPS sebagai subdomain (58 huruf/angka acak di depan
/// `by-<region>-...bringyour.com`). Label >= 24 karakter, hanya huruf/angka, berisi huruf dan angka; nama host biasa jarang begitu.
fn secret_label(l: &str) -> bool {
    l.len() >= 24 && l.bytes().all(|b| b.is_ascii_alphanumeric()) && l.bytes().any(|b| b.is_ascii_digit()) && l.bytes().any(|b| b.is_ascii_alphabetic())
}

/// Nama host (boleh dengan `:port`) dengan label kredensial diganti `***`.
pub fn mask_host(h: &str) -> String {
    h.split('.').map(|l| if secret_label(l.split(':').next().unwrap_or(l)) { "***" } else { l }).collect::<Vec<_>>().join(".")
}

/// Alamat proxy dengan password (dan label host kredensial) disamarkan, untuk pesan galat dan layar.
pub fn redact(url: &str) -> String {
    let (scheme, rest) = match url.find("://") {
        Some(s) => (&url[..s + 3], &url[s + 3..]),
        None => ("", url),
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (auth, tail) = rest.split_at(end);
    match auth.rfind('@') {
        Some(a) if !scheme.is_empty() => {
            let user = auth[..a].split(':').next().unwrap_or("");
            format!("{scheme}{user}:***@{}{tail}", mask_host(&auth[a + 1..]))
        }
        Some(a) => format!("***@{}{tail}", mask_host(&auth[a + 1..])),
        None => format!("{scheme}{}{tail}", mask_host(auth)),
    }
}

fn env(names: &[&str]) -> Option<(String, String)> {
    names.iter().find_map(|n| std::env::var(n).ok().filter(|v| !v.trim().is_empty()).map(|v| (n.to_string(), v)))
}

static OFF: OnceLock<bool> = OnceLock::new();
/// Alamat dari `--proxy`/`LLMY_PROXY` dan asalnya untuk layar ("--proxy", "URnetwork Indonesia (LLMY_PROXY)"), bukan nama
/// variabel standar tempat alamat itu ditulis.
static ORIGIN: OnceLock<(String, String)> = OnceLock::new();
/// `/proxy` di tengah sesi: None = belum diubah; Some(None) = tanpa proxy; Some(Some((alamat, asal))).
type Live = Option<Option<(String, String)>>;
static LIVE: std::sync::RwLock<Live> = std::sync::RwLock::new(None);

const VARS: [&str; 6] = ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"];

/// `--proxy`/`LLMY_PROXY` saat mulai, sebelum thread lain ada: `off` membuang variabel proxy (juga dari proses anak) dan mengabaikan
/// proxy sistem; `ur`/`ur:<negara>` diambil dari akun URnetwork (`UR_API_KEY`); alamat lain ditulis ke variabel standar sehingga
/// curl, git, uv yang dijalankan llmy memakai proxy yang sama. Gagal = llmy berhenti (tidak pernah diam-diam langsung).
pub fn apply(cli: Option<&str>) -> Result<(), String> {
    let (v, from) = match cli {
        Some(c) => (c.to_string(), "--proxy"),
        None => match std::env::var("LLMY_PROXY").ok().filter(|v| !v.trim().is_empty()) {
            Some(v) => (v, "LLMY_PROXY"),
            None => return Ok(()),
        },
    };
    if matches!(v.trim().to_ascii_lowercase().as_str(), "off" | "none" | "no") {
        let _ = OFF.set(true);
        for k in VARS {
            // SAFETY: dipanggil di awal main, sebelum thread lain dibuat.
            unsafe { std::env::remove_var(k) };
        }
        return Ok(());
    }
    let low = v.trim().to_ascii_lowercase();
    let (url, label) = match crate::ur::spec(&v) {
        _ if low == "tor" => {
            let mut say = |m: &str| eprintln!("llmy: {m}");
            let u = crate::tor::start(&mut say, &crate::cancel::Cancel::default()).map_err(|e| format!("proxy tor: {e}"))?;
            // SAFETY: dipanggil di awal main, sebelum thread lain dibuat.
            unsafe { std::env::set_var("LLMY_PROXY", format!("socks5h://127.0.0.1:{u}")) };
            (format!("socks5h://127.0.0.1:{u}"), format!("Tor, {from}"))
        }
        _ if crate::tor::warp(&v).is_some() => {
            let u = crate::tor::warp(&v).unwrap_or_else(|| Err(String::new())).map_err(|e| format!("proxy {}: {e}", v.trim()))?;
            (u, format!("Cloudflare WARP, {from}"))
        }
        Some(country) => {
            let c = crate::ur::connect(country.as_deref(), false, &crate::cancel::Cancel::default()).map_err(|e| format!("proxy {}: {e}", v.trim()))?;
            // Proses llmy anak (di bash) memakai alamat yang sama tanpa bertanya ke URnetwork lagi.
            // SAFETY: dipanggil di awal main, sebelum thread lain dibuat.
            unsafe { std::env::set_var("LLMY_PROXY", &c.url) };
            (c.url, format!("URnetwork {}, {from}", c.place))
        }
        None => (v.trim().to_string(), from.to_string()),
    };
    parse(&url)?;
    for k in VARS {
        // SAFETY: dipanggil di awal main, sebelum thread lain dibuat.
        unsafe { std::env::set_var(k, &url) };
    }
    let _ = ORIGIN.set((url, label));
    Ok(())
}

/// Ganti proxy di tengah sesi (`/proxy`): None = tanpa proxy; Some((alamat, asal untuk layar)). Berlaku untuk koneksi berikutnya
/// (`http.rs` tidak menyimpan koneksi) dan perintah `bash` berikutnya (`child_env`).
pub fn set_live(v: Option<(String, String)>) -> Result<(), String> {
    if let Some((u, _)) = &v {
        parse(u)?;
    }
    *LIVE.write().unwrap_or_else(|e| e.into_inner()) = Some(v);
    Ok(())
}

pub(crate) fn live() -> Live {
    LIVE.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Permintaan pengguna meminta proxy/VPN lewat kalimat (menu `/proxy` ditawarkan kode, bukan model): pilihan yang disorot di menu,
/// "tor", "warp", "ur", "off", atau "" (umum). Sengaja sempit: "pakai proxy nginx" atau "warp-level" bukan permintaan proxy llmy.
pub fn wanted(text: &str) -> Option<&'static str> {
    static RE: OnceLock<[(&str, regex_lite::Regex); 5]> = OnceLock::new();
    const VERB: &str = r"lewat|pakai|via|gunakan|memakai|menggunakan|sambung(kan)?|tersambung|konek(kan)?|aktifkan|nyalakan|hidupkan|use|using|through|over|connect(ed)?|enable";
    let re = RE.get_or_init(|| {
        let r = |s: String| regex_lite::Regex::new(&format!("(?i){s}")).unwrap();
        [
            ("off", r(r"\b(matikan|nonaktifkan|lepas(kan)?|disable|turn\s+off|stop\s+using)\s+(dulu\s+|the\s+)?(proxy|vpn|tor|warp|urnetwork)\b".into())),
            ("ur", r(r"\bur\.io\b|\burnetwork\b|\bur network\b|\b(proxy|vpn)\s+ur\b".into())),
            ("tor", r(format!(r"\b({VERB})\s+(ke\s+|to\s+|the\s+)?(jaringan\s+)?tor\b|\b(proxy|jaringan)\s+tor\b|\btor\s+(proxy|network)\b"))),
            ("warp", r(r"\bcloudflare\s+warp\b|\b(proxy|vpn)\s+warp\b|\bwarp\s+(proxy|vpn)\b".into())),
            ("", r(format!(
                r"\b({VERB})\s+(ke\s+|to\s+)?(sebuah\s+|a\s+)?vpn\b|\bvpn\s+gratis(an)?\b|\bfree\s+vpn\b|\b(ganti|ubah|atur|change)\s+(alamat\s+)?(proxy|vpn)\b|\b(sembunyikan|samarkan|hide|mask)\s+(alamat\s+)?ip\b|\bproxy\s+llmy\b|\bip\s+(luar\s+negeri|negara\s+lain)\b"
            ))),
        ]
    });
    re.iter().find(|(_, r)| r.is_match(text)).map(|(k, _)| *k)
}

/// Pilihan yang diminta sudah berlaku (tidak perlu ditawarkan lagi).
pub fn active(kind: &str) -> bool {
    match (kind, for_target("example.com", true)) {
        ("off", Ok(None)) => true,
        ("tor", Ok(Some((_, l)))) => l.starts_with("Tor"),
        ("warp", Ok(Some((_, l)))) => l.starts_with("Cloudflare WARP"),
        ("ur", Ok(Some((_, l)))) => l.starts_with("URnetwork"),
        _ => false,
    }
}

/// Sekali per proses untuk tiap pilihan.
pub fn offer_once(kind: &str) -> bool {
    static SEEN: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
    let bit = 1u8 << ["off", "ur", "tor", "warp", ""].iter().position(|k| *k == kind).unwrap_or(4);
    SEEN.fetch_or(bit, std::sync::atomic::Ordering::Relaxed) & bit == 0
}

/// Proxy pilihan `/proxy` untuk proses anak: variabel standar diganti atau dibuang. Tanpa `/proxy`: env proses ini apa adanya.
pub fn child_env(c: &mut std::process::Command) {
    match live() {
        Some(Some((u, _))) => {
            for k in VARS {
                c.env(k, &u);
            }
            c.env("LLMY_PROXY", &u);
        }
        Some(None) => {
            for k in VARS {
                c.env_remove(k);
            }
            c.env("LLMY_PROXY", "off");
        }
        None => {}
    }
}

fn is_loopback(host: &str) -> bool {
    let h = host.trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
    h == "localhost" || h.ends_with(".localhost") || h.parse::<std::net::IpAddr>().is_ok_and(|a| a.is_loopback())
}

/// `NO_PROXY`: `*`, nama (cocok juga subdomain; titik/`*.` di depan boleh), IP, CIDR IPv4; port diabaikan.
fn no_proxy(host: &str, list: &str) -> bool {
    let h = host.trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
    list.split([',', ' ', ';']).map(str::trim).filter(|e| !e.is_empty()).any(|e| {
        let e = e.to_ascii_lowercase();
        if e == "*" {
            return true;
        }
        if e == "<local>" {
            return !h.contains('.') && !h.contains(':');
        }
        if let Some((net, bits)) = e.split_once('/')
            && let (Ok(net), Ok(bits), Ok(ip)) = (net.parse::<std::net::Ipv4Addr>(), bits.parse::<u32>(), h.parse::<std::net::Ipv4Addr>())
            && bits <= 32
        {
            let mask = if bits == 0 { 0 } else { u32::MAX << (32 - bits) };
            return u32::from(net) & mask == u32::from(ip) & mask;
        }
        let e = e.trim_start_matches("*.").trim_start_matches('.');
        let e = if e.starts_with('[') { e.split(']').next().unwrap_or("").trim_start_matches('[') } else { e.rsplit_once(':').map_or(e, |x| x.0) };
        // Port diabaikan; pola dengan wildcard di tengah tidak didukung.
        !e.is_empty() && (h == e || h.ends_with(&format!(".{e}")))
    })
}

/// Proxy untuk satu tujuan. Err bila alamat proxy di variabel tidak valid (lebih baik gagal jelas daripada diam-diam langsung).
pub fn for_target(host: &str, tls: bool) -> Result<Option<(Proxy, String)>, String> {
    if is_loopback(host) {
        return Ok(None);
    }
    let no_env = || env(&["NO_PROXY", "no_proxy"]).is_some_and(|(_, l)| no_proxy(host, &l));
    match live() {
        Some(None) => return Ok(None),
        Some(Some((url, from))) => {
            return if no_env() { Ok(None) } else { parse(&url).map(|p| Some((p, from.clone()))).map_err(|e| format!("{e} (dari {from})")) };
        }
        None => {}
    }
    if OFF.get().copied().unwrap_or(false) {
        return Ok(None);
    }
    let (from, url) = match env(if tls { &["HTTPS_PROXY", "https_proxy"] } else { &["HTTP_PROXY", "http_proxy"] }).or_else(|| env(&["ALL_PROXY", "all_proxy"])) {
        Some((name, url)) => {
            if no_env() {
                return Ok(None);
            }
            match ORIGIN.get() {
                Some((u, label)) if *u == url.trim() => (label.clone(), url),
                _ => (name, url),
            }
        }
        None => match system(tls) {
            Some((url, bypass)) => {
                if no_proxy(host, &bypass) {
                    return Ok(None);
                }
                ("proxy sistem Windows".to_string(), url)
            }
            None => return Ok(None),
        },
    };
    parse(&url).map(|p| Some((p, from.clone()))).map_err(|e| format!("{e} (dari {from})"))
}

/// Proxy sistem Windows (Pengaturan -> Jaringan -> Proxy, "Gunakan server proxy"): (alamat, daftar pengecualian). Skrip PAC tidak dibaca.
#[cfg(windows)]
fn system(tls: bool) -> Option<(String, String)> {
    static REG: OnceLock<Option<(String, String)>> = OnceLock::new();
    let raw = REG.get_or_init(|| {
        let o = std::process::Command::new("reg")
            .args(["query", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings"])
            .output()
            .ok()?;
        let t = String::from_utf8_lossy(&o.stdout).into_owned();
        let val = |name: &str| {
            t.lines().find_map(|l| {
                let mut w = l.split_whitespace();
                (w.next()? == name).then(|| w.skip(1).collect::<Vec<_>>().join(" "))
            })
        };
        if val("ProxyEnable").as_deref() != Some("0x1") {
            return None;
        }
        Some((val("ProxyServer")?, val("ProxyOverride").unwrap_or_default()))
    });
    let (server, over) = raw.as_ref()?;
    windows_server(server, tls).map(|s| (s, over.clone()))
}

#[cfg(not(windows))]
fn system(_: bool) -> Option<(String, String)> {
    None
}

/// `ProxyServer` Windows: `host:port` untuk semua, atau `http=h:p;https=h:p;socks=h:p` (socks di sana SOCKS4: tidak dipakai).
#[cfg_attr(not(windows), allow(dead_code))]
fn windows_server(server: &str, tls: bool) -> Option<String> {
    let s = server.trim();
    if !s.contains('=') {
        return (!s.is_empty()).then(|| if s.contains("://") { s.to_string() } else { format!("http://{s}") });
    }
    let want = if tls { "https" } else { "http" };
    let pick = |k: &str| s.split(';').find_map(|p| p.split_once('=').filter(|(a, _)| a.trim().eq_ignore_ascii_case(k)).map(|(_, v)| v.trim().to_string()));
    pick(want).or_else(|| pick("http")).filter(|v| !v.is_empty()).map(|v| if v.contains("://") { v } else { format!("http://{v}") })
}

/// Satu baris untuk layar saat mulai: proxy yang dipakai untuk https ke internet, atau galatnya.
pub fn summary() -> Option<Result<String, String>> {
    match for_target("example.com", true) {
        Ok(Some((p, from))) => {
            let dns = if p.kind == (Kind::Socks5 { remote_dns: false }) { "; DNS masih dari komputer ini (socks5h:// lewat proxy)" } else { "" };
            Some(Ok(format!("Proxy: {} ({from}); alamat komputer ini langsung{dns}", p.shown())))
        }
        Ok(None) => None,
        Err(e) => Some(Err(e)),
    }
}

/// Baca balasan CONNECT sampai baris kosong, byte demi byte: byte sesudahnya milik TLS tujuan.
fn read_head<R: Read + ?Sized>(s: &mut R) -> Result<String, String> {
    let mut b = Vec::new();
    let mut one = [0u8; 1];
    while !b.ends_with(b"\r\n\r\n") {
        match s.read(&mut one) {
            Ok(0) => return Err("proxy menutup koneksi".into()),
            Ok(_) => b.push(one[0]),
            Err(e) => return Err(format!("proxy: {e}")),
        }
        if b.len() > 16 << 10 {
            return Err("balasan proxy terlalu panjang".into());
        }
    }
    Ok(String::from_utf8_lossy(&b).into_owned())
}

/// Terowongan HTTP CONNECT ke `addr` (`host:port`).
pub fn connect<S: Read + Write + ?Sized>(s: &mut S, p: &Proxy, addr: &str) -> Result<(), String> {
    let mut head = format!("CONNECT {addr} HTTP/1.1\r\nHost: {addr}\r\nUser-Agent: llmy\r\n");
    if let Some(a) = p.basic() {
        head += &format!("Proxy-Authorization: {a}\r\n");
    }
    head += "\r\n";
    s.write_all(head.as_bytes()).and_then(|_| s.flush()).map_err(|e| format!("proxy {}: {e}", p.shown()))?;
    let r = read_head(s).map_err(|e| format!("{e} ({})", p.shown()))?;
    let status = r.lines().next().unwrap_or("").trim().to_string();
    let code = status.split_whitespace().nth(1).and_then(|c| c.parse::<u16>().ok()).unwrap_or(0);
    if code / 100 != 2 {
        let hint = match code {
            407 if p.auth.is_none() => " (proxy minta login: http://user:password@host:port)",
            407 => " (user/password proxy ditolak)",
            403 => " (proxy melarang tujuan ini)",
            _ => "",
        };
        return Err(format!("proxy {} menolak CONNECT {addr}: {status}{hint}", p.shown()));
    }
    Ok(())
}

/// Bentuk absolut (permintaan http lewat proxy HTTP): header Proxy-Authorization bila ada login.
pub fn auth_header(p: &Proxy) -> Option<String> {
    p.basic()
}

/// SOCKS5 (RFC 1928) dengan login user/password (RFC 1929) bila ada.
pub fn socks5<S: Read + Write + ?Sized>(s: &mut S, p: &Proxy, host: &str, port: u16, remote_dns: bool) -> Result<(), String> {
    let who = p.shown();
    let io = |e: std::io::Error| format!("proxy {who}: {e}");
    let methods: &[u8] = if p.auth.is_some() { &[5, 2, 0, 2] } else { &[5, 1, 0] };
    s.write_all(methods).map_err(io)?;
    let mut r = [0u8; 2];
    s.read_exact(&mut r).map_err(io)?;
    if r[0] != 5 {
        return Err(format!("{who} bukan proxy SOCKS5"));
    }
    match r[1] {
        0 => {}
        2 => {
            let (u, pw) = p.auth.clone().unwrap_or_default();
            if u.len() > 255 || pw.len() > 255 {
                return Err("user/password SOCKS5 maks. 255 byte".into());
            }
            let mut m = vec![1, u.len() as u8];
            m.extend(u.as_bytes());
            m.push(pw.len() as u8);
            m.extend(pw.as_bytes());
            s.write_all(&m).map_err(io)?;
            s.read_exact(&mut r).map_err(io)?;
            if r[1] != 0 {
                return Err(format!("proxy {who}: user/password SOCKS5 ditolak"));
            }
        }
        0xff if p.auth.is_none() => return Err(format!("proxy {who} minta login: socks5://user:password@host:port")),
        _ => return Err(format!("proxy {who} tidak menerima cara login yang ditawarkan")),
    }
    let h = host.trim_start_matches('[').trim_end_matches(']');
    let mut m = vec![5, 1, 0];
    match h.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(a)) => {
            m.push(1);
            m.extend(a.octets());
        }
        Ok(std::net::IpAddr::V6(a)) => {
            m.push(4);
            m.extend(a.octets());
        }
        Err(_) if remote_dns => {
            if h.len() > 255 {
                return Err("nama host terlalu panjang untuk SOCKS5".into());
            }
            m.push(3);
            m.push(h.len() as u8);
            m.extend(h.as_bytes());
        }
        Err(_) => {
            use std::net::ToSocketAddrs;
            let a = (h, port).to_socket_addrs().map_err(|e| format!("alamat {h}: {e} (socks5h:// membiarkan proxy yang mencari)"))?.next();
            match a.ok_or(format!("alamat {h} tidak ditemukan"))?.ip() {
                std::net::IpAddr::V4(a) => {
                    m.push(1);
                    m.extend(a.octets());
                }
                std::net::IpAddr::V6(a) => {
                    m.push(4);
                    m.extend(a.octets());
                }
            }
        }
    }
    m.extend(port.to_be_bytes());
    s.write_all(&m).map_err(io)?;
    let mut head = [0u8; 4];
    s.read_exact(&mut head).map_err(io)?;
    if head[1] != 0 {
        let why = match head[1] {
            1 => "kegagalan umum",
            2 => "dilarang aturan proxy",
            3 => "jaringan tidak terjangkau",
            4 => "host tidak terjangkau",
            5 => "koneksi ditolak tujuan",
            6 => "TTL habis",
            7 => "perintah tidak didukung",
            8 => "jenis alamat tidak didukung (coba socks5:// atau socks5h://)",
            _ => "galat tidak dikenal",
        };
        return Err(format!("proxy {who} gagal menyambung ke {h}:{port}: {why}"));
    }
    // Alamat terikat di balasan: dibuang.
    let rest = match head[3] {
        1 => 4 + 2,
        4 => 16 + 2,
        3 => {
            let mut n = [0u8; 1];
            s.read_exact(&mut n).map_err(io)?;
            n[0] as usize + 2
        }
        _ => return Err(format!("proxy {who}: balasan SOCKS5 tidak dikenal")),
    };
    let mut skip = vec![0u8; rest];
    s.read_exact(&mut skip).map_err(io)?;
    Ok(())
}

/// Sertifikat CA tambahan (proxy kantor yang membuka TLS, server internal): `LLMY_CA_CERT`, lalu `SSL_CERT_FILE`; PEM, ditambahkan ke
/// akar bawaan, bukan menggantikannya.
#[cfg(feature = "tls")]
pub fn extra_roots(roots: &mut rustls::RootCertStore) -> Result<(), String> {
    use rustls::pki_types::{CertificateDer, pem::PemObject};
    for k in ["LLMY_CA_CERT", "SSL_CERT_FILE"] {
        let Some(path) = std::env::var_os(k).filter(|v| !v.is_empty()) else { continue };
        let it = CertificateDer::pem_file_iter(&path).map_err(|e| format!("{k}={}: {e}", path.to_string_lossy()))?;
        let mut n = 0;
        for c in it {
            let c = c.map_err(|e| format!("{k}={}: {e}", path.to_string_lossy()))?;
            if roots.add(c).is_ok() {
                n += 1;
            }
        }
        if n == 0 {
            return Err(format!("{k}={}: tidak ada sertifikat PEM yang terbaca", path.to_string_lossy()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alamat_proxy_diurai_seperti_curl() {
        let p = parse("http://proxy.kantor:3128").unwrap();
        assert_eq!((p.kind.clone(), p.host.as_str(), p.port, p.auth.clone()), (Kind::Http, "proxy.kantor", 3128, None));
        assert_eq!(parse("proxy.kantor").unwrap().port, 1080);
        assert_eq!(parse("https://p.example").unwrap().port, 443);
        let p = parse("socks5h://us%40r:p%3Ass@[::1]:9050/").unwrap();
        assert_eq!(p.kind, Kind::Socks5 { remote_dns: true });
        assert_eq!((p.host.as_str(), p.port), ("::1", 9050));
        assert_eq!(p.auth, Some(("us@r".into(), "p:ss".into())));
        assert_eq!(p.addr(), "[::1]:9050");
        assert_eq!(p.shown(), "socks5h://[::1]:9050");
        assert!(parse("socks4://h:1").unwrap_err().contains("SOCKS4"));
        assert!(parse("ftp://h:1").is_err());
        assert!(parse("http://h:0").is_err());
        assert!(parse("http://:8080").is_err());
        assert_eq!(redact("http://budi:rahasia@p:8080"), "http://budi:***@p:8080");
        assert!(!format!("{:?}", parse("http://budi:rahasia@p:x").unwrap_err()).contains("rahasia"));
        assert_eq!(parse("http://budi:rahasia@p:8080").unwrap().basic().unwrap(), "Basic YnVkaTpyYWhhc2lh");
    }

    #[test]
    fn permintaan_proxy_lewat_kalimat() {
        for (t, k) in [
            ("buka situs ini lewat Tor", Some("tor")),
            ("tolong sambungkan ke jaringan tor dulu", Some("tor")),
            ("fetch the page over Tor", Some("tor")),
            ("pakai proxy tor", Some("tor")),
            ("nyalakan Cloudflare WARP", Some("warp")),
            ("tolong konek ke URnetwork Indonesia", Some("ur")),
            ("pakai proxy ur dong", Some("ur")),
            ("pakai vpn gratisan", Some("")),
            ("sembunyikan IP saya", Some("")),
            ("ganti proxy ke negara lain", Some("")),
            ("matikan tor sekarang", Some("off")),
            ("turn off the proxy", Some("off")),
            ("your turn", None),
            ("pakai proxy nginx di depan server", None),
            ("use warp-level shuffle di kernel CUDA", None),
            ("motor dan kantor tutorial", None),
            ("makasih tor, threadnya bagus", None),
        ] {
            assert_eq!(wanted(t), k, "{t}");
        }
        assert!(offer_once("tor") && !offer_once("tor") && offer_once("warp"));
    }

    #[test]
    fn host_kredensial_disamarkan() {
        // Bentuk alamat proxy HTTPS URnetwork: token 58 huruf/angka sebagai subdomain (contoh buatan, bukan token asli).
        let tok = "0a1b2c3d4e5f6a7b8c9d0e1f2a3b4c5d6e7f8a9b0c1d2e3f4a5b6c7d8e";
        let url = format!("https://{tok}.by-us-fmt-5-edge-0.bringyour.com:7143");
        let p = parse(&url).unwrap();
        assert_eq!(p.host, format!("{tok}.by-us-fmt-5-edge-0.bringyour.com"));
        assert_eq!(p.shown(), "https://***.by-us-fmt-5-edge-0.bringyour.com:7143");
        assert_eq!(redact(&url), "https://***.by-us-fmt-5-edge-0.bringyour.com:7143");
        assert!(!parse(&format!("{url}:x")).unwrap_err().contains(tok));
        assert_eq!(redact(&format!("http://u:p@{tok}.x.com/a")), "http://u:***@***.x.com/a");
        // Nama host biasa tidak diubah.
        for h in ["proxy.kantor.example.co.id", "by-us-fmt-5-edge-0.bringyour.com", "verylongbutonlylettershostname.example", "10.0.0.1"] {
            assert_eq!(mask_host(h), h);
        }
    }

    #[test]
    fn no_proxy_dan_lokal() {
        assert!(no_proxy("api.example.com", "example.com"));
        assert!(no_proxy("example.com", ".example.com"));
        assert!(no_proxy("a.b.example.com", "*.example.com"));
        assert!(!no_proxy("notexample.com", "example.com"));
        assert!(no_proxy("10.1.2.3", "10.0.0.0/8"));
        assert!(!no_proxy("11.1.2.3", "10.0.0.0/8"));
        assert!(no_proxy("intranet", "<local>"));
        assert!(!no_proxy("intranet.kantor", "<local>"));
        assert!(no_proxy("x.y", "foo, *"));
        assert!(no_proxy("host.lan", "host.lan:8080"));
        assert!(is_loopback("localhost") && is_loopback("127.0.0.5") && is_loopback("[::1]") && !is_loopback("10.0.0.1"));
    }

    #[test]
    fn proxy_sistem_windows() {
        assert_eq!(windows_server("10.0.0.1:8080", true).as_deref(), Some("http://10.0.0.1:8080"));
        assert_eq!(windows_server("http=a:1;https=b:2;socks=c:3", true).as_deref(), Some("http://b:2"));
        assert_eq!(windows_server("http=a:1;socks=c:3", true).as_deref(), Some("http://a:1"));
        assert_eq!(windows_server("socks=c:3", false), None);
    }

    /// Server SOCKS5/CONNECT tiruan di thread: memeriksa byte yang dikirim llmy.
    #[test]
    fn jabat_tangan_socks5_dan_connect() {
        use std::net::{TcpListener, TcpStream};
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let a = l.local_addr().unwrap();
        let t = std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            let mut b = [0u8; 4];
            c.read_exact(&mut b).unwrap();
            assert_eq!(b, [5, 2, 0, 2]);
            c.write_all(&[5, 2]).unwrap();
            let mut b = [0u8; 2];
            c.read_exact(&mut b).unwrap();
            let mut u = vec![0u8; b[1] as usize];
            c.read_exact(&mut u).unwrap();
            let mut n = [0u8; 1];
            c.read_exact(&mut n).unwrap();
            let mut pw = vec![0u8; n[0] as usize];
            c.read_exact(&mut pw).unwrap();
            assert_eq!((u.as_slice(), pw.as_slice()), (&b"budi"[..], &b"rahasia"[..]));
            c.write_all(&[1, 0]).unwrap();
            let mut h = [0u8; 5];
            c.read_exact(&mut h).unwrap();
            assert_eq!(&h[..4], &[5, 1, 0, 3]);
            let mut name = vec![0u8; h[4] as usize + 2];
            c.read_exact(&mut name).unwrap();
            assert_eq!(&name[..name.len() - 2], b"api.contoh.test");
            assert_eq!(&name[name.len() - 2..], &443u16.to_be_bytes());
            c.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
            // CONNECT di koneksi kedua.
            let (mut c, _) = l.accept().unwrap();
            let h = read_head(&mut c).unwrap();
            assert!(h.starts_with("CONNECT api.contoh.test:443 HTTP/1.1\r\n") && h.contains("Proxy-Authorization: Basic YnVkaTpyYWhhc2lh"));
            c.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n").unwrap();
        });
        let p = parse(&format!("socks5h://budi:rahasia@{a}")).unwrap();
        let mut s = TcpStream::connect(a).unwrap();
        socks5(&mut s, &p, "api.contoh.test", 443, true).unwrap();
        let p = parse(&format!("http://budi:rahasia@{a}")).unwrap();
        let mut s = TcpStream::connect(a).unwrap();
        let e = connect(&mut s, &p, "api.contoh.test:443").unwrap_err();
        assert!(e.contains("407") && e.contains("ditolak") && !e.contains("rahasia"), "{e}");
        t.join().unwrap();
    }
}
