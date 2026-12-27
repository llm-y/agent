//! Tool internet: curl, github, openalex, doi, spider, wikipedia, stackoverflow (tanpa kunci), dan
//! (bila kuncinya ada) tavily, exa, linkup, firecrawl, scopus, brightdata, searxng (alamat sendiri). Semuanya lewat `http.rs`, tanpa program luar,
//! dan selalu lewat izin: isi permintaan meninggalkan komputer ini.
//! Kunci hanya dibaca dari env dan hanya dikirim lewat https ke host layanannya.

use crate::cancel::Cancel;
use crate::http::{self, Req};
use crate::provider::env;
use crate::tools::Output;
use regex_lite::Regex;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const BODY_MAX: usize = 4 << 20;
const CUT: &str = "\u{0}cut";

/// Tool yang butuh kunci, dan nama variabel env-nya.
pub const KEYS: [(&str, &str); 8] = [
    ("tavily", "TAVILY_API_KEY"),
    ("exa", "EXA_API_KEY"),
    ("linkup", "LINKUP_API_KEY"),
    ("firecrawl", "FIRECRAWL_API_KEY"),
    ("scopus", "SCOPUS_API_KEY"),
    ("brightdata", "BRIGHTDATA_API_KEY"),
    // Bukan rahasia: alamat SearXNG milik pengguna, mis. http://localhost:8888.
    ("searxng", "SEARXNG_URL"),
    // Clarivate Web of Science Starter API (paket gratis 50 permintaan/hari).
    ("wos", "WOS_API_KEY"),
];

/// Kunci tool internet: env dulu, lalu yang disimpan `llmy setup` di api.json. api.json dibaca sekali, dan dibaca
/// ulang lewat `reload_secrets` sesudah pengguna mengisi kunci di tengah giliran (`Agent::offer`).
pub fn secret(k: &str) -> Option<String> {
    env(k).or_else(|| {
        let mut g = SAVED.lock().unwrap_or_else(|e| e.into_inner());
        g.get_or_insert_with(|| crate::api::Config::load().web).get(k).cloned()
    }).map(|v| crate::api::tidy_key(&v)).filter(|v| !v.is_empty())
}

static SAVED: std::sync::Mutex<Option<std::collections::BTreeMap<String, String>>> = std::sync::Mutex::new(None);

/// Baca ulang kunci dari api.json; anggaran OpenAlex yang tadi habis dicoba lagi (kunci baru punya kuota sendiri).
pub fn reload_secrets() {
    *SAVED.lock().unwrap_or_else(|e| e.into_inner()) = None;
    OA_SPENT.store(false, std::sync::atomic::Ordering::Relaxed);
}

/// Tool pencarian web umum yang aktif (SearXNG atau layanan berkunci).
pub fn search_tool() -> Option<&'static str> {
    ["searxng", "tavily", "exa", "linkup"].into_iter().find(|t| key_for(t).and_then(secret).is_some())
}

/// Nama tool internet (yang selalu ada maupun yang berkunci).
pub fn is_web(name: &str) -> bool {
    ["curl", "github", "openalex", "doi", "datacite", "bibtex", "spider", "wikipedia", "stackoverflow", "berita"].contains(&name) || key_for(name).is_some()
}

/// Tool yang mencari (bukan membuka alamat): sesudah salah satunya dipakai, curl ke alamat mana pun tidak dialihkan lagi.
pub fn is_search(name: &str) -> bool {
    ["searxng", "tavily", "exa", "linkup", "berita", "wikipedia", "stackoverflow", "openalex", "github"].contains(&name)
}

/// Permintaan tentang berita atau hal terkini (kategori `news` SearXNG, tool `berita`).
pub fn news_wanted(text: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    static SAPA: OnceLock<Regex> = OnceLock::new();
    // "apa kabar" sapaan, "beri kabar" minta diberi tahu: bukan permintaan berita (uji-belajar 2026-12-27: menu SearXNG muncul).
    let text = SAPA.get_or_init(|| Regex::new(r"(?i)\b(apa|beri|kasih|kirim)\s+kabar\b").unwrap()).replace_all(text, " ");
    R.get_or_init(|| Regex::new(r"(?i)\b(berita|kabar|terkini|trending|tren|viral|headlines?|news|breaking)\b").unwrap()).is_match(&text)
}

/// Cara mengaktifkan pencarian web, untuk pengguna (UI) dan model (system prompt, tool).
pub const HOW_TO_SEARCH: &str = "ketik /searxng di llmy, atau jalankan llmy searxng install";

/// Halaman hasil mesin pencari: diblokir untuk program (DuckDuckGo 202 "anomaly", Google CAPTCHA), jadi tidak diambil.
fn search_page(u: &Url) -> bool {
    let h = u.host.trim_start_matches("www.");
    let p = u.path.as_str();
    let google = h.split('.').next() == Some("google") && (p.starts_with("/search") || p.starts_with("/webhp"));
    google
        || (h == "bing.com" && p.starts_with("/search"))
        || h == "html.duckduckgo.com"
        || h == "lite.duckduckgo.com"
        || (h == "duckduckgo.com" && (p.starts_with("/?") || p.starts_with("/html") || p.starts_with("/lite")))
        || h == "search.yahoo.com"
        || (h == "startpage.com" && p.contains("search"))
        || (h == "search.brave.com" && p.starts_with("/search"))
        || (h.split('.').next() == Some("yandex") && p.starts_with("/search"))
        || (h == "baidu.com" && p.starts_with("/s?"))
        || (h == "ecosia.org" && p.starts_with("/search"))
        || (h == "mojeek.com" && p.starts_with("/search"))
}

fn search_page_error() -> String {
    match search_tool() {
        Some(t) => format!("Search engine result pages block programs; nothing was fetched. Use the {t} tool to search the web."),
        None => format!(
            "Search engine result pages block programs; nothing was fetched. No web search tool is configured. Use wikipedia, \
             stackoverflow, or github instead, or fetch a known documentation URL with curl. If the task needs current web \
             information, tell the user they can enable free web search with: {HOW_TO_SEARCH}"
        ),
    }
}

fn key_for(tool: &str) -> Option<&'static str> {
    KEYS.iter().find(|(t, _)| *t == tool).map(|(_, k)| *k)
}

fn tool(name: &str, desc: &str, props: Value, req: &[&str]) -> Value {
    json!({"type":"function","function":{"name":name,"description":desc,
        "parameters":{"type":"object","properties":props,"required":req}}})
}

fn s(d: &str) -> Value {
    json!({"type":"string","description":d})
}

fn i(d: &str) -> Value {
    json!({"type":"integer","description":d})
}

/// Daftar tool. Yang butuh kunci hanya muncul bila kuncinya ada, jadi model kecil tidak
/// menebak tool yang pasti gagal. Env dibaca sekali saat mulai, jadi daftar ini tetap
/// selama percakapan.
pub fn schema() -> Vec<Value> {
    let mut v = vec![
        tool("curl", "HTTP request to a URL. Returns the response body; HTML is converted to plain text unless raw is true. Follows redirects. A long page comes back in parts: give find to get the passages you need. Only for a URL you know (from the user or from search results); to find pages, search first instead of guessing URLs.",
             json!({"url": s("Full URL with http:// or https://"), "method": s("GET (default), POST, PUT, PATCH, DELETE"),
                    "headers": s("Optional request headers, one 'Name: value' per line"), "body": s("Optional request body"),
                    "raw": {"type":"boolean","description":"Return HTML as is"}, "find": s("What you need from the page, e.g. a question or keywords. Returns only the most relevant passages instead of the whole page"), "part": i("Show part N of a long page (the result says how many parts)"),
                    "image": {"type":"boolean","description":"The URL is an image to look at (detected from .png/.jpg/... too)"},
                    "question": s("For an image: what you need from it")}), &["url"]),
        tool("github", "GitHub REST API (GET, JSON). Use this instead of fetching github.com pages. Examples of path: search/repositories?q=rust+cli, repos/OWNER/REPO, repos/OWNER/REPO/readme, repos/OWNER/REPO/contents/PATH, repos/OWNER/REPO/issues, repos/OWNER/REPO/pulls, repos/OWNER/REPO/releases, repos/OWNER/REPO/contributors, users/NAME.",
             json!({"path": s("API path after https://api.github.com/")}), &["path"]),
        tool("openalex", "Search scholarly works in OpenAlex: title, year, authors, venue, DOI, citations, abstract.",
             json!({"search": s("Keywords"), "from_year": i("Optional first publication year"), "to_year": i("Optional last publication year"), "limit": i("Results, default 10, max 50")}), &["search"]),
        tool("doi", "Look up a DOI on Crossref: title, authors, journal, year, citations, abstract.",
             json!({"doi": s("DOI, e.g. 10.1038/nature14539")}), &["doi"]),
        tool("datacite", "Look up a DOI on DataCite (arXiv preprints, datasets, software, theses), or search DataCite records. Use when doi (Crossref) does not find it.",
             json!({"doi": s("DOI, e.g. 10.48550/arXiv.2310.11511"), "query": s("Search words, when there is no DOI")}), &[]),
        tool("spider", "Crawl a website: fetch the start page and follow links on the same host. Returns the text of each page.",
             json!({"url": s("Start URL"), "depth": i("Link depth, default 1, max 3"), "limit": i("Max pages, default 5, max 30"), "find": s("What you need from the page, e.g. a question or keywords. Returns only the most relevant passages instead of the whole page"), "part": i("Show part N of a long page (the result says how many parts)")}), &["url"]),
        // Dua tool ini masuk setiap permintaan: deskripsi dibuat pendek (model kecil, context 32K).
        tool("wikipedia", "Search Wikipedia (query) or read an article (title).",
             json!({"query": s("Search words"), "title": s("Article to read"), "lang": s("Language code, default en"),
                    "find": s("Return only passages about this"), "part": i("Part N of a long article")}), &[]),
        tool("stackoverflow", "Search Stack Overflow, e.g. an error message (query), or read a question with its top answers (id).",
             json!({"query": s("Search words"), "id": i("Question id"), "site": s("Default stackoverflow; or superuser, askubuntu, unix, ..."),
                    "find": s("Return only passages about this")}), &[]),
    ];
    // Selalu ada: file .bib hanya menerima entri yang diambil llmy sendiri (`bib.rs`), jadi model butuh jalan ini.
    let ids = |d: &str| json!({"type": "array", "items": {"type": "string"}, "description": d});
    v.push(tool("bibtex", "Add references to a .bib file: llmy fetches the official entries from the registries and writes them; you cannot type BibTeX entries yourself. Give DOIs (Crossref/DataCite), OpenAlex ids (W..., for works without a DOI), or Scopus EIDs. Returns the citation keys.",
        json!({"dois": ids("DOIs of the works to add"), "openalex": ids("OpenAlex work ids, e.g. W2741809807"), "scopus": ids("Scopus EIDs, e.g. 2-s2.0-85097"), "path": s("The .bib file, e.g. references.bib")}), &["path"]));
    let has = |t: &str| key_for(t).and_then(secret).is_some();
    if has("tavily") {
        v.push(tool("tavily", "Web search for current information. Returns a short answer and sources with excerpts.",
            json!({"query": s("Search query"), "topic": {"type":"string","enum":["general","news"]}, "days": i("For news: how many days back"), "max_results": i("Default 5, max 20")}), &["query"]));
    }
    if has("exa") {
        v.push(tool("exa", "Semantic web search: finds pages by meaning. Returns title, URL, date, and text.",
            json!({"query": s("What to find, in natural language"), "num_results": i("Default 5, max 25"),
                   "category": s("Optional: company, research paper, news, pdf, github, tweet, personal site, financial report")}), &["query"]));
    }
    if has("linkup") {
        v.push(tool("linkup", "Web search with sourced results.",
            json!({"query": s("Search query"), "depth": {"type":"string","enum":["standard","deep"]}}), &["query"]));
    }
    if has("firecrawl") {
        v.push(tool("firecrawl", "Firecrawl: scrape one page to clean markdown, or crawl a site.",
            json!({"url": s("URL"), "action": {"type":"string","enum":["scrape","crawl"]}, "limit": i("Crawl: max pages, default 5, max 30"), "find": s("What you need from the page, e.g. a question or keywords. Returns only the most relevant passages instead of the whole page"), "part": i("Show part N of a long page (the result says how many parts)")}), &["url"]));
    }
    if has("wos") {
        v.push(tool("wos", "Search Web of Science Core Collection (Clarivate). WoS syntax with field tags, e.g. TS=(deep learning) AND PY=2020-2024, or DO=10.1145/3381831.",
            json!({"query": s("WoS query"), "limit": i("Default 10, max 50")}), &["query"]));
    }
    if has("scopus") {
        v.push(tool("scopus", "Search Scopus (Elsevier) for articles with citation counts. Scopus syntax, e.g. TITLE-ABS-KEY(deep learning) AND PUBYEAR > 2020.",
            json!({"query": s("Scopus query"), "limit": i("Default 10, max 25")}), &["query"]));
    }
    if has("brightdata") {
        v.push(tool("brightdata", "Fetch a page through Bright Data Web Unlocker, for sites that block bots. Returns page text.",
            json!({"url": s("URL"), "find": s("What you need from the page, e.g. a question or keywords. Returns only the most relevant passages instead of the whole page"), "part": i("Show part N of a long page (the result says how many parts)")}), &["url"]));
    }
    if has("searxng") {
        v.push(tool("searxng", "General web search through the user's own SearXNG instance. Use it first for anything on the web, including news and current events (categories news). Returns titles, URLs, and snippets; read a page with curl.",
            json!({"query": s("Search query"), "categories": s("Optional: general, news, it, science"), "limit": i("Results, default 8, max 20")}), &["query"]));
    }
    // Tanpa pencarian web: berita utama dan berita menurut kata kunci dari RSS Google News (tanpa kunci).
    if search_tool().is_none() {
        v.push(tool("berita", "Latest news from Google News, no key needed. Without query: top stories; with query: news matching the keywords. Returns title, source, time, and link. Use it for news, trends, and current events instead of guessing news site URLs.",
            json!({"query": s("Optional keywords"), "lang": {"type":"string","enum":["id","en"],"description":"Indonesian (default) or English news"}, "limit": i("Default 10, max 20")}), &[]));
    }
    v
}

pub fn essence_schema() -> Value {
    tool("essence", "Extract the essentials from text without any network access: URLs, emails, DOIs, and top keywords.",
         json!({"text": s("Text to analyse")}), &["text"])
}

fn str_of(a: &Value, k: &str) -> Option<String> {
    match &a[k] {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn need(a: &Value, k: &str) -> Result<String, String> {
    str_of(a, k).ok_or(format!("argumen `{k}` wajib diisi"))
}

fn int_of(a: &Value, k: &str) -> Option<u64> {
    let v = &a[k];
    v.as_u64().or_else(|| v.as_f64().map(|f| f as u64)).or_else(|| v.as_str()?.trim().parse().ok())
}

fn bool_of(a: &Value, k: &str) -> bool {
    a[k].as_bool().unwrap_or(false) || a[k] == "true"
}

/// Validasi tanpa efek samping. None bila `name` bukan tool internet.
/// Hasilnya: judul, baris tampilan untuk persetujuan, dan argumen yang sudah dirapikan.
/// Judul, baris untuk layar izin, dan argumen yang sudah dirapikan.
pub type Call = (String, Vec<String>, Value);

pub fn prepare(name: &str, a: &Value) -> Option<Result<Call, String>> {
    let known = is_web(name);
    if !known {
        return None;
    }
    Some(prepare_inner(name, a))
}

fn prepare_inner(name: &str, a: &Value) -> Result<Call, String> {
    if let Some(k) = key_for(name)
        && secret(k).is_none()
    {
        return Err(format!("{name} butuh kunci {k} (env atau llmy setup); tidak tersedia"));
    }
    if name == "brightdata" && secret("BRIGHTDATA_ZONE").is_none() {
        return Err("brightdata butuh BRIGHTDATA_ZONE (nama zone Web Unlocker; env atau llmy setup)".into());
    }
    let mut lines = vec![];
    let (mut title, mut args) = match name {
        "curl" => {
            let url = need(a, "url")?;
            if search_page(&split_url(&url)?) {
                return Err(search_page_error());
            }
            let method = str_of(a, "method").unwrap_or("GET".into()).to_ascii_uppercase();
            if !["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD"].contains(&method.as_str()) {
                return Err(format!("method {method} tidak didukung"));
            }
            let headers = parse_headers(&a["headers"])?;
            let body = str_of(a, "body").unwrap_or_default();
            for (k, v) in &headers {
                let secret = ["auth", "key", "token", "cookie", "secret"].iter().any(|w| k.to_ascii_lowercase().contains(w));
                lines.push(format!("{k}: {}", if secret { mask(v) } else { v.clone() }));
            }
            let n = body.lines().count();
            lines.extend(body.lines().take(12).map(str::to_string));
            if n > 12 {
                lines.push(format!("... {} baris lagi", n - 12));
            }
            let h: serde_json::Map<String, Value> = headers.into_iter().map(|(k, v)| (k, json!(v))).collect();
            (format!("curl {method} {url}"), json!({"url": url, "method": method, "headers": h, "body": body, "raw": bool_of(a, "raw")}))
        }
        "github" => {
            let path = github_path(&need(a, "path")?)?;
            (format!("github {path}"), json!({"path": path}))
        }
        "openalex" => {
            let q = need(a, "search")?;
            let mut v = json!({"search": q, "limit": int_of(a, "limit").unwrap_or(10).clamp(1, 50)});
            for k in ["from_year", "to_year"] {
                if let Some(y) = int_of(a, k).filter(|y| (1000..=3000).contains(y)) {
                    v[k] = json!(y);
                }
            }
            (format!("openalex {q}"), v)
        }
        "doi" => {
            let d = clean_doi(&need(a, "doi")?)?;
            (format!("doi {d}"), json!({"doi": d}))
        }
        "bibtex" => {
            let path = need(a, "path")?;
            if !path.to_lowercase().ends_with(".bib") {
                return Err("`path` harus file .bib".into());
            }
            // Model kecil mengirim daftar sebagai string ("10.1/a, 10.2/b") atau satu id.
            let list = |k: &str| -> Result<Vec<String>, String> {
                match &a[k] {
                    Value::Array(x) => Ok(x.iter().map(j).map(|d| d.trim().to_string()).filter(|d| !d.is_empty()).collect()),
                    Value::String(t) => Ok(t.split([',', ' ', '\n', ';']).map(str::trim).filter(|x| !x.is_empty()).map(str::to_string).collect()),
                    Value::Null => Ok(vec![]),
                    _ => Err(format!("argumen `{k}` harus daftar")),
                }
            };
            let mut dois: Vec<String> = vec![];
            for d in list("dois")?.iter().filter(|d| d.contains("10.")) {
                let d = clean_doi(d)?;
                if !dois.contains(&d) {
                    dois.push(d);
                }
            }
            let (mut works, mut eids) = (list("openalex")?, list("scopus")?);
            works.dedup();
            eids.dedup();
            let n = dois.len() + works.len() + eids.len();
            if n == 0 || n > 30 {
                return Err("isi 1 sampai 30 karya: `dois`, `openalex` (W...), atau `scopus` (EID)".into());
            }
            lines.extend(dois.iter().chain(&works).chain(&eids).cloned());
            (format!("bibtex {n} karya -> {path}"), json!({"dois": dois, "openalex": works, "scopus": eids, "path": path}))
        }
        "datacite" => match (str_of(a, "doi"), str_of(a, "query")) {
            (Some(d), _) => {
                let d = clean_doi(&d)?;
                (format!("datacite {d}"), json!({"doi": d}))
            }
            (None, Some(q)) => (format!("datacite cari {q}"), json!({"query": q})),
            _ => return Err("isi `doi`, atau `query` untuk mencari".into()),
        },
        "spider" => {
            let url = need(a, "url")?;
            if search_page(&split_url(&url)?) {
                return Err(search_page_error());
            }
            let depth = int_of(a, "depth").unwrap_or(1).min(3);
            let limit = int_of(a, "limit").unwrap_or(5).clamp(1, 30);
            (format!("spider {url} (kedalaman {depth}, maks. {limit} halaman)"), json!({"url": url, "depth": depth, "limit": limit}))
        }
        "tavily" => {
            let q = need(a, "query")?;
            let topic = if str_of(a, "topic").as_deref() == Some("news") { "news" } else { "general" };
            let mut v = json!({"query": q, "topic": topic, "max_results": int_of(a, "max_results").unwrap_or(5).clamp(1, 20)});
            if let Some(d) = int_of(a, "days").filter(|_| topic == "news") {
                v["days"] = json!(d.clamp(1, 365));
            }
            (format!("tavily {q}"), v)
        }
        "exa" => {
            let q = need(a, "query")?;
            let mut v = json!({"query": q, "num_results": int_of(a, "num_results").unwrap_or(5).clamp(1, 25)});
            if let Some(c) = str_of(a, "category") {
                v["category"] = json!(c);
            }
            (format!("exa {q}"), v)
        }
        "linkup" => {
            let q = need(a, "query")?;
            let depth = if str_of(a, "depth").as_deref() == Some("deep") { "deep" } else { "standard" };
            (format!("linkup {q}"), json!({"query": q, "depth": depth}))
        }
        "firecrawl" => {
            let url = need(a, "url")?;
            split_url(&url)?;
            let action = if str_of(a, "action").as_deref() == Some("crawl") { "crawl" } else { "scrape" };
            let limit = int_of(a, "limit").unwrap_or(5).clamp(1, 30);
            (format!("firecrawl {action} {url}"), json!({"url": url, "action": action, "limit": limit}))
        }
        "wos" => {
            let q = need(a, "query")?;
            (format!("wos {q}"), json!({"query": q, "limit": int_of(a, "limit").unwrap_or(10).clamp(1, 50)}))
        }
        "scopus" => {
            let q = need(a, "query")?;
            (format!("scopus {q}"), json!({"query": q, "limit": int_of(a, "limit").unwrap_or(10).clamp(1, 25)}))
        }
        "brightdata" => {
            let url = need(a, "url")?;
            split_url(&url)?;
            (format!("brightdata {url}"), json!({"url": url}))
        }
        "wikipedia" => {
            // Model kecil kadang memberi URL artikel: bahasa dan judul diambil dari sana.
            let from_url = str_of(a, "title").or(str_of(a, "query")).and_then(|t| wiki_url(&t));
            let lang = from_url.as_ref().map(|u| u.0.clone()).or(str_of(a, "lang")).unwrap_or("en".into()).to_ascii_lowercase();
            if !(2..=12).contains(&lang.len()) || !lang.bytes().all(|b| b.is_ascii_lowercase() || b == b'-') {
                return Err(format!("lang `{lang}` bukan kode bahasa Wikipedia (mis. en, id)"));
            }
            match (from_url.map(|u| u.1).or(str_of(a, "title")), str_of(a, "query")) {
                (Some(t), _) => (format!("wikipedia {lang}: baca {t}"), json!({"title": t, "lang": lang})),
                (None, Some(q)) => {
                    let n = int_of(a, "limit").unwrap_or(5).clamp(1, 20);
                    (format!("wikipedia {lang}: cari {q}"), json!({"query": q, "lang": lang, "limit": n}))
                }
                _ => return Err("isi `query` untuk mencari, atau `title` untuk membaca artikel".into()),
            }
        }
        "stackoverflow" => {
            let site = str_of(a, "site").unwrap_or("stackoverflow".into()).to_ascii_lowercase();
            let site = site.trim_end_matches(".com").trim_end_matches(".stackexchange").to_string();
            if !(2..=40).contains(&site.len()) || !site.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-') {
                return Err(format!("site `{site}` bukan nama situs Stack Exchange (mis. stackoverflow, superuser)"));
            }
            // URL pertanyaan di query: baca pertanyaannya.
            let id = int_of(a, "id").or_else(|| str_of(a, "query").and_then(|q| question_id(&q)));
            match (id, str_of(a, "query")) {
                (Some(id), _) => (format!("stackoverflow {site}: baca pertanyaan {id}"), json!({"id": id, "site": site})),
                (None, Some(q)) => {
                    let n = int_of(a, "limit").unwrap_or(5).clamp(1, 20);
                    (format!("stackoverflow {site}: cari {q}"), json!({"query": q, "site": site, "limit": n}))
                }
                _ => return Err("isi `query` untuk mencari, atau `id` pertanyaan untuk membacanya".into()),
            }
        }
        "berita" => {
            let q = str_of(a, "query").unwrap_or_default();
            let lang = if str_of(a, "lang").is_some_and(|l| l.to_lowercase().starts_with("en")) { "en" } else { "id" };
            let limit = int_of(a, "limit").unwrap_or(10).clamp(1, 20);
            let title = if q.is_empty() { format!("berita utama ({lang})") } else { format!("berita {q} ({lang})") };
            (title, json!({"query": q, "lang": lang, "limit": limit}))
        }
        "searxng" => {
            let q = need(a, "query")?;
            let mut v = json!({"query": q, "limit": int_of(a, "limit").unwrap_or(8).clamp(1, 20)});
            if let Some(c) = str_of(a, "categories").filter(|c| c.bytes().all(|b| b.is_ascii_lowercase() || b == b',' || b == b' ')) {
                v["categories"] = json!(c.replace(' ', ""));
            }
            (format!("searxng {q}"), v)
        }
        _ => unreachable!(),
    };
    if ["curl", "spider", "firecrawl", "brightdata", "wikipedia", "stackoverflow"].contains(&name) {
        if let Some(f) = str_of(a, "find") {
            let f: String = f.chars().take(200).collect();
            title += &format!(" (cari: {f})");
            args["find"] = json!(f);
        }
        if let Some(n) = int_of(a, "part").filter(|n| *n >= 1) {
            title += &format!(" (bagian {n})");
            args["part"] = json!(n);
        }
    }
    Ok((title, lines, args))
}

fn mask(v: &str) -> String {
    let n = v.chars().count();
    if n <= 8 { "***".into() } else { format!("{}...{}", v.chars().take(4).collect::<String>(), v.chars().skip(n - 4).collect::<String>()) }
}

/// Header dari teks `Nama: nilai` per baris, objek JSON, atau string berisi objek JSON.
fn parse_headers(v: &Value) -> Result<Vec<(String, String)>, String> {
    let obj = match v {
        Value::Null => return Ok(vec![]),
        Value::Object(o) => Some(o.clone()),
        Value::String(s) if s.trim().starts_with('{') => match serde_json::from_str::<Value>(s) {
            Ok(Value::Object(o)) => Some(o),
            _ => return Err("headers bukan JSON yang sah".into()),
        },
        Value::String(_) => None,
        _ => return Err("headers harus teks `Nama: nilai` per baris".into()),
    };
    let mut out = vec![];
    match obj {
        Some(o) => {
            for (k, v) in o {
                out.push((k, v.as_str().map(str::to_string).unwrap_or(v.to_string())));
            }
        }
        None => {
            for l in v.as_str().unwrap_or("").lines().filter(|l| !l.trim().is_empty()) {
                let (k, val) = l.split_once(':').ok_or(format!("header tanpa `:`: {l}"))?;
                out.push((k.trim().to_string(), val.trim().to_string()));
            }
        }
    }
    for (k, v) in &out {
        if k.is_empty() || k.contains(|c: char| !c.is_ascii_graphic() || c == ':') || v.contains(|c: char| c.is_control()) {
            return Err(format!("header {k:?} tidak sah"));
        }
        if ["host", "content-length", "connection", "transfer-encoding"].contains(&k.to_ascii_lowercase().as_str()) {
            return Err(format!("header {k} diatur sendiri oleh llmy"));
        }
    }
    Ok(out)
}

fn github_path(p: &str) -> Result<String, String> {
    let mut p = p.trim().to_string();
    for pre in ["https://api.github.com/", "http://api.github.com/", "api.github.com/"] {
        if let Some(r) = p.strip_prefix(pre) {
            p = r.into();
        }
    }
    // URL halaman github.com diterjemahkan ke API, bukan diambil HTML-nya.
    for pre in ["https://github.com/", "http://github.com/", "github.com/"] {
        if let Some(r) = p.strip_prefix(pre) {
            let parts: Vec<&str> = r.trim_end_matches('/').split('/').collect();
            p = match parts.as_slice() {
                [o, r] => format!("repos/{o}/{r}"),
                [o, r, "issues", n, ..] | [o, r, "pull", n, ..] => format!("repos/{o}/{r}/issues/{n}"),
                [o, r, "issues"] => format!("repos/{o}/{r}/issues"),
                [o, r, "pulls"] => format!("repos/{o}/{r}/pulls"),
                [o, r, "releases", ..] => format!("repos/{o}/{r}/releases"),
                [o, r, "blob" | "tree", rf, rest @ ..] => format!("repos/{o}/{r}/contents/{}?ref={rf}", rest.join("/")),
                [u] => format!("users/{u}"),
                _ => return Err("URL github.com ini tidak dikenali; pakai path API, mis. repos/OWNER/REPO".into()),
            };
        }
    }
    let p = p.trim_start_matches('/').replace(' ', "+");
    if p.is_empty() || p.contains("..") || p.contains(|c: char| c.is_control() || c == '#') {
        return Err("path GitHub tidak valid".into());
    }
    Ok(p)
}

fn clean_doi(d: &str) -> Result<String, String> {
    let mut d = d.trim();
    for pre in ["https://doi.org/", "http://doi.org/", "https://dx.doi.org/", "http://dx.doi.org/", "doi.org/", "doi:", "DOI:", "DOI "] {
        if let Some(r) = d.strip_prefix(pre) {
            d = r.trim();
        }
    }
    if !d.starts_with("10.") || !d.contains('/') || d.contains(char::is_whitespace) {
        return Err(format!("`{d}` bukan DOI (harus berbentuk 10.xxxx/...)"));
    }
    Ok(d.to_string())
}

// ---- HTTP ----

struct Url {
    base: String,
    path: String,
    host: String,
    tls: bool,
}

fn split_url(u: &str) -> Result<Url, String> {
    let u = u.trim();
    let (tls, rest) = if let Some(r) = u.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = u.strip_prefix("http://") {
        (false, r)
    } else {
        return Err("URL harus diawali http:// atau https://".into());
    };
    let rest = rest.split('#').next().unwrap_or("");
    let at = rest.find(['/', '?']).unwrap_or(rest.len());
    let (host, path) = rest.split_at(at);
    if host.is_empty() || host.contains(|c: char| c == '@' || c.is_whitespace() || c.is_control()) {
        return Err(format!("URL tidak valid: {u}"));
    }
    if path.contains(|c: char| c.is_control()) {
        return Err("URL mengandung karakter kontrol".into());
    }
    let path = match path {
        "" => "/".to_string(),
        p if p.starts_with('?') => format!("/{p}"),
        p => p.replace(' ', "%20"),
    };
    let scheme = if tls { "https" } else { "http" };
    Ok(Url { base: format!("{scheme}://{host}"), path, host: host.to_ascii_lowercase(), tls })
}

fn join(u: &Url, loc: &str) -> String {
    let loc = loc.trim();
    if loc.starts_with("http://") || loc.starts_with("https://") {
        loc.to_string()
    } else if let Some(r) = loc.strip_prefix("//") {
        format!("{}://{r}", if u.tls { "https" } else { "http" })
    } else if loc.starts_with('/') {
        format!("{}{loc}", u.base)
    } else if loc.starts_with('?') {
        let p = u.path.split('?').next().unwrap_or("/");
        format!("{}{p}{loc}", u.base)
    } else {
        let p = u.path.split('?').next().unwrap_or("/");
        let dir = &p[..p.rfind('/').map_or(0, |i| i + 1)];
        let dir = if dir.is_empty() { "/" } else { dir };
        format!("{}{dir}{loc}", u.base)
    }
}

struct Resp {
    body: String,
    cut: bool,
    url: String,
}

/// Header hanya ikut pengalihan ke host yang sama dan tidak turun ke http, karena bisa
/// berisi kunci.
fn fetch(method: &str, url: &str, headers: &[(&str, String)], body: &str, follow: bool, cancel: &Cancel) -> Result<Resp, String> {
    let (mut url, mut method, mut body) = (url.to_string(), method.to_string(), body.to_string());
    for _ in 0..6 {
        let u = split_url(&url)?;
        let mut raw = String::new();
        let req = Req { base: &u.base, method: &method, path: &u.path, headers, body: &body };
        let r = http::request(&req, cancel, &mut |l| {
            if raw.len() + l.len() > BODY_MAX {
                return Err(CUT.into());
            }
            raw.push_str(l);
            raw.push('\n');
            Ok(())
        });
        match r {
            Ok(()) => return Ok(Resp { body: raw, cut: false, url }),
            Err(f) if f.msg == CUT => return Ok(Resp { body: raw, cut: true, url }),
            Err(f) if follow && (300..400).contains(&f.status) && f.location.is_some() => {
                let next = join(&u, f.location.as_deref().unwrap_or(""));
                let n = split_url(&next)?;
                if !headers.is_empty() && (n.host != u.host || (u.tls && !n.tls)) {
                    return Err(format!("dialihkan ke {next}; tidak diikuti karena membawa header"));
                }
                if f.status == 303 || (matches!(f.status, 301 | 302) && method == "POST") {
                    method = "GET".into();
                    body.clear();
                }
                url = next;
            }
            Err(f) if (300..400).contains(&f.status) => {
                return Err(format!("HTTP {}: dialihkan ke {}", f.status, f.location.unwrap_or_default()));
            }
            Err(f) => return Err(f.msg),
        }
    }
    Err("terlalu banyak pengalihan".into())
}

/// Unduh biner (gambar) dengan GET tanpa header; pengalihan diikuti.
fn fetch_bytes(url: &str, max: u64, cancel: &Cancel) -> Result<Vec<u8>, String> {
    let mut url = url.to_string();
    for _ in 0..6 {
        let u = split_url(&url)?;
        let mut buf = vec![];
        let req = Req { base: &u.base, method: "GET", path: &u.path, headers: &[], body: "" };
        match http::download(&req, cancel, &mut buf, max) {
            Ok(_) => return Ok(buf),
            Err(f) if (300..400).contains(&f.status) && f.location.is_some() => url = join(&u, f.location.as_deref().unwrap_or("")),
            Err(f) => return Err(f.msg),
        }
    }
    Err("terlalu banyak pengalihan".into())
}

/// URL yang menunjuk file gambar (menurut ekstensi path, tanpa query).
fn image_url(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or("").to_lowercase();
    crate::gambar::EXT.iter().any(|e| path.ends_with(&format!(".{e}")))
}

/// Pengalihan diikuti (repo GitHub yang berganti nama dialihkan 301 ke `/repositories/<id>`; W02: 8 kali gagal
/// berturut-turut lalu berhenti). `fetch` tidak membawa header ke host lain atau turun ke http.
pub(crate) fn get_json(url: &str, headers: &[(&str, String)], cancel: &Cancel) -> Result<Value, String> {
    let r = fetch("GET", url, headers, "", true, cancel)?;
    serde_json::from_str(&r.body).map_err(|e| format!("balasan bukan JSON: {e}"))
}

fn get_text(url: &str, headers: &[(&str, String)], cancel: &Cancel) -> Result<String, String> {
    fetch("GET", url, headers, "", true, cancel).map(|r| r.body)
}

pub(crate) fn post_json(url: &str, headers: &[(&str, String)], body: &Value, cancel: &Cancel) -> Result<Value, String> {
    let r = fetch("POST", url, headers, &body.to_string(), false, cancel)?;
    serde_json::from_str(&r.body).map_err(|e| format!("balasan bukan JSON: {e}"))
}

fn enc(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => o.push(b as char),
            b' ' => o.push('+'),
            _ => o += &format!("%{b:02X}"),
        }
    }
    o
}

fn key(tool: &str) -> Result<String, String> {
    let k = key_for(tool).unwrap_or("");
    secret(k).ok_or(format!("{k} belum diset (env atau llmy setup)"))
}

// ---- teks ----

fn re(cell: &'static OnceLock<Regex>, p: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(p).unwrap())
}

/// HTML ke teks biasa: buang skrip, gaya, dan tag; pertahankan pemisah blok.
pub fn html_text(h: &str) -> String {
    static DROP: OnceLock<Vec<Regex>> = OnceLock::new();
    static COMMENT: OnceLock<Regex> = OnceLock::new();
    static BLOCK: OnceLock<Regex> = OnceLock::new();
    static TAG: OnceLock<Regex> = OnceLock::new();
    let drop = DROP.get_or_init(|| {
        ["script", "style", "noscript", "svg", "template", "head", "nav", "aside", "footer", "form", "iframe"]
            .iter()
            .map(|t| Regex::new(&format!(r"(?is)<{t}\b.*?</{t}\s*>")).unwrap())
            .collect()
    });
    static HEAD: OnceLock<Regex> = OnceLock::new();
    let title = page_title(h);
    let mut s = re(&COMMENT, r"(?s)<!--.*?-->").replace_all(h, "").into_owned();
    for r in drop {
        s = r.replace_all(&s, "\n").into_owned();
    }
    s = main_part(&s);
    // Isi <pre> (kode) disimpan utuh: indentasi bermakna, padahal baris lain dirapatkan spasinya.
    static PRE: OnceLock<Regex> = OnceLock::new();
    let mut code: Vec<String> = vec![];
    s = re(&PRE, r"(?is)<pre\b[^>]*>(.*?)</pre\s*>").replace_all(&s, |c: &regex_lite::Captures| {
        let raw = re(&TAG, r"(?s)<[^>]*>").replace_all(&c[1], "");
        let body: Vec<&str> = raw.lines().map(str::trim_end).collect();
        code.push(entities(body.join("\n").trim_matches('\n')));
        format!("\n\u{1}{}\u{1}\n", code.len() - 1)
    }).into_owned();
    // Judul bagian jadi `## `: penanda bagian untuk `focus` dan model.
    s = re(&HEAD, r"(?i)<h[1-6]\b[^>]*>").replace_all(&s, "\n## ").into_owned();
    s = re(&BLOCK, r"(?i)<(/?(p|div|br|li|tr|h[1-6]|section|article|header|footer|nav|main|ul|ol|table|blockquote|pre|hr)\b[^>]*)>").replace_all(&s, "\n").into_owned();
    s = re(&TAG, r"(?s)<[^>]*>").replace_all(&s, "").into_owned();
    let s = entities(&s);
    let mut out = String::new();
    if let Some(t) = title {
        out += &format!("# {t}\n");
    }
    let mut blank = false;
    for l in s.lines() {
        let l = l.split_whitespace().collect::<Vec<_>>().join(" ");
        let pre = l.strip_prefix('\u{1}').and_then(|r| r.strip_suffix('\u{1}')).and_then(|n| code.get(n.parse::<usize>().ok()?));
        if l.is_empty() || pre.is_some_and(|c| c.trim().is_empty()) {
            blank = true;
            continue;
        }
        if blank && !out.is_empty() {
            out.push('\n');
        }
        blank = false;
        match pre {
            Some(c) => out += &format!("```\n{c}\n```"),
            None => out += &l,
        }
        out.push('\n');
    }
    out
}

/// Isi `<main>` (atau `<article>` bila hanya satu) bila ada: menu, sidebar, dan footer situs terbuang.
fn main_part(h: &str) -> String {
    static MAIN: OnceLock<Regex> = OnceLock::new();
    static ART: OnceLock<Regex> = OnceLock::new();
    let keep = |m: Option<regex_lite::Captures>| m.and_then(|c| c.get(1)).map(|m| m.as_str().to_string()).filter(|t| t.len() > 200);
    if let Some(t) = keep(re(&MAIN, r"(?is)<main\b[^>]*>(.*)</main\s*>").captures(h)) {
        return t;
    }
    let arts: Vec<_> = re(&ART, r"(?is)<article\b[^>]*>(.*?)</article\s*>").captures_iter(h).collect();
    if arts.len() == 1 && let Some(t) = keep(arts.into_iter().next()) {
        return t;
    }
    h.to_string()
}

// ---- halaman panjang: bagian, pencarian lokal, cache ----

type Cache = std::sync::Mutex<Vec<(String, Instant, std::sync::Arc<String>)>>;

/// Halaman yang sudah diambil, per URL, selama proses (15 menit, maks. 32).
fn cache() -> &'static Cache {
    static C: OnceLock<Cache> = OnceLock::new();
    C.get_or_init(Default::default)
}

fn cache_get(key: &str) -> Option<std::sync::Arc<String>> {
    let mut c = cache().lock().ok()?;
    c.retain(|(_, t, _)| t.elapsed() < Duration::from_secs(900));
    c.iter().find(|(k, _, _)| k == key).map(|(_, _, v)| v.clone())
}

fn cache_put(key: &str, text: &str) {
    if let Ok(mut c) = cache().lock() {
        c.retain(|(k, _, _)| k != key);
        if c.len() >= 32 {
            c.remove(0);
        }
        c.push((key.to_string(), Instant::now(), std::sync::Arc::new(text.to_string())));
    }
}

/// Batas satu jawaban halaman: separuh batas hasil tool, jadi halaman panjang tidak memenuhi context.
fn page_max(max: usize) -> usize {
    (max / 2).max(2_000)
}

/// Bagian halaman, dipotong di batas baris.
fn parts(text: &str, size: usize) -> Vec<&str> {
    let mut v = vec![];
    let mut rest = text;
    while rest.len() > size {
        let mut i = size;
        while !rest.is_char_boundary(i) {
            i -= 1;
        }
        let cut = rest[..i].rfind('\n').filter(|n| *n > size / 2).map_or(i, |n| n + 1);
        v.push(&rest[..cut]);
        rest = &rest[cut..];
    }
    if !rest.trim().is_empty() || v.is_empty() {
        v.push(rest);
    }
    v
}

fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
}

/// Kata untuk pencocokan: 6 huruf pertama, jadi "concurrently" cocok dengan "concurrency" (stemming kasar,
/// tanpa kamus per bahasa).
fn stem(w: &str) -> String {
    w.chars().take(6).collect()
}

/// Paragraf beserta judul bagian terdekat; paragraf pendek digabung agar konteksnya tidak hilang.
fn passages(text: &str) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = vec![];
    let mut head = String::new();
    for block in text.split("\n\n") {
        let block = block.trim();
        if block.is_empty() {
            continue;
        }
        for l in block.lines().filter(|l| l.starts_with("## ") || l.starts_with("=== ") || l.starts_with("# ")) {
            head = l.to_string();
        }
        match v.last_mut() {
            Some((h, b)) if *h == head && b.len() < 300 => {
                b.push('\n');
                b.push_str(block);
            }
            _ => v.push((head.clone(), block.to_string())),
        }
    }
    v
}

/// Teks halaman untuk model: utuh bila pendek; bila panjang, bagian `part`, atau paragraf yang paling cocok
/// dengan `find` (BM25 per paragraf, tanpa jaringan), atau bagian pertama dengan daftar judul bagian.
pub(crate) fn focus(text: &str, a: &Value, summary: String, max: usize) -> Output {
    let size = page_max(max);
    let all = parts(text, size);
    let n = all.len();
    let tail = |k: usize| format!("\n[part {k} of {n}. Ask for another part with part, or for specific content with find]");
    if let Some(k) = a["part"].as_u64() {
        let k = (k as usize).clamp(1, n);
        return Output { text: format!("{}{}", all[k - 1], tail(k)), summary: format!("{summary}, bagian {k}/{n}"), ok: true };
    }
    let find = a["find"].as_str().unwrap_or("");
    if n == 1 && find.is_empty() {
        return Output { text: text.to_string(), summary, ok: true };
    }
    let stop: HashSet<&str> = STOP.split_whitespace().collect();
    let terms: Vec<String> = words(find).into_iter().filter(|w| w.chars().count() >= 2 && !stop.contains(w.as_str())).map(|w| stem(&w)).collect::<HashSet<_>>().into_iter().collect();
    let ps = passages(text);
    if !terms.is_empty() && !ps.is_empty() {
        let docs: Vec<Vec<String>> = ps.iter().map(|(h, b)| words(&format!("{h} {b}")).iter().map(|w| stem(w)).collect()).collect();
        let avg = docs.iter().map(Vec::len).sum::<usize>() as f64 / docs.len() as f64;
        let df = |t: &str| docs.iter().filter(|d| d.iter().any(|w| w == t)).count() as f64;
        let idf: Vec<f64> = terms.iter().map(|t| ((docs.len() as f64 - df(t) + 0.5) / (df(t) + 0.5) + 1.0).ln()).collect();
        let mut scored: Vec<(f64, usize)> = docs.iter().enumerate().map(|(i, d)| {
            let len = d.len() as f64;
            let s: f64 = terms.iter().zip(&idf).map(|(t, idf)| {
                let tf = d.iter().filter(|w| *w == t).count() as f64;
                idf * tf * 2.2 / (tf + 1.2 * (0.25 + 0.75 * len / avg.max(1.0)))
            }).sum();
            (s, i)
        }).filter(|(s, _)| *s > 0.0).collect();
        scored.sort_by(|x, y| y.0.total_cmp(&x.0).then(x.1.cmp(&y.1)));
        if !scored.is_empty() {
            let (mut pick, mut used) = (vec![], 0);
            for (_, i) in &scored {
                let len = ps[*i].0.len() + ps[*i].1.len() + 8;
                if used + len > size && !pick.is_empty() {
                    continue;
                }
                used += len;
                pick.push(*i);
            }
            pick.sort();
            let mut out = format!("[{} of {} passages match \"{find}\"; most relevant first by position]\n", pick.len(), ps.len());
            let mut last = String::new();
            for i in pick {
                let (h, b) = &ps[i];
                if *h != last && !h.is_empty() && !b.starts_with(h.as_str()) {
                    out += &format!("\n{h}\n");
                }
                last = h.clone();
                let (b, _) = cut(b, size);
                out += &format!("{b}\n…\n");
            }
            if n > 1 {
                out += &format!("[the full page has {n} parts; part gives one in order]");
            }
            return Output { text: out, summary: format!("{summary}, {} bagian cocok", scored.len().min(ps.len())), ok: true };
        }
    }
    // Tanpa find, atau tidak ada yang cocok: bagian pertama dan daftar judul bagian.
    let mut heads: Vec<&str> = text.lines().filter(|l| l.starts_with("## ") || l.starts_with("=== ")).collect();
    if heads.len() > 40 {
        // Awal dan akhir: bagian penutup (instalasi, referensi) sering yang dicari.
        let k = heads.len();
        heads.drain(25..k - 15);
        heads.insert(25, "...");
    }
    let mut out = String::new();
    if !find.is_empty() {
        out += &format!("[no passage contains the words of \"{find}\"; try other words, or read the parts]\n");
    }
    if n > 1 && !heads.is_empty() {
        out += &format!("[sections of this page]\n{}\n\n", heads.join("\n"));
    }
    out += all[0];
    if n > 1 {
        out += &tail(1);
    }
    Output { text: out, summary: format!("{summary}, bagian 1/{n}"), ok: true }
}

fn page_title(h: &str) -> Option<String> {
    static T: OnceLock<Regex> = OnceLock::new();
    let c = re(&T, r"(?is)<title[^>]*>(.*?)</title>").captures(h)?;
    let t = entities(c.get(1)?.as_str()).split_whitespace().collect::<Vec<_>>().join(" ");
    (!t.is_empty()).then_some(t)
}

fn entities(s: &str) -> String {
    static NUM: OnceLock<Regex> = OnceLock::new();
    let s = re(&NUM, r"&#(x[0-9a-fA-F]+|[0-9]+);").replace_all(s, |c: &regex_lite::Captures| {
        let n = &c[1];
        let v = match n.strip_prefix('x') {
            Some(h) => u32::from_str_radix(h, 16).ok(),
            None => n.parse().ok(),
        };
        v.and_then(char::from_u32).filter(|c| !c.is_control() || *c == '\n').map(String::from).unwrap_or_default()
    });
    s.replace("&nbsp;", " ").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"")
        .replace("&apos;", "'").replace("&mdash;", "—").replace("&ndash;", "–").replace("&hellip;", "…")
        .replace("&amp;", "&")
}

fn looks_html(s: &str) -> bool {
    let h: String = s.chars().take(1024).collect::<String>().to_ascii_lowercase();
    h.contains("<!doctype html") || h.contains("<html") || h.contains("<body") || h.contains("<head")
}

pub(crate) fn cut(s: &str, max: usize) -> (String, bool) {
    if s.len() <= max {
        return (s.to_string(), false);
    }
    let mut i = max;
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    (format!("{}\n... [{} byte dipotong]", &s[..i], s.len() - i), true)
}

fn done(text: String, summary: String, max: usize) -> Output {
    let (text, _) = cut(&text, max);
    Output { text, summary, ok: true }
}

fn kb(n: usize) -> String {
    if n < 1024 { format!("{n} B") } else { format!("{:.1} KB", n as f64 / 1024.0) }
}

/// Buang isian API yang tidak berguna bagi model (URL API, id node) agar hemat token.
fn prune(v: &mut Value) {
    match v {
        Value::Object(o) => {
            o.retain(|k, _| !((k.ends_with("_url") && k != "html_url") || k == "node_id" || k == "gravatar_id" || k == "_links"));
            for x in o.values_mut() {
                prune(x);
            }
        }
        Value::Array(a) => a.iter_mut().for_each(prune),
        _ => {}
    }
}

fn b64decode(s: &str) -> Option<Vec<u8>> {
    let mut out = vec![];
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\n' | b'\r' | b' ' => continue,
            _ => return None,
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

fn j(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        v => v.to_string(),
    }
}

// ---- jalankan ----

pub fn run(tool: &str, a: &Value, max: usize, cancel: &Cancel) -> Output {
    let r = match tool {
        "curl" => curl(a, max, cancel),
        "github" => github(a, max, cancel),
        "openalex" => openalex(a, max, cancel),
        "doi" => doi(a, max, cancel),
        "datacite" => datacite(a, max, cancel),
        "bibtex" => bibtex(a, max, cancel),
        "spider" => spider(a, max, cancel),
        "tavily" => tavily(a, max, cancel),
        "exa" => exa(a, max, cancel),
        "linkup" => linkup(a, max, cancel),
        "firecrawl" => firecrawl(a, max, cancel),
        "scopus" => scopus(a, max, cancel),
        "wos" => wos(a, max, cancel),
        "brightdata" => brightdata(a, max, cancel),
        "wikipedia" => wikipedia(a, max, cancel),
        "stackoverflow" => stackoverflow(a, max, cancel),
        "searxng" => searxng(a, max, cancel),
        "berita" => berita(a, max, cancel),
        _ => Err(format!("tool {tool} tidak ada")),
    };
    r.unwrap_or_else(|e| if cancel.is_set() { Output::err("dibatalkan pengguna") } else { Output::err(e) })
}

fn curl(a: &Value, max: usize, cancel: &Cancel) -> Result<Output, String> {
    let url = j(&a["url"]);
    // Gambar (2026-12-06): diunduh biner dan diberikan sebagai gambar (model vision melihatnya, model teks mendapat salinan).
    if (bool_of(a, "image") || image_url(&url)) && matches!(a["method"].as_str(), None | Some("GET")) {
        let bytes = fetch_bytes(&url, crate::gambar::MAX_INPUT, cancel)?;
        let (b64, note) = crate::gambar::prepare(&bytes)?;
        let q = a["question"].as_str().filter(|q| !q.trim().is_empty()).map(|q| format!(". Question about it: {q}")).unwrap_or_default();
        crate::pdf::push_image(format!("Image from {url}{q}"), b64);
        let note = if note.is_empty() { String::new() } else { format!(", {note}") };
        return Ok(Output { text: format!("{url}: image ({}{note}).", kb(bytes.len())), summary: format!("gambar {}{note}", kb(bytes.len())), ok: true });
    }
    // GET sederhana disimpan: membuka bagian lain atau mencari hal lain tidak mengambil ulang halaman.
    let plain = matches!(a["method"].as_str(), None | Some("GET")) && a["headers"].as_object().is_none_or(|o| o.is_empty())
        && a["body"].as_str().unwrap_or("").is_empty() && !bool_of(a, "raw");
    let key = format!("curl {url}");
    if plain && let Some(text) = cache_get(&key) {
        return Ok(focus(&text, a, "dari cache".into(), max));
    }
    let headers: Vec<(String, String)> = a["headers"].as_object().map(|o| o.iter().map(|(k, v)| (k.clone(), j(v))).collect()).unwrap_or_default();
    let h: Vec<(&str, String)> = headers.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
    let r = fetch(&j(&a["method"]), &url, &h, a["body"].as_str().unwrap_or(""), true, cancel)?;
    let html = looks_html(&r.body) && !bool_of(a, "raw");
    let mut text = if html { html_text(&r.body) } else { r.body.clone() };
    if r.url != url {
        text = format!("(dialihkan ke {})\n{text}", r.url);
    }
    if r.cut {
        text += "\n... [balasan terlalu besar, dipotong]";
    }
    let summary = format!("{}{}", kb(r.body.len()), if html { ", HTML jadi teks" } else { "" });
    if text.trim().is_empty() {
        return Ok(done("(balasan kosong)".into(), summary, max));
    }
    if plain {
        cache_put(&key, &text);
    }
    Ok(focus(&text, a, summary, max))
}

fn github(a: &Value, max: usize, cancel: &Cancel) -> Result<Output, String> {
    let path = j(&a["path"]);
    let mut h: Vec<(&str, String)> = vec![("Accept", "application/vnd.github+json".into()), ("X-GitHub-Api-Version", "2022-11-28".into())];
    if let Some(t) = secret("GITHUB_TOKEN") {
        h.push(("Authorization", format!("Bearer {t}")));
    }
    let mut v = get_json(&format!("https://api.github.com/{path}"), &h, cancel)?;
    // readme dan contents: isi file dikirim base64.
    if v["encoding"] == "base64"
        && let Some(c) = v["content"].as_str()
        && let Some(b) = b64decode(c)
    {
        let name = j(&v["path"]);
        let text = String::from_utf8_lossy(&b).into_owned();
        return Ok(done(format!("{name}\n\n{text}"), format!("{name}, {}", kb(b.len())), max));
    }
    prune(&mut v);
    let summary = match &v {
        Value::Array(x) => format!("{} entri", x.len()),
        o if o["total_count"].is_number() => format!("{} hasil", o["total_count"]),
        _ => "ok".into(),
    };
    Ok(done(serde_json::to_string_pretty(&v).unwrap_or_default(), summary, max))
}

/// GET JSON dengan jeda bila server membatasi permintaan (HTTP 429): E15b, `openalex` kena 429 di 18 dari 60 jalan.
fn get_json_patient(url: &str, headers: &[(&str, String)], cancel: &Cancel) -> Result<Value, String> {
    for wait in [2, 5] {
        match get_json(url, headers, cancel) {
            Err(e) if e.starts_with("HTTP 429") => {
                for _ in 0..wait * 10 {
                    if cancel.is_set() {
                        return Err("dibatalkan".into());
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
            }
            r => return r,
        }
    }
    get_json(url, headers, cancel)
}

/// OpenAlex sejak 2026: tanpa kunci, anggaran harian dibagi per alamat IP (pencarian 10 kredit dari 1.000) dan habis dalam
/// setengah jam pemakaian (E16: 429 di 60 dari 74 pencarian, "resets at midnight UTC"). Kunci gratis (`OPENALEX_API_KEY`) punya
/// anggaran sendiri. Sesudah sekali ditolak walau ditunggu, OpenAlex tidak dicoba lagi di proses ini; pencarian pindah ke Crossref.
static OA_SPENT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn openalex_get(url: &str, cancel: &Cancel) -> Result<Value, String> {
    use std::sync::atomic::Ordering;
    if OA_SPENT.load(Ordering::Relaxed) {
        return Err("HTTP 429: anggaran OpenAlex habis (dicoba sebelumnya di sesi ini)".into());
    }
    let h: Vec<(&str, String)> = secret("OPENALEX_API_KEY").map(|k| vec![("Authorization", format!("Bearer {k}"))]).unwrap_or_default();
    let r = get_json_patient(url, &h, cancel);
    if matches!(&r, Err(e) if e.starts_with("HTTP 429")) {
        OA_SPENT.store(true, Ordering::Relaxed);
    }
    r
}

fn openalex(a: &Value, max: usize, cancel: &Cancel) -> Result<Output, String> {
    let (_, _, oa) = registries();
    let mut url = format!("{oa}?search={}&per-page={}", enc(&j(&a["search"])), a["limit"].as_u64().unwrap_or(10));
    let mut f = vec![];
    if let Some(y) = a["from_year"].as_u64() {
        f.push(format!("from_publication_date:{y}-01-01"));
    }
    if let Some(y) = a["to_year"].as_u64() {
        f.push(format!("to_publication_date:{y}-12-31"));
    }
    if !f.is_empty() {
        url += &format!("&filter={}", f.join(","));
    }
    let v = match openalex_get(&url, cancel) {
        Ok(v) => v,
        Err(e) if e.starts_with("HTTP 429") => {
            // Kuota habis: cari di Crossref (tanpa kunci), supaya model tetap punya rekaman asli dan tidak menulis dari ingatan.
            let (n, list) = crossref_refs(&j(&a["search"]), a["limit"].as_u64().unwrap_or(10).min(20), a["from_year"].as_u64(), a["to_year"].as_u64(), cancel)
                .map_err(|e2| format!("OpenAlex menolak (kuota habis) dan Crossref gagal: {e2}. Untuk memeriksa DOI pakai doi atau datacite."))?;
            let text = format!("OpenAlex quota is used up; these {n} results come from Crossref instead.\n{}{}", list, OA_KEY_HINT);
            return Ok(done(text, format!("{n} hasil (Crossref; OpenAlex kuota habis)"), max));
        }
        Err(e) => return Err(e),
    };
    let items = v["results"].as_array().cloned().unwrap_or_default();
    let mut out = format!("{} hasil total\n", v["meta"]["count"]);
    for w in &items {
        let authors: Vec<String> = w["authorships"].as_array().map(|x| x.iter().take(6).map(|a| j(&a["author"]["display_name"])).collect()).unwrap_or_default();
        out += &format!("\n- {} ({})\n  {}\n", j(&w["title"]), j(&w["publication_year"]), authors.join(", "));
        let venue = j(&w["primary_location"]["source"]["display_name"]);
        if !venue.is_empty() {
            out += &format!("  {venue}\n");
        }
        out += &format!("  DOI: {} · sitasi: {} · {}\n", j(&w["doi"]), j(&w["cited_by_count"]), j(&w["id"]));
        let abs = abstract_of(&w["abstract_inverted_index"]);
        if !abs.is_empty() {
            out += &format!("  Abstrak: {}\n", abs.chars().take(600).collect::<String>());
        }
    }
    Ok(done(out, format!("{} hasil", items.len()), max))
}

/// OpenAlex menyimpan abstrak sebagai indeks kata -> posisi.
fn abstract_of(v: &Value) -> String {
    let Some(o) = v.as_object() else { return String::new() };
    let mut w: Vec<(u64, &str)> = vec![];
    for (k, pos) in o {
        for p in pos.as_array().into_iter().flatten() {
            if let Some(p) = p.as_u64() {
                w.push((p, k));
            }
        }
    }
    w.sort();
    w.iter().map(|x| x.1).collect::<Vec<_>>().join(" ")
}

/// Hasil "tidak terdaftar" adalah jawaban, bukan kegagalan tool: E15b, DOI karangan yang diperiksa model dihitung
/// gagal dan delapan berturut-turut menghentikan giliran sebelum gerbang sumber sempat menandai file.
fn unregistered(d: &str, max: usize) -> Output {
    done(format!("DOI {d} {}: kemungkinan besar karangan. Jangan dipakai; cari rujukan yang benar dengan openalex atau \
                  datacite, atau tulis bahwa rujukan itu belum terverifikasi.", crate::sumber::UNREGISTERED),
         "tidak terdaftar".into(), max)
}

fn doi(a: &Value, max: usize, cancel: &Cancel) -> Result<Output, String> {
    let d = j(&a["doi"]);
    let (cr, dc, _) = registries();
    let v = match get_json(&format!("{cr}/{}", doi_path(&d)), &[], cancel) {
        Ok(v) => v,
        // DOI arXiv, Zenodo, dsb. terdaftar di DataCite, bukan Crossref.
        Err(e) if e.starts_with("HTTP 404") => {
            return match get_json(&format!("{dc}/{}", doi_path(&d)), &[], cancel) {
                Ok(v) => Ok(done(format!("(terdaftar di DataCite)\n{}", datacite_text(&v["data"])), d.chars().take(60).collect(), max)),
                Err(e) if e.starts_with("HTTP 404") => Ok(unregistered(&d, max)),
                Err(e) => Err(e),
            };
        }
        Err(e) => return Err(e),
    };
    let m = &v["message"];
    let first = |k: &str| j(&m[k][0]);
    let authors: Vec<String> = m["author"].as_array().map(|x| x.iter().map(|a| format!("{} {}", j(&a["given"]), j(&a["family"])).trim().to_string()).collect()).unwrap_or_default();
    let year = j(&m["issued"]["date-parts"][0][0]);
    let mut out = format!("{}\n{}\n{} ({year})\n", first("title"), authors.join(", "), first("container-title"));
    out += &format!("Jenis: {} · Penerbit: {} · Sitasi: {}\nDOI: {} · {}\n", j(&m["type"]), j(&m["publisher"]), j(&m["is-referenced-by-count"]), j(&m["DOI"]), j(&m["URL"]));
    for (k, label) in [("volume", "Volume"), ("issue", "Nomor"), ("page", "Halaman")] {
        if !m[k].is_null() {
            out += &format!("{label}: {}\n", j(&m[k]));
        }
    }
    if let Some(ab) = m["abstract"].as_str() {
        out += &format!("\nAbstrak: {}\n", html_text(ab).trim());
    }
    Ok(done(out, first("title").chars().take(60).collect(), max))
}

/// `https://id.wikipedia.org/wiki/Judul_Artikel` -> ("id", "Judul Artikel").
fn wiki_url(s: &str) -> Option<(String, String)> {
    let rest = s.trim().strip_prefix("https://").or(s.trim().strip_prefix("http://"))?;
    let (host, path) = rest.split_once('/')?;
    let lang = host.strip_suffix(".wikipedia.org")?.trim_start_matches("www.").trim_end_matches(".m");
    let title = path.strip_prefix("wiki/")?.split(['#', '?']).next()?;
    let title = percent_decode(title).replace('_', " ");
    (!lang.is_empty() && !title.is_empty()).then(|| (lang.to_string(), title))
}

pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len()
            && let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `.../questions/12345/judul` -> 12345.
fn question_id(s: &str) -> Option<u64> {
    let i = s.find("/questions/")?;
    s[i + 11..].split('/').next()?.parse().ok()
}

fn wikipedia(a: &Value, max: usize, cancel: &Cancel) -> Result<Output, String> {
    let lang = j(&a["lang"]);
    let host = format!("https://{lang}.wikipedia.org");
    if let Some(t) = a["title"].as_str() {
        let key = format!("wikipedia {lang} {t}");
        if let Some(text) = cache_get(&key) {
            return Ok(focus(&text, a, "dari cache".into(), max));
        }
        let url = format!("{host}/w/api.php?action=query&prop=extracts&explaintext=1&redirects=1&format=json&formatversion=2&titles={}", enc(t));
        let text = wiki_page(&get_json(&url, &[], cancel)?, &host)?;
        cache_put(&key, &text);
        return Ok(focus(&text, a, kb(text.len()), max));
    }
    let url = format!("{host}/w/rest.php/v1/search/page?q={}&limit={}", enc(&j(&a["query"])), a["limit"].as_u64().unwrap_or(5));
    let (text, n) = wiki_search(&get_json(&url, &[], cancel)?, &host);
    Ok(done(text, format!("{n} artikel"), max))
}

/// Teks artikel dari `prop=extracts`; judul bagian `== X ==` jadi `## X` agar `focus` bisa membuat daftar isi.
fn wiki_page(v: &Value, host: &str) -> Result<String, String> {
    let p = &v["query"]["pages"][0];
    let title = j(&p["title"]);
    if p["missing"] == true || p["invalid"] == true {
        return Err(format!("artikel `{title}` tidak ada di {host}; cari dulu dengan query"));
    }
    let mut out = format!("# {title}\n{host}/wiki/{}\n\n", title.replace(' ', "_"));
    for l in j(&p["extract"]).lines() {
        let t = l.trim();
        if t.len() > 4 && t.starts_with("==") && t.ends_with("==") {
            out += &format!("## {}\n", t.trim_matches('=').trim());
        } else {
            out += l;
            out.push('\n');
        }
    }
    Ok(out)
}

fn wiki_search(v: &Value, host: &str) -> (String, usize) {
    let pages = v["pages"].as_array().cloned().unwrap_or_default();
    let mut out = String::new();
    for p in &pages {
        let desc = j(&p["description"]);
        let ex = one_line(&html_text(&j(&p["excerpt"])));
        out += &format!("- {}{}\n  {ex}\n  {host}/wiki/{}\n", j(&p["title"]), if desc.is_empty() { String::new() } else { format!(": {desc}") }, j(&p["key"]));
    }
    if pages.is_empty() {
        out = "Tidak ada artikel yang cocok.\n".into();
    } else {
        out += "\n(Read an article: wikipedia with title.)\n";
    }
    (out, pages.len())
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn stackoverflow(a: &Value, max: usize, cancel: &Cancel) -> Result<Output, String> {
    let site = j(&a["site"]);
    let api = "https://api.stackexchange.com/2.3";
    if let Some(id) = a["id"].as_u64() {
        let key = format!("stackoverflow {site} {id}");
        if let Some(text) = cache_get(&key) {
            return Ok(focus(&text, a, "dari cache".into(), max));
        }
        let q = get_json(&format!("{api}/questions/{id}?site={site}&filter=withbody"), &[], cancel)?;
        let ans = get_json(&format!("{api}/questions/{id}/answers?site={site}&sort=votes&order=desc&pagesize=5&filter=withbody"), &[], cancel)?;
        let text = se_question(&q, &ans).ok_or(format!("pertanyaan {id} tidak ada di {site}"))?;
        cache_put(&key, &text);
        return Ok(focus(&text, a, kb(text.len()), max));
    }
    let url = format!("{api}/search/advanced?order=desc&sort=relevance&q={}&site={site}&pagesize={}", enc(&j(&a["query"])), a["limit"].as_u64().unwrap_or(5));
    let (text, n) = se_search(&get_json(&url, &[], cancel)?);
    Ok(done(text, format!("{n} pertanyaan"), max))
}

fn se_search(v: &Value) -> (String, usize) {
    let items = v["items"].as_array().cloned().unwrap_or_default();
    let mut out = String::new();
    for q in &items {
        let tags: Vec<String> = q["tags"].as_array().map(|t| t.iter().map(j).collect()).unwrap_or_default();
        let accepted = if q["accepted_answer_id"].is_number() { ", ada jawaban diterima" } else { "" };
        out += &format!("- id {} · skor {} · {} jawaban{accepted}\n  {}\n  [{}] {}\n",
            j(&q["question_id"]), j(&q["score"]), j(&q["answer_count"]), entities(&j(&q["title"])), tags.join(", "), j(&q["link"]));
    }
    if items.is_empty() {
        out = "Tidak ada pertanyaan yang cocok.\n".into();
    } else {
        out += "\n(Read a question with its answers: stackoverflow with id.)\n";
    }
    if let Some(n) = v["quota_remaining"].as_u64().filter(|n| *n < 30) {
        out += &format!("(Kuota Stack Exchange tanpa kunci tersisa {n} permintaan hari ini.)\n");
    }
    (out, items.len())
}

fn se_question(q: &Value, ans: &Value) -> Option<String> {
    let q = q["items"].as_array()?.first()?;
    let tags: Vec<String> = q["tags"].as_array().map(|t| t.iter().map(j).collect()).unwrap_or_default();
    let mut out = format!("# {}\n{} · skor {} · [{}]\n\n{}\n", entities(&j(&q["title"])), j(&q["link"]), j(&q["score"]), tags.join(", "), html_text(&j(&q["body"])).trim());
    for a in ans["items"].as_array().into_iter().flatten() {
        let acc = if a["is_accepted"] == true { ", diterima" } else { "" };
        out += &format!("\n## Jawaban (skor {}{acc})\n{}\n", j(&a["score"]), html_text(&j(&a["body"])).trim());
    }
    Some(out)
}

fn searxng(a: &Value, max: usize, cancel: &Cancel) -> Result<Output, String> {
    let base = key("searxng")?.trim_end_matches('/').to_string();
    let mut url = format!("{base}/search?q={}&format=json", enc(&j(&a["query"])));
    if let Some(c) = a["categories"].as_str() {
        url += &format!("&categories={c}");
    }
    let first = get_json(&url, &[], cancel);
    // SearXNG yang dipasang llmy dinyalakan saat dibutuhkan; instance pengguna sendiri tidak disentuh.
    let (v, note) = match first {
        Err(e) if !e.starts_with("HTTP ") && !cancel.is_set() && let Some(d) = crate::searx::managed(&base) => {
            let t = Instant::now();
            crate::searx::start(&d, cancel).map_err(|s| format!("{e}\nMenyalakan SearXNG lokal gagal: {s}"))?;
            (get_json(&url, &[], cancel), format!(", SearXNG lokal dinyalakan ({} dtk)", t.elapsed().as_secs()))
        }
        r => (r, String::new()),
    };
    let v = v.map_err(|e| {
        if e.starts_with("HTTP 403") { "HTTP 403: SearXNG menolak format JSON. Tambahkan `json` ke `search: formats:` di settings.yml instance itu.".into() } else { e }
    })?;
    let (text, n) = searx_results(&v, a["limit"].as_u64().unwrap_or(8) as usize);
    Ok(done(text, format!("{n} hasil{note}"), max))
}

fn searx_results(v: &Value, limit: usize) -> (String, usize) {
    let mut out = String::new();
    for x in v["answers"].as_array().into_iter().flatten() {
        let t = if x.is_string() { j(x) } else { j(&x["answer"]) };
        if !t.is_empty() {
            out += &format!("Jawaban: {}\n", one_line(&t));
        }
    }
    let items: Vec<&Value> = v["results"].as_array().into_iter().flatten().take(limit).collect();
    for r in &items {
        out += &format!("- {}\n  {}\n", one_line(&j(&r["title"])), j(&r["url"]));
        let c = one_line(&j(&r["content"]));
        if !c.is_empty() {
            out += &format!("  {}\n", c.chars().take(400).collect::<String>());
        }
    }
    if items.is_empty() && out.is_empty() {
        out = "Tidak ada hasil.\n".into();
    }
    (out, items.len())
}

const DATACITE: &str = "https://api.datacite.org";

fn datacite(a: &Value, max: usize, cancel: &Cancel) -> Result<Output, String> {
    let (_, dc, _) = registries();
    if let Some(d) = a["doi"].as_str() {
        let v = match get_json(&format!("{dc}/{}", doi_path(d)), &[], cancel) {
            Ok(v) => v,
            Err(e) if e.starts_with("HTTP 404") => {
                return match doi_title(d, cancel)? {
                    Some(t) => Ok(done(format!("{d} tidak ada di DataCite, tetapi terdaftar di Crossref: \"{t}\". Detail: tool doi."), "di Crossref".into(), max)),
                    None => Ok(unregistered(d, max)),
                };
            }
            Err(e) => return Err(e),
        };
        let t = datacite_text(&v["data"]);
        return Ok(done(t, d.chars().take(60).collect(), max));
    }
    let url = format!("{dc}?query={}&page%5Bsize%5D=8", enc(&j(&a["query"])));
    let v = get_json(&url, &[], cancel)?;
    let items = v["data"].as_array().cloned().unwrap_or_default();
    let mut out = format!("{} hasil total\n", j(&v["meta"]["total"]));
    for d in &items {
        out += &format!("\n{}", datacite_text(d));
    }
    Ok(done(out, format!("{} hasil", items.len()), max))
}

/// Satu rekaman DataCite: judul, pembuat, penerbit, tahun, jenis, DOI.
pub fn datacite_text(d: &Value) -> String {
    let a = &d["attributes"];
    let creators: Vec<String> = a["creators"].as_array().map(|x| x.iter().take(8).map(|c| {
        let n = j(&c["name"]);
        if n.is_empty() { format!("{} {}", j(&c["givenName"]), j(&c["familyName"])).trim().to_string() } else { n }
    }).collect()).unwrap_or_default();
    let mut out = format!("- {} ({})\n  {}\n  {} · {} · DOI: {}\n", j(&a["titles"][0]["title"]), j(&a["publicationYear"]), creators.join("; "),
        j(&a["publisher"]), j(&a["types"]["resourceTypeGeneral"]), j(&a["doi"]));
    if let Some(ab) = a["descriptions"].as_array().and_then(|x| x.iter().find(|d| d["descriptionType"] == "Abstract")) {
        out += &format!("  Abstrak: {}\n", one_line(&j(&ab["description"])).chars().take(600).collect::<String>());
    }
    out
}

fn doi_path(d: &str) -> String {
    d.chars().map(|c| match c { ' ' => "%20".into(), '#' => "%23".into(), '?' => "%3F".into(), c => c.to_string() }).collect()
}

/// Berita dari RSS Google News (feed publik untuk pembaca RSS, tanpa kunci). Tautan artikel adalah alamat Google News yang
/// mengalihkan lewat JavaScript, jadi judul dan sumbernya yang utama; isi artikel dicari dari situs sumber.
/// Khusus uji: `LLMY_BERITA_UJI` (alamat lokal) menggantikan `https://news.google.com`.
fn berita(a: &Value, max: usize, cancel: &Cancel) -> Result<Output, String> {
    let base = crate::provider::env("LLMY_BERITA_UJI").filter(|b| crate::http::is_local(b)).unwrap_or_else(|| "https://news.google.com".into());
    let q = j(&a["query"]);
    let region = if a["lang"] == "en" { "hl=en-US&gl=US&ceid=US:en" } else { "hl=id&gl=ID&ceid=ID:id" };
    let url = if q.is_empty() { format!("{base}/rss?{region}") } else { format!("{base}/rss/search?q={}&{region}", enc(&q)) };
    let xml = get_text(&url, &[], cancel)?;
    static ITEM: OnceLock<Regex> = OnceLock::new();
    let tag = |item: &str, t: &str| -> String {
        let open = format!("<{t}");
        let Some(i) = item.find(&open) else { return String::new() };
        let Some(gt) = item[i..].find('>') else { return String::new() };
        let rest = &item[i + gt + 1..];
        let v = rest.find(&format!("</{t}>")).map_or("", |e| &rest[..e]);
        let v = v.trim().trim_start_matches("<![CDATA[").trim_end_matches("]]>");
        entities(v).trim().to_string()
    };
    let limit = int_of(a, "limit").unwrap_or(10).clamp(1, 20) as usize;
    let mut out = String::new();
    let mut n = 0;
    for m in re(&ITEM, r"(?s)<item>(.*?)</item>").captures_iter(&xml).take(limit) {
        let item = &m[1];
        let (title, source, date, link) = (tag(item, "title"), tag(item, "source"), tag(item, "pubDate"), tag(item, "link"));
        if title.is_empty() {
            continue;
        }
        n += 1;
        let src = if source.is_empty() { String::new() } else { format!(" — {source}") };
        out += &format!("{n}. {title}{src} ({date})\n   {link}\n");
    }
    if n == 0 {
        return Ok(Output { text: format!("Tidak ada berita untuk \"{q}\"."), summary: "tidak ada berita".into(), ok: true });
    }
    let head = if q.is_empty() { "Berita utama Google News".to_string() } else { format!("Google News: {q}") };
    let text = format!("{head}\n{out}\nLinks go through Google News. To read an article, search its title or open the source site with curl.");
    Ok(Output { text: cut(&text, max).0, summary: format!("{n} berita"), ok: true })
}

/// Alamat Crossref (`.../works`), DataCite (`.../dois`), dan OpenAlex (`.../works`). Khusus uji: `LLMY_REGISTRI_UJI`
/// mengarahkan ketiganya ke server tiruan (`<base>/crossref/works`, `<base>/datacite/dois`, `<base>/openalex/works`).
/// doi.org/ra (agensi pendaftar) dan doi.org (content negotiation CSL); `LLMY_REGISTRI_UJI` untuk server tiruan.
fn doi_org() -> (String, String) {
    match crate::provider::env("LLMY_REGISTRI_UJI") {
        Some(b) => (format!("{b}/ra"), format!("{b}/doiorg")),
        None => ("https://doi.org/ra".into(), "https://doi.org".into()),
    }
}

/// Agensi pendaftar DOI menurut doi.org/ra. Ok(None) = DOI tidak ada ("DOI does not exist"/"Invalid DOI").
fn doi_ra(d: &str, cancel: &Cancel) -> Result<Option<String>, String> {
    let (ra, _) = doi_org();
    let v = get_json(&format!("{ra}/{}", doi_path(d)), &[], cancel)?;
    let x = &v[0];
    if let Some(r) = x["RA"].as_str() {
        return Ok(Some(r.to_string()));
    }
    match x["status"].as_str() {
        Some("DOI does not exist" | "Invalid DOI") => Ok(None),
        s => Err(format!("doi.org/ra: {}", s.unwrap_or("balasan tidak dikenal"))),
    }
}

/// Metadata CSL lewat content negotiation doi.org untuk agensi selain Crossref/DataCite (mEDRA, JaLC, KISTI, Airiti, ...).
/// Pengalihan diikuti manual dengan header `Accept` saja (bukan rahasia; `fetch` sendiri tidak membawa header ke host lain).
/// Agensi tanpa content negotiation (404/406/415) -> terdaftar tanpa judul (judul tidak dinilai).
fn csl_meta(d: &str, cancel: &Cancel) -> Result<Meta, String> {
    let (_, org) = doi_org();
    let accept = [("Accept", "application/vnd.citationstyles.csl+json".to_string())];
    let mut url = format!("{org}/{}", doi_path(d));
    for _ in 0..5 {
        match fetch("GET", &url, &accept, "", false, cancel) {
            Ok(r) => {
                let v: Value = serde_json::from_str(&r.body).map_err(|e| format!("CSL bukan JSON: {e}"))?;
                let title = v["title"].as_str().map(String::from).or_else(|| v["title"][0].as_str().map(String::from)).unwrap_or_default();
                let year = ["issued", "published-print", "published-online", "created"].iter().find_map(|k| year_of(&v[*k]["date-parts"][0][0]));
                let family = j(&v["author"][0]["family"]);
                return Ok(Meta { title, year, family });
            }
            Err(e) if e.starts_with("HTTP 3") && e.contains("dialihkan ke ") => {
                let loc = e.split("dialihkan ke ").nth(1).unwrap_or("").trim().to_string();
                url = if loc.starts_with("http") { loc } else { format!("{}{loc}", split_url(&url)?.base) };
            }
            Err(e) if ["HTTP 404", "HTTP 406", "HTTP 415"].iter().any(|c| e.starts_with(c)) => return Ok(Meta { title: String::new(), year: None, family: String::new() }),
            Err(e) => return Err(e),
        }
    }
    Err("CSL: terlalu banyak pengalihan".into())
}

fn registries() -> (String, String, String) {
    match crate::provider::env("LLMY_REGISTRI_UJI") {
        Some(b) => (format!("{b}/crossref/works"), format!("{b}/datacite/dois"), format!("{b}/openalex/works")),
        None => ("https://api.crossref.org/works".into(), format!("{DATACITE}/dois"), "https://api.openalex.org/works".into()),
    }
}

/// Judul terdaftar sebuah DOI: Crossref dulu, lalu DataCite (arXiv dan data penelitian ada di DataCite).
/// Ok(None) = tidak terdaftar di keduanya; Err = tidak bisa diperiksa (jaringan, server).
pub fn doi_title(d: &str, cancel: &Cancel) -> Result<Option<String>, String> {
    Ok(doi_meta(d, cancel)?.map(|m| m.title))
}

/// Data terdaftar sebuah DOI untuk gerbang sumber.
#[derive(Clone, Debug, PartialEq)]
pub struct Meta {
    pub title: String,
    pub year: Option<u32>,
    /// Nama keluarga penulis pertama (kosong bila tidak ada).
    pub family: String,
}

fn year_of(v: &Value) -> Option<u32> {
    v.as_u64().map(|y| y as u32).or_else(|| v.as_str()?.trim().get(..4)?.parse().ok()).filter(|y| (1000..=3000).contains(y))
}

pub fn doi_meta(d: &str, cancel: &Cancel) -> Result<Option<Meta>, String> {
    let (cr, dc, _) = registries();
    match get_json(&format!("{cr}/{}", doi_path(d)), &[], cancel) {
        Ok(v) => {
            let m = &v["message"];
            let year = ["issued", "published", "published-print", "published-online"].iter().find_map(|k| year_of(&m[*k]["date-parts"][0][0]));
            let a = &m["author"][0];
            // Penulis lembaga (`name` tanpa `family`, mis. "USDOE Laboratory ... Program"): nama tidak dinilai.
            let family = j(&a["family"]);
            return Ok(Some(Meta { title: j(&m["title"][0]), year, family }));
        }
        Err(e) if !e.starts_with("HTTP 404") => return Err(e),
        Err(_) => {}
    }
    match get_json(&format!("{dc}/{}", doi_path(d)), &[], cancel) {
        Ok(v) => {
            let a = &v["data"]["attributes"];
            let c = &a["creators"][0];
            let family = if c["nameType"].as_str() == Some("Organizational") {
                String::new()
            } else if c["familyName"].is_string() {
                // Zenodo sering mengisi familyName dengan nama lengkap ("Divyanshu Sharma"): dicocokkan per kata (`sumber::verdict`).
                j(&c["familyName"])
            } else {
                // "Asai, Akari" -> Asai; nama lembaga dibiarkan utuh.
                j(&c["name"]).split(',').next().unwrap_or("").trim().to_string()
            };
            Ok(Some(Meta { title: j(&a["titles"][0]["title"]), year: year_of(&a["publicationYear"]), family }))
        }
        // Tidak ada di Crossref maupun DataCite: tanya doi.org/ra (penilai v2 R1; sensus A0: 8 DOI mEDRA/Airiti/ISTIC sah dinilai
        // tidak terdaftar). Agensi lain -> metadata CSL; tidak ada di mana pun -> Ok(None).
        Err(e) if e.starts_with("HTTP 404") => match doi_ra(d, cancel)? {
            None => Ok(None),
            Some(ra) if ra == "Crossref" || ra == "DataCite" => Err(format!("terdaftar di {ra} menurut doi.org/ra, tetapi API {ra} membalas 404")),
            Some(_) => csl_meta(d, cancel).map(Some),
        },
        Err(e) => Err(e),
    }
}

/// Pencarian rujukan sebelum model menulis (`pracari`): karya ber-DOI di OpenAlex, satu rujukan per butir.
/// Mengembalikan (jumlah, daftar).
pub fn openalex_refs(search: &str, n: u64, cancel: &Cancel) -> Result<(usize, String), String> {
    let (_, _, oa) = registries();
    let url = format!("{oa}?search={}&per-page={n}&filter=has_doi:true", enc(search));
    let v = openalex_get(&url, cancel)?;
    let items = v["results"].as_array().cloned().unwrap_or_default();
    let mut out = String::new();
    let mut k = 0;
    for w in &items {
        let doi = j(&w["doi"]);
        if doi.is_empty() {
            continue;
        }
        k += 1;
        let names: Vec<String> = w["authorships"].as_array().map(|x| x.iter().map(|a| j(&a["author"]["display_name"])).collect()).unwrap_or_default();
        let authors = match names.len() {
            0 => String::new(),
            1..=3 => names.join(", "),
            _ => format!("{} et al.", names[..3].join(", ")),
        };
        out += &format!("{k}. {authors} ({}). {}.", j(&w["publication_year"]), one_line(&j(&w["title"])));
        let venue = j(&w["primary_location"]["source"]["display_name"]);
        if !venue.is_empty() {
            out += &format!(" {venue}.");
        }
        out += &format!(" {doi}\n");
        let abs = abstract_of(&w["abstract_inverted_index"]);
        if !abs.is_empty() {
            out += &format!("   Abstract: {}\n", one_line(&abs).chars().take(240).collect::<String>());
        }
    }
    Ok((k, out))
}

/// Saran untuk pengguna saat kuota OpenAlex habis (bagian akhir hasil tool).
pub const OA_KEY_HINT: &str = "\n(OpenAlex: a free OPENALEX_API_KEY from openalex.org gives llmy its own quota; set it with llmy setup.)\n";

/// Pencarian karya di Crossref (tanpa kunci): cadangan bila kuota OpenAlex habis. Format sama dengan `openalex_refs`.
pub fn crossref_refs(search: &str, n: u64, from: Option<u64>, to: Option<u64>, cancel: &Cancel) -> Result<(usize, String), String> {
    let (cr, _, _) = registries();
    let mut f = vec!["type:journal-article".to_string(), "type:proceedings-article".into(), "type:posted-content".into(), "type:book-chapter".into()];
    if let Some(y) = from {
        f.push(format!("from-pub-date:{y}"));
    }
    if let Some(y) = to {
        f.push(format!("until-pub-date:{y}-12-31"));
    }
    let url = format!(
        "{cr}?query.bibliographic={}&rows={n}&filter={}&select=DOI,title,author,issued,container-title,abstract",
        enc(search),
        enc(&f.join(","))
    );
    let v = get_json_patient(&url, &[], cancel)?;
    let items = v["message"]["items"].as_array().cloned().unwrap_or_default();
    let (mut out, mut k) = (String::new(), 0);
    for w in &items {
        let doi = j(&w["DOI"]);
        let title = one_line(&j(&w["title"][0]));
        if doi.is_empty() || title.is_empty() {
            continue;
        }
        k += 1;
        let names: Vec<String> = w["author"]
            .as_array()
            .map(|x| x.iter().map(|a| if a["family"].is_string() { format!("{} {}", j(&a["given"]), j(&a["family"])).trim().to_string() } else { j(&a["name"]) }).collect())
            .unwrap_or_default();
        let authors = match names.len() {
            0 => String::new(),
            1..=3 => names.join(", "),
            _ => format!("{} et al.", names[..3].join(", ")),
        };
        let year = year_of(&w["issued"]["date-parts"][0][0]).map(|y| y.to_string()).unwrap_or_default();
        out += &format!("{k}. {authors} ({year}). {title}.");
        let venue = one_line(&j(&w["container-title"][0]));
        if !venue.is_empty() {
            out += &format!(" {venue}.");
        }
        out += &format!(" https://doi.org/{}\n", doi.to_lowercase());
        let abs = strip_tags(&j(&w["abstract"]));
        if !abs.trim().is_empty() {
            out += &format!("   Abstract: {}\n", one_line(&abs).chars().take(240).collect::<String>());
        }
    }
    Ok((k, out))
}

/// Abstrak Crossref berupa JATS (`<jats:p>`): tag dibuang.
fn strip_tags(s: &str) -> String {
    let (mut out, mut tag) = (String::new(), false);
    for c in s.chars() {
        match c {
            '<' => tag = true,
            '>' if tag => {
                tag = false;
                out.push(' ');
            }
            c if !tag => out.push(c),
            _ => {}
        }
    }
    out
}

/// BibTeX resmi untuk DOI: Crossref (`/transform/application/x-bibtex`), lalu DataCite (`Accept: application/x-bibtex`).
/// Entri mentah (kunci dirapikan oleh agent saat menulis file); DOI yang tidak terdaftar dicatat dengan kalimat
/// `sumber::UNREGISTERED`, supaya tidak dihitung bersumber.
/// Entri BibTeX resmi sebuah DOI: Crossref (`transform`), lalu DataCite. Ok(None) = tidak terdaftar di keduanya.
pub(crate) fn doi_bib(d: &str, cancel: &Cancel) -> Result<Option<String>, String> {
    let (cr, dc, _) = registries();
    let r = match get_text(&format!("{cr}/{}/transform/application/x-bibtex", doi_path(d)), &[], cancel) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.starts_with("HTTP 404") => match get_text(&format!("{dc}/{}", doi_path(d)), &[("Accept", "application/x-bibtex".into())], cancel) {
            Ok(t) => Ok(Some(t)),
            Err(e) if e.starts_with("HTTP 404") => Ok(None),
            Err(e) => Err(e),
        },
        Err(e) => Err(e),
    };
    match r? {
        Some(t) if t.trim_start().starts_with('@') => Ok(Some(t.trim().to_string())),
        Some(_) => Err("balasan registry bukan BibTeX".into()),
        None => Ok(None),
    }
}

/// Id OpenAlex dari `W123`, `https://openalex.org/W123`, atau `openalex.org/works/W123`.
fn openalex_id(s: &str) -> Option<String> {
    let id = s.trim().trim_end_matches('/').rsplit('/').next()?.to_uppercase();
    (id.len() > 1 && id.starts_with('W') && id[1..].chars().all(|c| c.is_ascii_digit())).then_some(id)
}

/// Entri untuk satu karya ber-DOI dari OpenAlex/Scopus: entri resmi Crossref/DataCite bila ada, selain itu `own`
/// (dibuat llmy dari rekaman registry itu).
fn prefer_doi(doi: &str, own: Option<String>, cancel: &Cancel) -> Option<String> {
    let doi = crate::bib::bare_doi(doi);
    if !doi.is_empty() && let Ok(Some(t)) = doi_bib(&doi, cancel) {
        return Some(t);
    }
    own
}

/// Satu karya OpenAlex (`W...` atau `doi:10...`). Ok(None) = tidak ada.
pub fn openalex_work(id: &str, cancel: &Cancel) -> Result<Option<Value>, String> {
    let (_, _, oa) = registries();
    match openalex_get(&format!("{oa}/{id}"), cancel) {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.starts_with("HTTP 404") => Ok(None),
        Err(e) => Err(e),
    }
}

/// Kandidat OpenAlex untuk sebuah judul (maks. 3): (id, judul, doi).
pub fn openalex_titles(title: &str, cancel: &Cancel) -> Result<Vec<(String, String, String)>, String> {
    let (_, _, oa) = registries();
    let v = openalex_get(&format!("{oa}?search={}&per-page=3", enc(title)), cancel)?;
    Ok(v["results"].as_array().into_iter().flatten().map(|w| (j(&w["id"]), j(&w["title"]), j(&w["doi"]))).collect())
}

/// Kandidat Scopus untuk kueri Scopus (mis. `TITLE("...")` atau `EID(2-s2.0-...)`): (judul, eid, doi). Err bila kunci tidak ada.
pub fn scopus_find(query: &str, cancel: &Cancel) -> Result<Vec<(String, String, String)>, String> {
    let h = [("X-ELS-APIKey", key("scopus")?), ("Accept", "application/json".into())];
    let v = get_json(&format!("{}?query={}&count=3", index_base("scopus"), enc(query)), &h, cancel)?;
    Ok(v["search-results"]["entry"].as_array().into_iter().flatten().filter(|e| e["error"].is_null())
        .map(|e| (j(&e["dc:title"]), j(&e["eid"]), j(&e["prism:doi"]))).collect())
}

/// Pesan bila kunci Scopus belum ada; `Agent` mengenalinya untuk menawarkan pengisian kunci.
pub const SCOPUS_NO_KEY: &str = "SCOPUS_API_KEY belum diisi";

fn bibtex(a: &Value, max: usize, cancel: &Cancel) -> Result<Output, String> {
    let list = |k: &str| -> Vec<String> { a[k].as_array().map(|x| x.iter().map(j).filter(|s| !s.trim().is_empty()).collect()).unwrap_or_default() };
    let (dois, works, eids) = (list("dois"), list("openalex"), list("scopus"));
    let total = dois.len() + works.len() + eids.len();
    if total == 0 {
        return Err("give dois, openalex ids, or scopus EIDs of the works to add".into());
    }
    let (mut out, mut notes, mut ok, mut failed) = (String::new(), String::new(), 0, 0);
    let add = |t: String, out: &mut String| {
        *out += &t;
        *out += "\n\n";
    };
    for d in &dois {
        match doi_bib(d, cancel) {
            Ok(Some(t)) => {
                add(t, &mut out);
                ok += 1;
            }
            Ok(None) => notes += &format!("DOI {d} {}: kemungkinan besar karangan; tidak ditambahkan.\n", crate::sumber::UNREGISTERED),
            Err(e) => {
                failed += 1;
                notes += &format!("Gagal mengambil BibTeX {d}: {}\n", e.chars().take(120).collect::<String>());
            }
        }
    }
    let (_, _, oa) = registries();
    for w in &works {
        let Some(id) = openalex_id(w) else {
            failed += 1;
            notes += &format!("Gagal: {w} bukan id OpenAlex (W diikuti angka).\n");
            continue;
        };
        match openalex_get(&format!("{oa}/{id}"), cancel) {
            Ok(v) => match prefer_doi(&j(&v["doi"]), crate::bib::from_openalex(&v), cancel) {
                Some(t) => {
                    add(t, &mut out);
                    ok += 1;
                }
                None => {
                    failed += 1;
                    notes += &format!("Gagal: rekaman OpenAlex {id} tanpa judul.\n");
                }
            },
            Err(e) if e.starts_with("HTTP 404") => notes += &format!("OpenAlex {id} tidak ada; tidak ditambahkan.\n"),
            Err(e) => {
                failed += 1;
                let hint = if e.starts_with("HTTP 429") && secret("OPENALEX_API_KEY").is_none() { OA_KEY_HINT.trim() } else { "" };
                notes += &format!("Gagal mengambil OpenAlex {id}: {} {hint}\n", e.chars().take(120).collect::<String>());
            }
        }
    }
    if !eids.is_empty() {
        match key("scopus") {
            Err(_) => {
                failed += eids.len();
                notes += &format!("Gagal: {SCOPUS_NO_KEY}; Scopus EID tidak bisa diambil. Pakai DOI-nya bila ada.\n");
            }
            Ok(k) => {
                let h = [("X-ELS-APIKey", k), ("Accept", "application/json".into())];
                for e in &eids {
                    let url = format!("{}?query={}&count=1", index_base("scopus"), enc(&format!("EID({})", e.trim())));
                    let rec = get_json(&url, &h, cancel).map(|v| v["search-results"]["entry"][0].clone());
                    match rec {
                        Ok(r) if r["error"].is_null() && !r.is_null() => match prefer_doi(&j(&r["prism:doi"]), crate::bib::from_scopus(&r), cancel) {
                            Some(t) => {
                                add(t, &mut out);
                                ok += 1;
                            }
                            None => {
                                failed += 1;
                                notes += &format!("Gagal: rekaman Scopus {e} tanpa judul.\n");
                            }
                        },
                        Ok(_) => notes += &format!("Scopus EID {e} tidak ada; tidak ditambahkan.\n"),
                        Err(x) => {
                            failed += 1;
                            notes += &format!("Gagal mengambil Scopus {e}: {}\n", x.chars().take(120).collect::<String>());
                        }
                    }
                }
            }
        }
    }
    if ok == 0 && failed == total {
        return Err(notes.trim_end().to_string());
    }
    Ok(done(out + &notes, format!("{ok}/{total} entri"), max))
}

fn spider(a: &Value, max: usize, cancel: &Cancel) -> Result<Output, String> {
    static HREF: OnceLock<Regex> = OnceLock::new();
    // Bentuk baku agar `https://x` dan `https://X/` tidak dikunjungi dua kali.
    let norm = |u: &Url| format!("{}://{}{}", if u.tls { "https" } else { "http" }, u.host, u.path);
    let first = split_url(&j(&a["url"]))?;
    let (start, host) = (norm(&first), first.host.clone());
    let depth = a["depth"].as_u64().unwrap_or(1);
    let limit = a["limit"].as_u64().unwrap_or(5) as usize;
    // Dengan find/part, teks halaman dibiarkan utuh (sampai 200 KB) lalu dipilih atau dibagi di `focus`.
    let whole = !a["find"].is_null() || !a["part"].is_null();
    let key = format!("spider {} {depth} {limit}", j(&a["url"]));
    if whole && let Some(text) = cache_get(&key) {
        return Ok(focus(&text, a, "dari cache".into(), max));
    }
    let per = if whole { 200_000 } else { (max / limit).max(500) };
    let skip = [".png", ".jpg", ".jpeg", ".gif", ".svg", ".webp", ".ico", ".pdf", ".zip", ".gz", ".css", ".js", ".mp4", ".mp3", ".woff", ".woff2"];
    let (mut queue, mut seen) = (VecDeque::from([(start.clone(), 0u64)]), HashSet::from([start.clone()]));
    let (mut out, mut pages, mut fails) = (String::new(), 0, 0);
    while let Some((url, d)) = queue.pop_front() {
        if pages >= limit || cancel.is_set() {
            break;
        }
        pages += 1;
        match fetch("GET", &url, &[], "", true, cancel) {
            Ok(r) => {
                let text = if looks_html(&r.body) { html_text(&r.body) } else { r.body.clone() };
                out += &format!("\n=== {url}\n{}\n", cut(text.trim(), per).0);
                if d < depth {
                    let base = split_url(&r.url)?;
                    for c in re(&HREF, r#"(?i)<a\b[^>]*?\bhref\s*=\s*["']([^"'#]+)"#).captures_iter(&r.body) {
                        let href = entities(&c[1]);
                        if href.starts_with("mailto:") || href.starts_with("javascript:") || href.starts_with("tel:") {
                            continue;
                        }
                        let next = join(&base, &href);
                        let Ok(n) = split_url(&next) else { continue };
                        let next = norm(&n);
                        let lower = n.path.split('?').next().unwrap_or("").to_ascii_lowercase();
                        if n.host == host && !skip.iter().any(|e| lower.ends_with(e)) && seen.insert(next.clone()) {
                            queue.push_back((next, d + 1));
                        }
                    }
                }
            }
            Err(e) => {
                fails += 1;
                out += &format!("\n=== {url}\nError: {e}\n");
            }
        }
    }
    if pages == fails {
        return Err(out.trim().to_string());
    }
    let more = queue.len();
    if more > 0 {
        out += &format!("\n({more} tautan lain belum dikunjungi)\n");
    }
    let summary = format!("{pages} halaman{}", if fails > 0 { format!(", {fails} gagal") } else { String::new() });
    if whole {
        cache_put(&key, &out);
        return Ok(focus(&out, a, summary, max));
    }
    Ok(done(out, summary, max))
}

fn tavily(a: &Value, max: usize, cancel: &Cancel) -> Result<Output, String> {
    let h = [("Authorization", format!("Bearer {}", key("tavily")?))];
    let mut body = json!({"query": a["query"], "topic": a["topic"], "max_results": a["max_results"], "include_answer": true});
    if !a["days"].is_null() {
        body["days"] = a["days"].clone();
    }
    let v = post_json("https://api.tavily.com/search", &h, &body, cancel)?;
    let mut out = String::new();
    if let Some(ans) = v["answer"].as_str() {
        out += &format!("Jawaban: {ans}\n");
    }
    let items = v["results"].as_array().cloned().unwrap_or_default();
    for r in &items {
        out += &format!("\n- {}\n  {}\n  {}\n", j(&r["title"]), j(&r["url"]), j(&r["content"]).trim());
    }
    Ok(done(out, format!("{} sumber", items.len()), max))
}

fn exa(a: &Value, max: usize, cancel: &Cancel) -> Result<Output, String> {
    let h = [("x-api-key", key("exa")?)];
    let mut body = json!({"query": a["query"], "numResults": a["num_results"], "contents": {"text": {"maxCharacters": 1500}}});
    if !a["category"].is_null() {
        body["category"] = a["category"].clone();
    }
    let v = post_json("https://api.exa.ai/search", &h, &body, cancel)?;
    let items = v["results"].as_array().cloned().unwrap_or_default();
    let mut out = String::new();
    for r in &items {
        out += &format!("\n- {}\n  {} {}\n  {}\n", j(&r["title"]), j(&r["url"]), j(&r["publishedDate"]), j(&r["text"]).trim());
    }
    Ok(done(out, format!("{} hasil", items.len()), max))
}

fn linkup(a: &Value, max: usize, cancel: &Cancel) -> Result<Output, String> {
    let h = [("Authorization", format!("Bearer {}", key("linkup")?))];
    let body = json!({"q": a["query"], "depth": a["depth"], "outputType": "searchResults"});
    let v = post_json("https://api.linkup.so/v1/search", &h, &body, cancel)?;
    let items = v["results"].as_array().cloned().unwrap_or_default();
    let mut out = String::new();
    for r in &items {
        out += &format!("\n- {}\n  {}\n  {}\n", j(&r["name"]), j(&r["url"]), j(&r["content"]).trim());
    }
    Ok(done(out, format!("{} hasil", items.len()), max))
}

fn firecrawl(a: &Value, max: usize, cancel: &Cancel) -> Result<Output, String> {
    let h = [("Authorization", format!("Bearer {}", key("firecrawl")?))];
    let page = |d: &Value| format!("=== {}\n{}\n", j(&d["metadata"]["sourceURL"]), j(&d["markdown"]).trim());
    if a["action"] == "scrape" {
        let v = post_json("https://api.firecrawl.dev/v1/scrape", &h, &json!({"url": a["url"], "formats": ["markdown"], "onlyMainContent": true}), cancel)?;
        let md = j(&v["data"]["markdown"]);
        return Ok(focus(&page(&v["data"]), a, kb(md.len()), max));
    }
    let v = post_json("https://api.firecrawl.dev/v1/crawl", &h, &json!({"url": a["url"], "limit": a["limit"], "scrapeOptions": {"formats": ["markdown"], "onlyMainContent": true}}), cancel)?;
    let id = v["id"].as_str().ok_or(format!("firecrawl tidak memberi id: {v}"))?.to_string();
    if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err("id crawl tidak valid".into());
    }
    let start = Instant::now();
    loop {
        for _ in 0..20 {
            if cancel.is_set() {
                return Err("dibatalkan".into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let s = get_json(&format!("https://api.firecrawl.dev/v1/crawl/{id}"), &h, cancel)?;
        let status = j(&s["status"]);
        if status == "completed" || start.elapsed() > Duration::from_secs(180) {
            let data = s["data"].as_array().cloned().unwrap_or_default();
            let mut out: String = data.iter().map(page).collect();
            if status != "completed" {
                out = format!("(crawl belum selesai setelah 3 menit; status {status}; id {id})\n{out}");
            }
            return Ok(done(out, format!("{} halaman", data.len()), max));
        }
        if status == "failed" || status == "cancelled" {
            return Err(format!("crawl {status}"));
        }
    }
}

fn scopus(a: &Value, max: usize, cancel: &Cancel) -> Result<Output, String> {
    let h = [("X-ELS-APIKey", key("scopus")?), ("Accept", "application/json".into())];
    let url = format!("{}?query={}&count={}", index_base("scopus"), enc(&j(&a["query"])), a["limit"].as_u64().unwrap_or(10));
    let v = get_json(&url, &h, cancel)?;
    let r = &v["search-results"];
    let items: Vec<Value> = r["entry"].as_array().cloned().unwrap_or_default().into_iter().filter(|e| e["error"].is_null()).collect();
    let mut out = format!("{} hasil total\n", j(&r["opensearch:totalResults"]));
    for e in &items {
        out += &format!("\n- {}\n  {} · {} ({})\n  DOI: {} · sitasi: {} · EID: {}\n", j(&e["dc:title"]), j(&e["dc:creator"]), j(&e["prism:publicationName"]),
            j(&e["prism:coverDate"]), j(&e["prism:doi"]), j(&e["citedby-count"]), j(&e["eid"]));
    }
    Ok(done(out, format!("{} hasil", items.len()), max))
}

/// Alamat API indeks; `LLMY_REGISTRI_UJI` mengarahkan ke server uji (`<base>/scopus`, `<base>/wos`).
fn index_base(name: &str) -> String {
    match (crate::provider::env("LLMY_REGISTRI_UJI"), name) {
        (Some(b), n) => format!("{b}/{n}"),
        (None, "scopus") => "https://api.elsevier.com/content/search/scopus".into(),
        (None, _) => "https://api.clarivate.com/apis/wos-starter/v1/documents".into(),
    }
}

fn wos_get(q: &str, limit: u64, cancel: &Cancel) -> Result<Value, String> {
    let h = [("X-ApiKey", key("wos")?), ("Accept", "application/json".into())];
    get_json(&format!("{}?db=WOS&q={}&limit={limit}", index_base("wos"), enc(q)), &h, cancel)
}

fn wos(a: &Value, max: usize, cancel: &Cancel) -> Result<Output, String> {
    // Tanpa hasil, WoS Starter bisa membalas 404 ("no record found").
    let v = match wos_get(&j(&a["query"]), a["limit"].as_u64().unwrap_or(10), cancel) {
        Err(e) if e.starts_with("HTTP 404") => json!({"metadata": {"total": 0}, "hits": []}),
        r => r?,
    };
    let hits = v["hits"].as_array().cloned().unwrap_or_default();
    let mut out = format!("{} hasil total\n", j(&v["metadata"]["total"]));
    for h in &hits {
        out += &format!("\n- {}\n  {} ({})\n  DOI: {} · {}\n", j(&h["title"]), j(&h["source"]["sourceTitle"]), j(&h["source"]["publishYear"]),
            j(&h["identifiers"]["doi"]), j(&h["uid"]));
    }
    Ok(done(out, format!("{} hasil", hits.len()), max))
}

/// Apakah DOI ini terindeks? `name`: "scopus" atau "wos". Err bila kunci tidak ada atau API gagal.
pub fn indexed(name: &str, doi: &str, cancel: &Cancel) -> Result<bool, String> {
    if name == "wos" {
        return match wos_get(&format!("DO={doi}"), 1, cancel) {
            Ok(v) => Ok(v["metadata"]["total"].as_u64().unwrap_or(0) > 0),
            Err(e) if e.starts_with("HTTP 404") => Ok(false),
            Err(e) => Err(e),
        };
    }
    let h = [("X-ELS-APIKey", key("scopus")?), ("Accept", "application/json".into())];
    let q = format!("DOI(\"{doi}\")");
    let v = get_json(&format!("{}?query={}&count=1", index_base("scopus"), enc(&q)), &h, cancel)?;
    let n = &v["search-results"]["opensearch:totalResults"];
    Ok(n.as_str().and_then(|s| s.parse::<u64>().ok()).or(n.as_u64()).unwrap_or(0) > 0)
}

fn brightdata(a: &Value, max: usize, cancel: &Cancel) -> Result<Output, String> {
    let h = [("Authorization", format!("Bearer {}", key("brightdata")?))];
    let zone = secret("BRIGHTDATA_ZONE").ok_or("BRIGHTDATA_ZONE belum diset (env atau llmy setup)")?;
    let body = json!({"zone": zone, "url": a["url"], "format": "raw"});
    let r = fetch("POST", "https://api.brightdata.com/request", &h, &body.to_string(), false, cancel)?;
    let text = if looks_html(&r.body) { html_text(&r.body) } else { r.body.clone() };
    Ok(focus(&text, a, kb(r.body.len()), max))
}

// ---- essence: tanpa jaringan ----

const STOP: &str = "yang dan di ke dari untuk dengan pada ini itu dalam adalah atau juga tidak akan oleh sebagai karena bisa dapat ada lebih sudah telah saat secara kami kita mereka anda saya para serta bagi agar namun hanya maka jika tersebut antara setelah sangat banyak the and for with that this from are was were have has had not but you your they their them our its can will would should could about into than then there what which when where who how also more most such only other some any each been being over under after before between through these those very just out all may use used using does did one two new";

pub fn essence(text: &str) -> Output {
    static URL: OnceLock<Regex> = OnceLock::new();
    static MAIL: OnceLock<Regex> = OnceLock::new();
    static DOI: OnceLock<Regex> = OnceLock::new();
    let uniq = |it: Vec<String>| {
        let mut seen = HashSet::new();
        it.into_iter().filter(|x| seen.insert(x.clone())).collect::<Vec<_>>()
    };
    let urls = uniq(re(&URL, r#"https?://[^\s<>"'\)\]]+"#).find_iter(text).map(|m| m.as_str().trim_end_matches(['.', ',', ';']).to_string()).collect());
    let mails = uniq(re(&MAIL, r"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}").find_iter(text).map(|m| m.as_str().to_string()).collect());
    let dois = uniq(re(&DOI, r#"\b10\.\d{4,9}/[^\s"<>]+"#).find_iter(text).map(|m| m.as_str().trim_end_matches(['.', ',', ';', ')']).to_string()).collect());
    let stop: HashSet<&str> = STOP.split_whitespace().collect();
    let mut freq: HashMap<String, usize> = HashMap::new();
    let clean = re(&URL, r#"https?://[^\s<>"'\)\]]+"#).replace_all(text, " ");
    let clean = re(&DOI, r#"\b10\.\d{4,9}/[^\s"<>]+"#).replace_all(&clean, " ");
    for w in clean.split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_')) {
        let w = w.trim_matches(['-', '_']).to_lowercase();
        if w.chars().count() < 4 || !w.chars().next().is_some_and(char::is_alphabetic) || mails.iter().any(|m| m.to_lowercase().contains(&w)) {
            continue;
        }
        if !stop.contains(w.as_str()) {
            *freq.entry(w).or_default() += 1;
        }
    }
    let mut top: Vec<(String, usize)> = freq.into_iter().collect();
    top.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    top.truncate(20);
    let words = text.split_whitespace().count();
    let mut out = format!("{words} kata, {} karakter\n", text.chars().count());
    for (label, v) in [("URL", &urls), ("Email", &mails), ("DOI", &dois)] {
        if !v.is_empty() {
            out += &format!("\n{label} ({}):\n- {}\n", v.len(), v.join("\n- "));
        }
    }
    if !top.is_empty() {
        out += &format!("\nKata kunci: {}\n", top.iter().map(|(w, n)| format!("{w} ({n})")).collect::<Vec<_>>().join(", "));
    }
    let summary = format!("{} URL, {} email, {} DOI, {} kata kunci", urls.len(), mails.len(), dois.len(), top.len());
    Output { text: out, summary, ok: true }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_dipecah_dan_digabung() {
        let u = split_url("https://Example.com/a/b?x=1#frag").unwrap();
        assert_eq!((u.base.as_str(), u.path.as_str(), u.host.as_str()), ("https://Example.com", "/a/b?x=1", "example.com"));
        assert_eq!(split_url("http://h").unwrap().path, "/");
        assert_eq!(split_url("http://h?q=1").unwrap().path, "/?q=1");
        assert!(split_url("ftp://h").is_err() && split_url("https://user@h/").is_err() && split_url("h.com").is_err());
        assert_eq!(join(&u, "c"), "https://Example.com/a/c");
        assert_eq!(join(&u, "/d"), "https://Example.com/d");
        assert_eq!(join(&u, "//cdn.x/y"), "https://cdn.x/y");
        assert_eq!(join(&u, "http://z/"), "http://z/");
        assert_eq!(join(&u, "?p=2"), "https://Example.com/a/b?p=2");
    }

    #[test]
    fn html_jadi_teks() {
        let h = "<html><head><title>Judul &amp; Sub</title><style>x{}</style></head><body><script>alert(1)</script>\
                 <h1>Halo</h1><p>satu&nbsp;dua <b>tiga</b></p><!-- rahasia --><div>&#65;&#x42;</div></body></html>";
        let t = html_text(h);
        assert!(t.starts_with("# Judul & Sub\n"), "{t}");
        assert!(t.contains("Halo") && t.contains("satu dua tiga") && t.contains("AB"), "{t}");
        assert!(!t.contains("alert") && !t.contains("rahasia") && !t.contains('<') && !t.contains("x{}"), "{t}");
    }

    fn halaman_panjang() -> String {
        let mut h = String::from("<html><head><title>Dok</title></head><body><nav><a href=/>Beranda</a> <a href=/x>Menu satu</a></nav><div class=samping>Iklan samping</div><main>");
        for i in 1..=40 {
            h += &format!("<h2>Bab {i}</h2><p>Paragraf pengisi nomor {i} tentang hal umum yang panjang sekali, diulang agar halaman besar. {}</p>", "isi ".repeat(60));
        }
        h += "<h2>Instalasi</h2><p>Pasang dengan perintah cargo install llmy-zeta lalu jalankan.</p>";
        h += "</main><footer>Hak cipta 2026</footer></body></html>";
        h
    }

    #[test]
    fn html_kode_pre_tetap_berindentasi() {
        let h = "<p>Contoh   ini:</p><pre class=\"x\"><code>def f(x):\n    if x &lt; 1:\n        return 0  \n</code></pre><p>Lalu</p><pre></pre>";
        assert_eq!(html_text(h), "Contoh ini:\n\n```\ndef f(x):\n    if x < 1:\n        return 0\n```\n\nLalu\n");
    }

    #[test]
    fn html_isi_utama_dan_judul_bagian() {
        let t = html_text(&halaman_panjang());
        assert!(t.starts_with("# Dok\n") && t.contains("## Bab 1\n") && t.contains("## Instalasi"), "{}", &t[..300]);
        assert!(!t.contains("Menu satu") && !t.contains("Hak cipta") && !t.contains("Iklan samping"), "menu/footer/di luar main ikut");
        // Tanpa <main>: halaman pendek tetap utuh, nav tetap dibuang.
        let t = html_text("<body><nav>Menu</nav><p>Isi pendek</p></body>");
        assert!(t.contains("Isi pendek") && !t.contains("Menu"), "{t}");
    }

    #[test]
    fn halaman_panjang_dibagi_dan_dicari() {
        let t = html_text(&halaman_panjang());
        let max = 12_000;
        let o = focus(&t, &json!({}), "x".into(), max);
        assert!(o.text.len() < max && o.text.contains("[sections of this page]") && o.text.contains("## Instalasi")
            && o.text.contains("[part 1 of "), "{}", &o.text[o.text.len() - 200..]);
        let o = focus(&t, &json!({"find": "cara instalasi cargo install"}), "x".into(), max);
        assert!(o.text.contains("cargo install llmy-zeta") && o.text.contains("## Instalasi") && o.text.len() < page_max(max) + 400, "{}", o.text);
        assert!(o.text.find("llmy-zeta") < o.text.find("Paragraf pengisi").or(Some(usize::MAX)), "bagian paling cocok tidak masuk");
        let n: usize = o.text.split("[the full page has ").nth(1).and_then(|r| r.split(' ').next()).and_then(|x| x.parse().ok()).unwrap();
        let last = focus(&t, &json!({"part": n}), "x".into(), max);
        assert!(last.text.contains("llmy-zeta") && last.text.contains(&format!("[part {n} of {n}")), "{}", last.text);
        assert!(focus(&t, &json!({"part": 99}), "x".into(), max).text.contains(&format!("[part {n} of {n}")));
        let o = focus(&t, &json!({"find": "kuantum"}), "x".into(), max);
        assert!(o.text.starts_with("[no passage contains") && o.text.contains("[part 1 of "), "{}", &o.text[..200]);
        // Halaman pendek tanpa find: apa adanya.
        assert_eq!(focus("halo\n", &json!({}), "x".into(), max).text, "halo\n");
    }

    /// Ukur dengan halaman asli: `LLMY_HALAMAN=<folder berisi nama.html dan soal.txt (nama|find|jawaban)>
    /// cargo test ukur_halaman -- --ignored --nocapture`. Lama = 12 000 byte pertama teks halaman.
    #[test]
    #[ignore]
    fn ukur_halaman() {
        let dir = std::path::PathBuf::from(std::env::var("LLMY_HALAMAN").expect("LLMY_HALAMAN"));
        let max = 12_000;
        println!("| halaman | HTML | teks | lama: byte, jawaban | tanpa find: byte | find: byte, jawaban |");
        for l in std::fs::read_to_string(dir.join("soal.txt")).unwrap().lines() {
            let v: Vec<&str> = l.split('|').collect();
            let h = std::fs::read_to_string(dir.join(format!("{}.html", v[0]))).unwrap();
            let t = html_text(&h);
            let (old, _) = cut(&t, max);
            let plain = focus(&t, &json!({}), String::new(), max);
            let f = focus(&t, &json!({"find": v[1]}), String::new(), max);
            println!("| {} | {} | {} | {}, {} | {} | {}, {} |", v[0], h.len(), t.len(), old.len(), old.contains(v[2]), plain.text.len(), f.text.len(), f.text.contains(v[2]));
        }
    }

    #[test]
    fn wikipedia_dan_stackoverflow_tanpa_kunci() {
        // Bentuk asli API (2026-12-01), dipangkas.
        let page = json!({"batchcomplete": true, "query": {"pages": [{"pageid": 1, "ns": 0, "title": "Tokio (software)",
            "extract": "Tokio is a library.\n\n\n== History ==\nBegan in 2016.\n\n=== Later ===\nMore."}]}});
        let t = wiki_page(&page, "https://en.wikipedia.org").unwrap();
        assert!(t.starts_with("# Tokio (software)\nhttps://en.wikipedia.org/wiki/Tokio_(software)\n"), "{t}");
        assert!(t.contains("## History\nBegan") && t.contains("## Later\n"), "{t}");
        let missing = json!({"query": {"pages": [{"ns": 0, "title": "Xyz", "missing": true}]}});
        assert!(wiki_page(&missing, "https://en.wikipedia.org").unwrap_err().contains("cari dulu"));
        let search = json!({"pages": [{"id": 1, "key": "Tokio_(software)", "title": "Tokio (software)",
            "excerpt": "<span class=\"searchmatch\">Tokio</span> is a software &amp; library", "description": "Rust library"}]});
        let (t, n) = wiki_search(&search, "https://en.wikipedia.org");
        assert_eq!(n, 1);
        assert!(t.contains("- Tokio (software): Rust library\n  Tokio is a software & library\n  https://en.wikipedia.org/wiki/Tokio_(software)"), "{t}");
        assert_eq!(wiki_url("https://id.m.wikipedia.org/wiki/Universitas_Padjadjaran#Sejarah"), Some(("id".into(), "Universitas Padjadjaran".into())));
        assert_eq!(wiki_url("https://en.wikipedia.org/wiki/C%2B%2B"), Some(("en".into(), "C++".into())));
        assert_eq!(percent_decode("%E2%9C%93%"), "✓%");

        let se = json!({"items": [{"tags": ["rust", "rust-tokio"], "is_answered": true, "answer_count": 2, "accepted_answer_id": 9,
            "score": 7, "link": "https://stackoverflow.com/questions/123/x", "title": "Why does &quot;spawn&quot; fail?", "question_id": 123}],
            "has_more": true, "quota_max": 300, "quota_remaining": 12});
        let (t, n) = se_search(&se);
        assert_eq!(n, 1);
        assert!(t.contains("id 123 · skor 7 · 2 jawaban, ada jawaban diterima\n  Why does \"spawn\" fail?\n  [rust, rust-tokio]"), "{t}");
        assert!(t.contains("tersisa 12"), "{t}");
        let q = json!({"items": [{"title": "T", "link": "L", "score": 3, "tags": ["rust"], "body": "<p>How?</p><pre><code>fn main() {}\n</code></pre>"}]});
        let ans = json!({"items": [{"score": 10, "is_accepted": true, "body": "<p>Like <code>this</code>.</p>"}]});
        let t = se_question(&q, &ans).unwrap();
        assert!(t.contains("# T\nL · skor 3 · [rust]") && t.contains("fn main() {}") && t.contains("## Jawaban (skor 10, diterima)\nLike this."), "{t}");
        assert!(se_question(&json!({"items": []}), &ans).is_none());
        assert_eq!(question_id("https://stackoverflow.com/questions/58976/how-to"), Some(58976));

        let sx = json!({"answers": [], "results": [{"title": "Tokio", "url": "https://tokio.rs/", "content": "An  asynchronous\nruntime", "engine": "duckduckgo"},
            {"title": "B", "url": "https://b", "content": ""}]});
        let (t, n) = searx_results(&sx, 1);
        assert_eq!((t.as_str(), n), ("- Tokio\n  https://tokio.rs/\n  An asynchronous runtime\n", 1));
    }

    #[test]
    fn halaman_mesin_pencari_dikenali() {
        let sp = |u: &str| search_page(&split_url(u).unwrap());
        for u in ["https://www.google.com/search?q=x", "https://google.co.id/search?q=x", "https://html.duckduckgo.com/html/?q=x",
                  "https://duckduckgo.com/?q=x", "https://www.bing.com/search?q=x", "https://search.brave.com/search?q=x",
                  "https://search.yahoo.com/search?p=x", "https://www.baidu.com/s?wd=x"] {
            assert!(sp(u), "{u}");
        }
        for u in ["https://docs.rs/tokio", "https://www.google.com/maps", "https://duckduckgo.com/about", "https://github.com/search-x",
                  "https://crates.io/search?q=tokio", "https://bing.com.example.org/search"] {
            assert!(!sp(u), "{u}");
        }
    }

    #[test]
    fn wikipedia_dan_stackoverflow_argumen() {
        let p = |n: &str, a: Value| prepare(n, &a).unwrap();
        let (t, _, a) = p("wikipedia", json!({"query": "tokio", "lang": "ID"})).unwrap();
        assert_eq!((t.as_str(), a["lang"].as_str(), a["limit"].as_u64()), ("wikipedia id: cari tokio", Some("id"), Some(5)));
        let (_, _, a) = p("wikipedia", json!({"title": "https://de.wikipedia.org/wiki/Rust_(Programmiersprache)"})).unwrap();
        assert_eq!((a["lang"].as_str(), a["title"].as_str()), (Some("de"), Some("Rust (Programmiersprache)")));
        assert!(p("wikipedia", json!({"lang": "en"})).is_err());
        assert!(p("wikipedia", json!({"query": "x", "lang": "en/../x"})).is_err());
        let (t, _, a) = p("stackoverflow", json!({"query": "https://superuser.com/questions/42/x", "site": "superuser.com"})).unwrap();
        assert_eq!((t.as_str(), a["id"].as_u64()), ("stackoverflow superuser: baca pertanyaan 42", Some(42)));
        let (_, _, a) = p("stackoverflow", json!({"query": "E0382 borrow of moved value", "limit": "50", "find": "clone"})).unwrap();
        assert_eq!((a["limit"].as_u64(), a["site"].as_str(), a["find"].as_str()), (Some(20), Some("stackoverflow"), Some("clone")));
        assert!(p("stackoverflow", json!({"query": "x", "site": "a b"})).is_err());
    }

    /// Ke API asli: `cargo test web_gratis_asli -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn web_gratis_asli() {
        let c = Cancel::default();
        let call = |n: &str, a: Value| {
            let (_, _, a) = prepare(n, &a).unwrap().unwrap();
            let o = run(n, &a, 20_000, &c);
            println!("== {n} {a} -> {} ({})\n{}\n", o.ok, o.summary, o.text.chars().take(700).collect::<String>());
            assert!(o.ok, "{}", o.text);
            o.text
        };
        assert!(call("wikipedia", json!({"query": "Universitas Padjadjaran", "lang": "id", "limit": 3})).contains("id.wikipedia.org/wiki/"));
        let t = call("wikipedia", json!({"title": "Tokio (software)", "find": "who developed it"}));
        assert!(t.contains("Lerche"), "{t}");
        let t = call("stackoverflow", json!({"query": "tokio spawn future cannot be sent between threads", "limit": 3}));
        let id = t.split("id ").nth(1).and_then(|r| r.split(' ').next()).unwrap().to_string();
        assert!(call("stackoverflow", json!({"id": id})).contains("## Jawaban"));
        if let Ok(u) = std::env::var("SEARXNG_URL") {
            assert!(!u.is_empty());
            assert!(call("searxng", json!({"query": "tokio rust runtime", "limit": 3})).contains("http"));
        }
    }

    #[test]
    fn cache_halaman() {
        cache_put("curl uji://a", "isi a");
        assert_eq!(cache_get("curl uji://a").as_deref().map(String::as_str), Some("isi a"));
        cache_put("curl uji://a", "isi baru");
        assert_eq!(cache_get("curl uji://a").as_deref().map(String::as_str), Some("isi baru"));
        assert!(cache_get("curl uji://b").is_none());
    }

    #[test]
    fn header_divalidasi() {
        let h = parse_headers(&json!("Accept: text/plain\nX-A: 1")).unwrap();
        assert_eq!(h, vec![("Accept".into(), "text/plain".into()), ("X-A".into(), "1".into())]);
        assert_eq!(parse_headers(&json!({"A": "b"})).unwrap(), vec![("A".into(), "b".into())]);
        assert_eq!(parse_headers(&json!("{\"A\": \"b\"}")).unwrap(), vec![("A".into(), "b".into())]);
        assert!(parse_headers(&json!("Host: x")).is_err());
        assert!(parse_headers(&json!("tanpa titik dua")).is_err());
        assert!(parse_headers(&json!({"A\r\nB": "x"})).is_err());
    }

    #[test]
    fn github_dari_url_halaman() {
        assert_eq!(github_path("https://github.com/llm-y/agent").unwrap(), "repos/llm-y/agent");
        assert_eq!(github_path("github.com/a/b/blob/main/src/x.rs").unwrap(), "repos/a/b/contents/src/x.rs?ref=main");
        assert_eq!(github_path("/search/repositories?q=rust cli").unwrap(), "search/repositories?q=rust+cli");
        assert_eq!(github_path("https://api.github.com/users/x").unwrap(), "users/x");
        assert!(github_path("repos/../x").is_err());
    }

    #[test]
    fn doi_dirapikan() {
        assert_eq!(clean_doi("https://doi.org/10.1038/nature14539").unwrap(), "10.1038/nature14539");
        assert_eq!(clean_doi("doi: 10.1/x").unwrap(), "10.1/x");
        assert!(clean_doi("bukan doi").is_err());
    }

    #[test]
    fn kunci_wajib_untuk_tool_berkunci() {
        // Env uji tidak boleh punya kunci asli; lewati bila ada.
        if env("TAVILY_API_KEY").is_some() {
            return;
        }
        assert!(prepare("tavily", &json!({"query": "x"})).unwrap().is_err());
        assert!(!schema().iter().any(|t| t["function"]["name"] == "tavily"));
        assert!(prepare("read", &json!({})).is_none());
        let (title, lines, args) = prepare("curl", &json!({"url": "https://x.y/z", "headers": "Authorization: Bearer abcdefghijkl"})).unwrap().unwrap();
        assert_eq!(title, "curl GET https://x.y/z");
        assert_eq!(lines, vec!["Authorization: Bear...ijkl"]);
        assert_eq!(args["headers"]["Authorization"], "Bearer abcdefghijkl");
    }

    #[test]
    fn essence_mengambil_inti() {
        let o = essence("Lihat https://ll.my.id/docs, kirim ke a.b@c.id. DOI 10.1038/nature14539. agent agent agent rust rust");
        assert!(o.text.contains("https://ll.my.id/docs\n") && o.text.contains("a.b@c.id") && o.text.contains("10.1038/nature14539"), "{}", o.text);
        assert!(o.text.contains("agent (3), rust (2)") && !o.text.split("Kata kunci").nth(1).unwrap_or("").contains("nature"), "{}", o.text);
    }

    /// Server satu kali: balas `resp` dan kembalikan request yang diterima.
    fn serve(resp: String) -> (u16, std::thread::JoinHandle<String>) {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let h = std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            let mut b = [0u8; 4096];
            let n = c.read(&mut b).unwrap();
            c.write_all(resp.as_bytes()).unwrap();
            String::from_utf8_lossy(&b[..n]).into_owned()
        });
        (port, h)
    }

    #[test]
    fn pengalihan_tidak_membawa_header_ke_host_lain() {
        let c = Cancel::default();
        let (pb, hb) = serve("HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nsampai".into());
        let redirect = |to: String| format!("HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\n\r\n");
        // Tanpa header: diikuti ke host lain.
        let (pa, ha) = serve(redirect(format!("http://localhost:{pb}/b")));
        let r = fetch("GET", &format!("http://127.0.0.1:{pa}/a"), &[], "", true, &c).unwrap();
        assert_eq!((r.body.trim(), r.url.as_str()), ("sampai", format!("http://localhost:{pb}/b").as_str()));
        ha.join().unwrap();
        assert!(hb.join().unwrap().starts_with("GET /b "));
        // Dengan header (bisa berisi kunci): berhenti.
        let (pa, ha) = serve(redirect("http://localhost:1/x".into()));
        let e = fetch("GET", &format!("http://127.0.0.1:{pa}/a"), &[("Authorization", "Bearer k".into())], "", true, &c).err().unwrap();
        assert!(e.contains("tidak diikuti"), "{e}");
        assert!(ha.join().unwrap().contains("Authorization: Bearer k"));
    }

    #[test]
    fn base64_github() {
        assert_eq!(b64decode("aGFs\nbyBkdW5pYQ==").unwrap(), b"halo dunia");
    }

    #[test]
    fn prune_membuang_url_api() {
        let mut v = json!({"name":"a","html_url":"h","url":"u","issues_url":"x","node_id":"n","owner":{"login":"o","avatar_url":"z"}});
        prune(&mut v);
        assert_eq!(v, json!({"name":"a","html_url":"h","url":"u","owner":{"login":"o"}}));
    }
}
