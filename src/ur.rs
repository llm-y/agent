//! URnetwork (https://ur.io, 2026-12-24, usul pengguna): proxy HTTPS dari akun URnetwork pengguna, keluar lewat penyedia komunitas
//! di ±100 negara (paket gratis 30 GiB/hari, 1 proxy aktif). API `https://api.bringyour.com` (spesifikasi ur.io/openapi.yml),
//! `Authorization: Bearer <UR_API_KEY>` (kunci `urn_`). `--proxy ur[:negara]`, `/proxy ur [negara]`, `llmy proxy ur ...`.
//! Proxy buatan llmy bernama `llmy <kode negara>` atau `llmy`; hanya itu yang dihapus llmy tanpa bertanya. Proxy lain (dibuat di
//! ur.io) hanya diganti bila pengguna memintanya (`--ganti`, atau menu). Server URnetwork melihat tujuan setiap koneksi; isi HTTPS
//! tetap terenkripsi sampai situs tujuan.

use crate::cancel::Cancel;
use serde_json::{Value, json};

pub const KEY: &str = "UR_API_KEY";
/// Awal pesan galat bila paket penuh oleh proxy yang bukan buatan llmy (UI menawarkan penggantian).
pub const FULL: &str = "paket URnetwork penuh";
/// Menu `/proxy` sudah ditawarkan karena permintaan menyebut URnetwork (sekali per proses).
pub static OFFERED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn base() -> String {
    std::env::var("LLMY_UR_URL").ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| "https://api.bringyour.com".into()).trim_end_matches('/').to_string()
}

pub fn has_key() -> bool {
    crate::web::secret(KEY).is_some_and(|k| !k.trim().is_empty())
}

fn auth() -> Result<Vec<(&'static str, String)>, String> {
    let k = crate::web::secret(KEY).filter(|k| !k.trim().is_empty()).ok_or_else(|| {
        format!("{KEY} belum ada: buat kunci API di https://ur.io/app/account/settings, lalu isi lewat `llmy setup` (Kunci tool internet -> URnetwork) atau env {KEY}")
    })?;
    Ok(vec![("Authorization", format!("Bearer {}", k.trim()))])
}

/// URnetwork menjawab 200 dengan `error.message` untuk penolakan.
fn checked(v: Value) -> Result<Value, String> {
    match v.get("error").filter(|e| !e.is_null()) {
        Some(e) => Err(e.get("message").and_then(Value::as_str).unwrap_or("galat tanpa pesan").to_string()),
        None => Ok(v),
    }
}

fn get(path: &str, cancel: &Cancel) -> Result<Value, String> {
    checked(crate::web::get_json(&format!("{}{path}", base()), &auth()?, cancel)?)
}

fn post(path: &str, body: &Value, cancel: &Cancel) -> Result<Value, String> {
    checked(crate::web::post_json(&format!("{}{path}", base()), &auth()?, body, cancel)?)
}

/// `ur`, `urnetwork` -> Some(None); `ur:id`, `urnetwork:indonesia` -> Some(Some(negara)); selain itu None (alamat proxy biasa).
pub fn spec(v: &str) -> Option<Option<String>> {
    let v = v.trim();
    let (head, rest) = v.split_once(':').map_or((v, None), |(h, r)| (h, Some(r.trim())));
    if !matches!(head.to_ascii_lowercase().as_str(), "ur" | "urnetwork") || rest.is_some_and(|r| r.starts_with("//")) {
        return None;
    }
    Some(rest.filter(|r| !r.is_empty()).map(str::to_string))
}

#[derive(Clone, Debug)]
pub struct Country {
    pub cc: String,
    pub name: String,
    pub providers: u64,
}

/// Negara yang sedang punya penyedia, terbanyak dulu.
pub fn countries(cancel: &Cancel) -> Result<Vec<Country>, String> {
    let v = get("/network/provider-locations", cancel)?;
    let mut out: Vec<Country> = v["locations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|l| l["location_type"] == "country")
        .filter_map(|l| {
            Some(Country {
                cc: l["country_code"].as_str()?.to_ascii_lowercase(),
                name: l["name"].as_str().unwrap_or("").to_string(),
                providers: l["provider_count"].as_u64().unwrap_or(0),
            })
        })
        .filter(|c| c.providers > 0)
        .collect();
    out.sort_by(|a, b| b.providers.cmp(&a.providers).then(a.name.cmp(&b.name)));
    Ok(out)
}

/// Negara dari kode dua huruf, nama persis, atau awal nama yang hanya cocok satu (huruf besar/kecil sama).
pub fn find<'a>(arg: &str, all: &'a [Country]) -> Result<&'a Country, String> {
    let a = arg.trim().to_lowercase();
    if let Some(c) = all.iter().find(|c| c.cc == a || c.name.to_lowercase() == a) {
        return Ok(c);
    }
    let pre: Vec<&Country> = if a.chars().count() >= 3 { all.iter().filter(|c| c.name.to_lowercase().starts_with(&a)).collect() } else { vec![] };
    if pre.len() == 1 {
        return Ok(pre[0]);
    }
    let some = all.iter().take(8).map(|c| format!("{} ({})", c.cc, c.name)).collect::<Vec<_>>().join(", ");
    Err(format!("negara \"{}\" tidak ditemukan atau sedang tanpa penyedia URnetwork; contoh: {some} (daftar lengkap: llmy proxy ur daftar)", arg.trim()))
}

#[derive(Clone, Debug)]
pub struct Px {
    pub id: String,
    pub name: String,
    url: String,
}

impl Px {
    pub fn by_llmy(&self) -> bool {
        self.name == "llmy" || self.name.starts_with("llmy ")
    }
}

/// Proxy aktif di akun (yang punya alamat HTTPS).
pub fn proxies(cancel: &Cancel) -> Result<Vec<Px>, String> {
    let v = get("/network/proxies", cancel)?;
    Ok(v["clients"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let url = c["proxy_client"]["https_proxy_url"].as_str().filter(|u| !u.is_empty())?.to_string();
            let name = [&c["device_name"], &c["description"]].iter().find_map(|v| v.as_str().filter(|s| !s.is_empty())).unwrap_or("proxy").to_string();
            Some(Px { id: c["client_id"].as_str()?.to_string(), name, url })
        })
        .collect())
}

pub fn remove(p: &Px, cancel: &Cancel) -> Result<(), String> {
    post("/network/remove-client", &json!({ "client_id": p.id }), cancel).map(|_| ())
}

pub struct Conn {
    pub url: String,
    /// Untuk layar: "Indonesia", "terbaik", `"HTTPS proxy"` (proxy yang ada).
    pub place: String,
    pub name: String,
    pub reused: bool,
    pub removed: Vec<String>,
}

fn create(name: &str, cc: Option<&str>, cancel: &Cancel) -> Result<String, String> {
    let state = match cc {
        Some(c) => json!({ "country_code": c }),
        None => json!({ "location": { "connect_location_id": { "best_available": true } } }),
    };
    let body = json!({ "description": name, "device_spec": "llmy", "proxy_config": { "initial_device_state": state } });
    let v = post("/network/auth-client", &body, cancel)?;
    v["proxy_config_result"]["https_proxy_url"].as_str().filter(|u| !u.is_empty()).map(str::to_string).ok_or_else(|| "URnetwork tidak memberi alamat proxy HTTPS".into())
}

/// Batas jumlah proxy aktif paket (bukan batas pembuatan per menit).
fn is_cap(e: &str) -> bool {
    let e = e.to_lowercase();
    e.contains("limit") && !e.contains("a minute")
}

/// Proxy HTTPS untuk `country` (None = proxy yang sudah ada, atau penyedia terbaik). Proxy buatan llmy untuk negara itu dipakai
/// ulang; bila paket penuh, proxy buatan llmy lain dihapus lalu dicoba sekali lagi; proxy lain hanya bila `replace`.
pub fn connect(country: Option<&str>, replace: bool, cancel: &Cancel) -> Result<Conn, String> {
    let (want, place, cc) = match country {
        None => ("llmy".to_string(), "terbaik".to_string(), None),
        Some(a) => {
            let all = countries(cancel)?;
            let c = find(a, &all)?;
            (format!("llmy {}", c.cc), c.name.clone(), Some(c.cc.clone()))
        }
    };
    let list = proxies(cancel)?;
    let done = |p: &Px, place: String| Conn { url: p.url.clone(), place, name: p.name.clone(), reused: true, removed: vec![] };
    if let Some(p) = list.iter().find(|p| p.name == want) {
        return Ok(done(p, place));
    }
    if cc.is_none()
        && let Some(p) = list.iter().find(|p| p.by_llmy()).or(list.first())
    {
        let place = if p.by_llmy() { p.name.trim_start_matches("llmy").trim().to_uppercase() } else { format!("\"{}\"", p.name) };
        return Ok(done(p, if place.is_empty() { "terbaik".into() } else { place }));
    }
    match create(&want, cc.as_deref(), cancel) {
        Ok(url) => Ok(Conn { url, place, name: want, reused: false, removed: vec![] }),
        Err(e) if !is_cap(&e) => Err(e),
        Err(e) => {
            let (mine, others): (Vec<&Px>, Vec<&Px>) = list.iter().partition(|p| p.by_llmy());
            let victims = if !mine.is_empty() {
                mine
            } else if replace && !others.is_empty() {
                others
            } else {
                let names = others.iter().map(|p| format!("\"{}\"", p.name)).collect::<Vec<_>>().join(", ");
                let arg = cc.as_deref().unwrap_or("");
                return Err(format!(
                    "{FULL}: {e} Proxy yang ada: {names}, bukan buatan llmy. Pakai yang ada: --proxy ur atau /proxy ur; atau ganti (menghapus proxy itu): llmy proxy ur {arg} --ganti"
                ));
            };
            let mut removed = vec![];
            for p in victims {
                remove(p, cancel).map_err(|e| format!("proxy \"{}\" tidak bisa dihapus: {e}", p.name))?;
                removed.push(p.name.clone());
            }
            let url = create(&want, cc.as_deref(), cancel)?;
            Ok(Conn { url, place, name: want, reused: false, removed })
        }
    }
}

/// Teks untuk layar sesudah tersambung (alamat tersamar).
pub fn describe(c: &Conn) -> String {
    let how = if c.reused { "dipakai ulang" } else { "baru dibuat" };
    let gone = if c.removed.is_empty() { String::new() } else { format!("; dihapus: {}", c.removed.join(", ")) };
    format!("URnetwork {}: proxy \"{}\" {how}{gone}, {}", c.place, c.name, crate::proxy::redact(&c.url))
}

/// Permintaan pengguna menyebut URnetwork (menu `/proxy` ditawarkan sekali per proses).
pub fn wanted(text: &str) -> bool {
    static RE: std::sync::OnceLock<regex_lite::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex_lite::Regex::new(r"(?i)\bur\.io\b|\burnetwork\b|\bur network\b|\b(proxy|vpn)\s+ur\b").unwrap()).is_match(text)
}

const HELP: &str = "llmy proxy                     proxy yang dipakai sekarang
llmy proxy ur [negara] [--ganti] [--url]
                               proxy HTTPS URnetwork (ur.io) dari akun Anda (UR_API_KEY): negara = kode dua huruf atau nama
                               (id, sg, indonesia); tanpa negara = proxy yang ada atau penyedia terbaik. --ganti menghapus proxy
                               yang bukan buatan llmy bila paket penuh (gratis: 1 proxy). --url mencetak alamat lengkapnya saja
                               (rahasia: berisi token) untuk program lain
llmy proxy ur daftar           negara yang sedang punya penyedia
llmy proxy ur hapus            hapus proxy buatan llmy dari akun URnetwork
Pakai di llmy: --proxy ur:id, LLMY_PROXY=ur:id, atau /proxy di dalam llmy.";

pub fn cli(args: &[String]) -> i32 {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let cancel = Cancel::default();
    let fail = |e: String| {
        eprintln!("llmy proxy: {e}");
        1
    };
    match a.as_slice() {
        [] | ["status"] => {
            match crate::proxy::summary() {
                Some(Ok(s)) => println!("{s}"),
                Some(Err(e)) => return fail(e),
                None => println!("Tanpa proxy: koneksi langsung dari komputer ini."),
            }
            0
        }
        ["-h" | "--help" | "help"] => {
            println!("{HELP}");
            0
        }
        ["ur", "daftar" | "list"] => match countries(&cancel) {
            Ok(all) => {
                println!("Negara dengan penyedia URnetwork ({}), terbanyak dulu:", all.len());
                for c in all {
                    println!("  {}  {:<28} {} penyedia", c.cc, c.name, c.providers);
                }
                0
            }
            Err(e) => fail(e),
        },
        ["ur", "hapus" | "remove"] => match proxies(&cancel) {
            Ok(list) => {
                let mine: Vec<&Px> = list.iter().filter(|p| p.by_llmy()).collect();
                if mine.is_empty() {
                    println!("Tidak ada proxy buatan llmy di akun URnetwork.");
                }
                for p in mine {
                    if let Err(e) = remove(p, &cancel) {
                        return fail(format!("\"{}\": {e}", p.name));
                    }
                    println!("Dihapus: \"{}\"", p.name);
                }
                0
            }
            Err(e) => fail(e),
        },
        ["ur", rest @ ..] => {
            let replace = rest.contains(&"--ganti");
            let raw = rest.contains(&"--url");
            let words: Vec<&str> = rest.iter().copied().filter(|w| !w.starts_with("--")).collect();
            if let Some(w) = rest.iter().find(|w| w.starts_with("--") && !matches!(**w, "--ganti" | "--url")) {
                return fail(format!("opsi tidak dikenal: {w}\n{HELP}"));
            }
            let country = (!words.is_empty()).then(|| words.join(" "));
            match connect(country.as_deref(), replace, &cancel) {
                Ok(c) if raw => {
                    println!("{}", c.url);
                    0
                }
                Ok(c) => {
                    let arg = country.as_deref().map(|s| format!(":{}", s.replace(' ', "_"))).unwrap_or_default();
                    println!("{}", describe(&c));
                    println!("Pakai: llmy --proxy ur{arg}   (env LLMY_PROXY=ur{arg}; di dalam llmy: /proxy ur {})", country.as_deref().unwrap_or("").trim());
                    println!("Alamat lengkap untuk program lain (berisi token): llmy proxy ur {}--url", country.as_deref().map(|s| format!("{s} ")).unwrap_or_default());
                    0
                }
                Err(e) => fail(e),
            }
        }
        _ => fail(format!("perintah tidak dikenal\n{HELP}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spesifikasi_dan_negara() {
        assert_eq!(spec("ur"), Some(None));
        assert_eq!(spec(" URnetwork "), Some(None));
        assert_eq!(spec("ur:id"), Some(Some("id".into())));
        assert_eq!(spec("ur:"), Some(None));
        assert_eq!(spec("http://ur:8080"), None);
        assert_eq!(spec("ur://x"), None);
        assert_eq!(spec("proxy.kantor:3128"), None);
        let all = vec![
            Country { cc: "id".into(), name: "Indonesia".into(), providers: 6 },
            Country { cc: "in".into(), name: "India".into(), providers: 40 },
            Country { cc: "se".into(), name: "Sweden".into(), providers: 239 },
        ];
        assert_eq!(find("ID", &all).unwrap().cc, "id");
        assert_eq!(find("indonesia", &all).unwrap().cc, "id");
        assert_eq!(find("swe", &all).unwrap().cc, "se");
        // "ind" cocok India dan Indonesia: tidak menebak.
        assert!(find("ind", &all).is_err());
        assert!(find("zz", &all).unwrap_err().contains("llmy proxy ur daftar"));
        assert!(is_cap("Your plan's limit is 1 active proxy. Remove a proxy at https://ur.io/app/proxies to create another"));
        assert!(!is_cap("Your plan allows 5 new proxies a minute. Try again in a minute"));
        assert!(wanted("tolong konek ke URnetwork Indonesia") && wanted("pakai proxy ur dong") && !wanted("your turn"));
    }
}
