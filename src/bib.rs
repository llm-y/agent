//! Penjaga `.bib` (2026-12-04, usul pengguna: tidak boleh ada satu pun entri palsu di file BibTeX). Setiap entri yang
//! ditambah atau diubah llmy di file `.bib` harus sama dengan entri yang diambil llmy sendiri dari registry di proses ini
//! (Crossref/DataCite lewat DOI, OpenAlex, Scopus; tool `bibtex`), atau dengan entri yang sudah ada di file itu sebelumnya.
//! Model tidak bisa mengetik entri sendiri: `write`/`edit` ditolak sebelum menulis, `bash`/`script` dikembalikan sesudahnya.
//! Boleh: menghapus entri, mengganti kunci, membuang field, menata ulang. `LLMY_BIB=off` mematikan.

use serde_json::Value;
use std::collections::BTreeMap;

pub fn on() -> bool {
    crate::provider::env("LLMY_BIB").as_deref() != Some("off")
}

pub fn is_bib(path: &std::path::Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("bib"))
}

/// Entri yang sudah diurai: jenis (huruf kecil), kunci, field (nama huruf kecil -> isi yang dinormalkan).
#[derive(Clone, Debug, PartialEq)]
pub struct Fields {
    pub kind: String,
    pub key: String,
    pub map: BTreeMap<String, String>,
}

/// Field yang harus tetap ada bila entri asalnya memilikinya: membuang penulis atau tahun mengubah rujukan.
const IDENTITY: [&str; 7] = ["title", "author", "editor", "year", "doi", "journal", "booktitle"];

/// Isi field dibandingkan tanpa kurung kurawal, spasi berlebih, dan huruf besar/kecil: `{{Deep}} Learning` = `Deep learning`.
fn norm(v: &str) -> String {
    let v = v.trim();
    let v = v.strip_prefix('"').and_then(|x| x.strip_suffix('"')).unwrap_or(v);
    v.replace(['{', '}'], "").split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Uraikan satu entri `@jenis{kunci, nama = isi, ...}`. None bila bentuknya rusak.
pub fn parse(entry: &str) -> Option<Fields> {
    let at = entry.find('@')?;
    let open = entry[at..].find('{')? + at;
    let kind = entry[at + 1..open].trim().to_lowercase();
    let body = &entry[open + 1..entry.rfind('}')?];
    let (mut parts, mut cur, mut depth, mut quote) = (vec![], String::new(), 0i32, false);
    for c in body.chars() {
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            '"' if depth == 0 => quote = !quote,
            ',' if depth == 0 && !quote => {
                parts.push(std::mem::take(&mut cur));
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    parts.push(cur);
    if depth != 0 || quote {
        return None;
    }
    let key = parts.first()?.trim().to_string();
    let mut map = BTreeMap::new();
    for p in parts.iter().skip(1) {
        if p.trim().is_empty() {
            continue;
        }
        let (k, v) = p.split_once('=')?;
        map.insert(k.trim().to_lowercase(), norm(v));
    }
    Some(Fields { kind, key, map })
}

/// Entri di teks yang tidak bisa diperiksa: `@jenis(` (sintaks kurung biasa) atau `@jenis{` yang kurungnya tidak seimbang.
/// llmy tidak pernah menulis bentuk itu, jadi isinya pasti bukan dari registry.
fn hidden(text: &str) -> Vec<String> {
    let mut out = vec![];
    let starts: Vec<usize> = text.match_indices('@').map(|(i, _)| i).collect();
    let covered: Vec<(usize, usize)> = spans(text);
    for s in starts {
        let rest = &text[s + 1..];
        let name: String = rest.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
        if name.is_empty() || ["comment", "string", "preamble"].contains(&name.to_lowercase().as_str()) {
            continue;
        }
        let after = rest[name.len()..].trim_start();
        if (after.starts_with('(') || after.starts_with('{')) && !covered.iter().any(|(a, b)| s >= *a && s < *b) {
            out.push(text[s..].lines().next().unwrap_or("").chars().take(60).collect());
        }
    }
    out
}

/// Rentang byte entri yang terurai oleh `sumber::bib_entries` (urutan sama).
fn spans(text: &str) -> Vec<(usize, usize)> {
    let mut out = vec![];
    let mut from = 0;
    for e in crate::sumber::bib_entries(text) {
        if let Some(i) = text[from..].find(&e.text) {
            out.push((from + i, from + i + e.text.len()));
            from += i + e.text.len();
        }
    }
    out
}

pub fn entries(text: &str) -> Vec<(String, Option<Fields>)> {
    crate::sumber::bib_entries(text).into_iter().map(|e| { let f = parse(&e.text); (e.text, f) }).collect()
}

/// Apakah `e` berasal dari salah satu entri `pool`: jenis sama, setiap field-nya ada di asal dengan isi sama, dan
/// field identitas asal tidak dibuang.
fn from_pool(e: &Fields, pool: &[Fields]) -> bool {
    pool.iter().any(|p| {
        p.kind == e.kind
            && e.map.iter().all(|(k, v)| p.map.get(k) == Some(v))
            && IDENTITY.iter().all(|k| !p.map.contains_key(*k) || e.map.contains_key(*k))
    })
}

/// Entri di `new` yang tidak berasal dari `old` (isi file sebelumnya) maupun `fetched` (diambil llmy dari registry).
/// Setiap butir: keterangan pendek untuk model.
pub fn violations(old: &str, new: &str, fetched: &[Fields]) -> Vec<String> {
    let mut pool: Vec<Fields> = entries(old).into_iter().filter_map(|(_, f)| f).collect();
    pool.extend(fetched.iter().cloned());
    let mut bad = vec![];
    for (text, f) in entries(new) {
        if old.contains(&text) {
            continue;
        }
        match f {
            Some(f) if from_pool(&f, &pool) => {}
            Some(f) => {
                let title = f.map.get("title").cloned().unwrap_or_default();
                let changed = pool.iter().any(|p| p.key == f.key);
                let why = if changed { "changed fields" } else { "not fetched by llmy" };
                bad.push(format!("@{}{{{}}} ({why}): {}", f.kind, f.key, title.chars().take(80).collect::<String>()));
            }
            None => bad.push(format!("unreadable entry: {}", text.lines().next().unwrap_or("").chars().take(60).collect::<String>())),
        }
    }
    for h in hidden(new) {
        // Bentuk yang sama persis di file lama (milik pengguna) dibiarkan.
        if !hidden(old).contains(&h) {
            bad.push(format!("entry llmy cannot check: {h}"));
        }
    }
    bad
}

/// Pesan untuk model saat tulisan `.bib` ditolak atau dikembalikan.
pub fn rejection(rel: &str, bad: &[String]) -> String {
    format!(
        "rejected: {rel} may only get BibTeX entries that llmy fetched itself from a registry, so no reference in it can be \
         made up. These entries did not come from llmy:\n- {}\nTo add references call the bibtex tool with dois (Crossref/DataCite), \
         openalex ids (W...), or scopus EIDs; find them first with openalex, doi, or scopus. You may delete entries, rename keys, \
         or drop fields, but not type or change entry fields yourself. If a work is not in any registry, tell the user instead.",
        bad.join("\n- ")
    )
}

// ---- kunci \\cite di naskah vs kunci di .bib (E18, 2026-12-04) ----

/// Kunci yang dikutip di naskah LaTeX (`\\cite`, `\\citep`, `\\parencite`, ... dengan opsi `[..]`).
pub fn cites(tex: &str) -> Vec<String> {
    static R: std::sync::OnceLock<regex_lite::Regex> = std::sync::OnceLock::new();
    let r = R.get_or_init(|| regex_lite::Regex::new(r"\\[A-Za-z]*cite[A-Za-z]*\*?(?:\[[^\]]*\])*\{([^}]*)\}").unwrap());
    let mut out: Vec<String> = vec![];
    for line in tex.lines().map(|l| l.split('%').next().unwrap_or("")) {
        for c in r.captures_iter(line) {
            for k in c[1].split([',', ';']).map(str::trim).filter(|k| !k.is_empty()) {
                if !out.iter().any(|x| x == k) {
                    out.push(k.to_string());
                }
            }
        }
    }
    out
}

/// File .bib yang dipakai naskah (`\\bibliography{a,b}`, `\\addbibresource{a.bib}`), relatif ke folder naskah.
pub fn bib_files(tex: &str, dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    static R: std::sync::OnceLock<regex_lite::Regex> = std::sync::OnceLock::new();
    let r = R.get_or_init(|| regex_lite::Regex::new(r"\\(?:bibliography|addbibresource)(?:\[[^\]]*\])?\{([^}]*)\}").unwrap());
    let mut out = vec![];
    for c in r.captures_iter(tex) {
        for n in c[1].split(',').map(str::trim).filter(|n| !n.is_empty()) {
            let n = if n.to_lowercase().ends_with(".bib") { n.to_string() } else { format!("{n}.bib") };
            out.push(dir.join(n));
        }
    }
    out
}

/// Nama keluarga penulis pertama, dilipat (Müller = muller).
fn first_family(entry: &str) -> String {
    let a = crate::sumber::bib_field(entry, "author").unwrap_or_default();
    let first = a.split(" and ").next().unwrap_or("").trim().to_string();
    let fam = match first.split_once(',') {
        Some((f, _)) => f.to_string(),
        None => first.split_whitespace().last().unwrap_or("").to_string(),
    };
    crate::sumber::fold(&fam).chars().filter(|c| c.is_ascii_alphanumeric()).collect()
}

/// Kunci yang dikutip tetapi tidak ada di `.bib`: bila tepat satu entri yang belum dikutip punya penulis pertama dan tahun yang
/// sama dengan awal kunci itu (`kaissis2020secure` -> Kaissis, 2020), kunci entri diganti menjadi kunci yang dikutip. Isi entri
/// tidak berubah. Hasil: teks baru dan pasangan (lama, baru).
pub fn reconcile(bib: &str, cited: &[String]) -> (String, Vec<(String, String)>) {
    static K: std::sync::OnceLock<regex_lite::Regex> = std::sync::OnceLock::new();
    let k = K.get_or_init(|| regex_lite::Regex::new(r"^([A-Za-z]+?)[-_:.]?((?:19|20)\d\d)").unwrap());
    let entries = crate::sumber::bib_entries(bib);
    let keys: Vec<String> = entries.iter().map(|e| e.key.clone()).collect();
    let mut out = bib.to_string();
    let mut done: Vec<(String, String)> = vec![];
    for c in cited.iter().filter(|c| !keys.contains(c)) {
        let Some(m) = k.captures(c) else { continue };
        let (fam, year) = (m[1].to_lowercase(), m[2].to_string());
        let hits: Vec<&crate::sumber::BibEntry> = entries
            .iter()
            .filter(|e| !cited.contains(&e.key) && !done.iter().any(|(o, _)| *o == e.key))
            .filter(|e| crate::sumber::bib_field(&e.text, "year").is_some_and(|y| y.contains(&year)) && first_family(&e.text) == fam)
            .collect();
        if let [e] = hits.as_slice() {
            let renamed = e.text.replacen(&format!("{{{},", e.key), &format!("{{{c},"), 1);
            if renamed != e.text {
                out = out.replacen(&e.text, &renamed, 1);
                done.push((e.key.clone(), c.clone()));
            }
        }
    }
    (out, done)
}

// ---- entri dari data registry (bukan dari model) ----

/// Isi field BibTeX: karakter khusus LaTeX di-escape, kurung kurawal dibuang (field tetap seimbang).
fn tex(s: &str) -> String {
    let mut o = String::new();
    for c in s.replace(['{', '}'], "").chars() {
        match c {
            '&' | '%' | '$' | '#' | '_' => {
                o.push('\\');
                o.push(c);
            }
            '\n' | '\r' | '\t' => o.push(' '),
            c => o.push(c),
        }
    }
    o.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn entry(kind: &str, fields: &[(&str, String)]) -> String {
    let body: Vec<String> = fields.iter().filter(|(_, v)| !v.trim().is_empty()).map(|(k, v)| format!("  {k} = {{{v}}}")).collect();
    format!("@{kind}{{ref,\n{}\n}}", body.join(",\n"))
}

fn s(v: &Value) -> String {
    match v {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

pub fn bare_doi(d: &str) -> String {
    let d = d.trim();
    let low = d.to_lowercase();
    for p in ["https://doi.org/", "http://doi.org/", "https://dx.doi.org/", "doi:"] {
        if low.starts_with(p) {
            return d[p.len()..].to_string();
        }
    }
    d.to_string()
}

/// Entri dari rekaman OpenAlex (`/works/W...`).
pub fn from_openalex(w: &Value) -> Option<String> {
    let title = s(&w["title"]);
    if title.is_empty() {
        return None;
    }
    let authors: Vec<String> = w["authorships"].as_array().map(|a| a.iter().map(|x| tex(&s(&x["author"]["display_name"]))).filter(|n| !n.is_empty()).collect()).unwrap_or_default();
    let src = &w["primary_location"]["source"];
    let venue = tex(&s(&src["display_name"]));
    let b = &w["biblio"];
    let pages = match (s(&b["first_page"]), s(&b["last_page"])) {
        (f, l) if !f.is_empty() && !l.is_empty() && f != l => format!("{f}--{l}"),
        (f, _) => f,
    };
    let id = s(&w["id"]);
    let doi = bare_doi(&s(&w["doi"]));
    let ty = s(&w["type"]);
    let src_ty = s(&src["type"]);
    let kind = match (ty.as_str(), src_ty.as_str()) {
        ("book", _) => "book",
        ("book-chapter", _) => "incollection",
        ("dissertation", _) => "phdthesis",
        (_, "conference") => "inproceedings",
        _ if !venue.is_empty() => "article",
        _ => "misc",
    };
    let place = match kind {
        "inproceedings" | "incollection" => "booktitle",
        "book" | "phdthesis" | "misc" => "howpublished",
        _ => "journal",
    };
    let mut f = vec![("author", authors.join(" and ")), ("title", tex(&title)), ("year", s(&w["publication_year"]))];
    if kind == "book" {
        f.push(("publisher", tex(&s(&src["host_organization_name"]))));
    } else if kind == "phdthesis" {
        f.push(("school", tex(&s(&w["authorships"][0]["institutions"][0]["display_name"]))));
    } else {
        f.push((place, venue));
    }
    f.extend([("volume", s(&b["volume"])), ("number", s(&b["issue"])), ("pages", pages), ("doi", doi.clone())]);
    if doi.is_empty() {
        f.push(("url", id));
    }
    Some(entry(kind, &f))
}

/// Entri dari rekaman Scopus Search API. Scopus Search hanya memberi penulis pertama (`dc:creator`): penulis lain
/// ditulis `others` (BibTeX: "et al."); daftar lengkap butuh Abstract Retrieval yang terbatas jaringan institusi.
pub fn from_scopus(e: &Value) -> Option<String> {
    let title = s(&e["dc:title"]);
    if title.is_empty() {
        return None;
    }
    let first = tex(&s(&e["dc:creator"]));
    let many = e["author-count"]["$"].as_str().and_then(|n| n.parse::<u32>().ok()).is_none_or(|n| n > 1);
    let author = match (first.is_empty(), many) {
        (true, _) => String::new(),
        (false, true) => format!("{first} and others"),
        (false, false) => first,
    };
    let year: String = s(&e["prism:coverDate"]).chars().take(4).collect();
    let agg = s(&e["prism:aggregationType"]).to_lowercase();
    let kind = if agg.contains("conference") { "inproceedings" } else if agg == "book" { "incollection" } else { "article" };
    let place = if kind == "article" { "journal" } else { "booktitle" };
    let pages = s(&e["prism:pageRange"]).replace('-', "--");
    let eid = s(&e["eid"]);
    let mut f = vec![("author", author), ("title", tex(&title)), ("year", year), (place, tex(&s(&e["prism:publicationName"]))),
        ("volume", s(&e["prism:volume"])), ("number", s(&e["prism:issueIdentifier"])), ("pages", pages), ("doi", s(&e["prism:doi"]))];
    if !eid.is_empty() {
        f.push(("note", format!("Scopus EID {eid}")));
    }
    Some(entry(kind, &f))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CR: &str = "@article{Schwartz_2020, title={Green {AI}}, volume={63}, DOI={10.1145/3381831}, journal={Communications of the ACM}, author={Schwartz, Roy and Dodge, Jesse}, year={2020}, pages={54–63} }";

    fn fetched() -> Vec<Fields> {
        vec![parse(CR).unwrap()]
    }

    #[test]
    fn entri_dari_registry_lolos_dan_karangan_ditolak() {
        // Entri resmi, ditata ulang dan kuncinya diganti: lolos.
        let pretty = crate::sumber::pretty_bib(CR, "Schwartz2020").unwrap();
        assert!(violations("", &pretty, &fetched()).is_empty(), "{pretty}");
        // Field dibuang (pages) boleh; field identitas (author) tidak.
        let no_pages = pretty.replace(",\n  pages = {54–63}", "");
        assert!(violations("", &no_pages, &fetched()).is_empty(), "{no_pages}");
        let no_author = pretty.replace("\n  author = {Schwartz, Roy and Dodge, Jesse},", "");
        assert_eq!(violations("", &no_author, &fetched()).len(), 1, "{no_author}");
        // Tahun diubah, field baru, entri karangan: ditolak.
        assert_eq!(violations("", &pretty.replace("{2020}", "{2021}"), &fetched()).len(), 1);
        assert_eq!(violations("", &pretty.replace("year = {2020}", "year = {2020},\n  note = {Scopus Q1}"), &fetched()).len(), 1);
        let fake = "@article{Smith2023, author = {Smith, John}, title = {Deep learning for everything}, journal = {Nature}, year = {2023}}";
        let v = violations("", &format!("{pretty}\n\n{fake}"), &fetched());
        assert_eq!(v.len(), 1);
        assert!(v[0].contains("Smith2023") && v[0].contains("not fetched"), "{v:?}");
        // Jenis entri diganti: ditolak.
        assert_eq!(violations("", &pretty.replace("@article", "@inproceedings"), &fetched()).len(), 1);
    }

    #[test]
    fn isi_lama_milik_pengguna_dibiarkan() {
        let mine = "@book{Knuth1984, author = {Donald Knuth}, title = {The TeXbook}, year = {1984}}";
        // Entri lama tetap, dipindah, atau dihapus: lolos; diubah: ditolak.
        assert!(violations(mine, mine, &[]).is_empty());
        assert!(violations(mine, &format!("% daftar\n{mine}\n"), &[]).is_empty());
        assert!(violations(mine, "", &[]).is_empty());
        let v = violations(mine, &mine.replace("{1984}", "{1986}"), &[]);
        assert!(v.len() == 1 && v[0].contains("changed fields"), "{v:?}");
    }

    #[test]
    fn bentuk_yang_tidak_bisa_diperiksa_ditolak() {
        let paren = "@article(Fake2020, author = {A B}, title = {X}, year = {2020})";
        assert_eq!(violations("", paren, &[]).len(), 1, "sintaks kurung biasa");
        let broken = "@article{Fake2020, author = {A B}, title = {X, year = {2020}\n";
        assert!(!violations("", broken, &[]).is_empty(), "kurung tidak seimbang");
        // @string/@comment tidak dinilai.
        assert!(violations("", "@comment{dibuat llmy}\n@string{acm = \"ACM\"}", &[]).is_empty());
    }

    #[test]
    fn kunci_cite_disamakan() {
        let tex = "Lihat \\cite{kaissis2020secure, Schwartz2020} dan \\citep[hlm. 2]{rieke2020future}; % \\cite{abai}\n\\bibliography{pustaka}";
        assert_eq!(cites(tex), vec!["kaissis2020secure", "Schwartz2020", "rieke2020future"]);
        assert_eq!(bib_files(tex, std::path::Path::new("d")), vec![std::path::PathBuf::from("d/pustaka.bib")]);
        let bib = "@article{Kaissis2020,\n  author = {Kaissis, Georgios A. and Makowski, M.},\n  year = {2020}\n}\n\n\
                   @article{Schwartz2020,\n  author = {Schwartz, Roy},\n  year = {2020}\n}\n\n\
                   @article{Rieke2020,\n  author = {Nicola Rieke},\n  year = {2020}\n}\n\n@article{Rieke2020a,\n  author = {Rieke, N.},\n  year = {2020}\n}\n";
        let (out, done) = reconcile(bib, &cites(tex));
        assert_eq!(done, vec![("Kaissis2020".to_string(), "kaissis2020secure".to_string())], "Rieke ganda: tidak ditebak");
        assert!(out.contains("@article{kaissis2020secure,") && out.contains("@article{Schwartz2020,") && out.contains("@article{Rieke2020,"));
        assert!(violations(bib, &out, &[]).is_empty(), "ganti kunci lolos penjaga");
    }

    #[test]
    fn entri_dari_openalex_dan_scopus() {
        let w = json!({"id": "https://openalex.org/W1", "doi": "https://doi.org/10.1/x_y", "title": "Deep learning & {you}", "publication_year": 2015,
            "type": "article", "authorships": [{"author": {"display_name": "Yann LeCun"}}, {"author": {"display_name": "Yoshua Bengio"}}],
            "primary_location": {"source": {"display_name": "Nature", "type": "journal"}}, "biblio": {"volume": "521", "issue": "7553", "first_page": "436", "last_page": "444"}});
        let e = from_openalex(&w).unwrap();
        assert!(e.starts_with("@article{ref,"), "{e}");
        for f in ["author = {Yann LeCun and Yoshua Bengio}", "title = {Deep learning \\& you}", "journal = {Nature}", "pages = {436--444}", "doi = {10.1/x_y}", "number = {7553}"] {
            assert!(e.contains(f), "{f} di {e}");
        }
        assert!(!e.contains("url ="), "ber-DOI: tanpa url");
        assert!(parse(&e).is_some());
        let conf = json!({"id": "https://openalex.org/W2", "title": "A", "publication_year": 2020, "type": "article",
            "primary_location": {"source": {"display_name": "CVPR", "type": "conference"}}});
        let c = from_openalex(&conf).unwrap();
        assert!(c.starts_with("@inproceedings") && c.contains("booktitle = {CVPR}") && c.contains("url = {https://openalex.org/W2}"), "{c}");
        assert!(from_openalex(&json!({"id": "W3"})).is_none(), "tanpa judul");

        let sc = json!({"dc:title": "Green AI", "dc:creator": "Schwartz R.", "prism:publicationName": "Communications of the ACM",
            "prism:coverDate": "2020-11-17", "prism:volume": "63", "prism:pageRange": "54-63", "prism:doi": "10.1145/3381831",
            "eid": "2-s2.0-85097", "prism:aggregationType": "Journal", "author-count": {"$": "4"}});
        let s = from_scopus(&sc).unwrap();
        for f in ["author = {Schwartz R. and others}", "year = {2020}", "journal = {Communications of the ACM}", "pages = {54--63}", "note = {Scopus EID 2-s2.0-85097}"] {
            assert!(s.contains(f), "{f} di {s}");
        }
        // Entri buatan llmy lolos penjaga sesudah ditata ulang dan diberi kunci.
        let fetched = vec![parse(&e).unwrap(), parse(&s).unwrap()];
        let file = format!("{}\n\n{}", crate::sumber::pretty_bib(&e, "LeCun2015").unwrap(), crate::sumber::pretty_bib(&s, "Schwartz2020").unwrap());
        assert!(violations("", &file, &fetched).is_empty(), "{file}");
    }
}
