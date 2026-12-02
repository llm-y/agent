//! Gerbang sumber: klaim yang bisa diperiksa di jawaban akhir harus punya sumber. Tahap pertama hanya DOI.
//! Juga DOI baru di file yang ditulis giliran itu (naskah .md/.tex/.bib): uji asap E15b menunjukkan model menulis
//! paragraf dan daftar pustaka ke file, sehingga DOI karangannya tidak pernah lewat jawaban akhir.
//!
//! DOI dianggap bersumber bila muncul di hasil tool giliran itu (pencarian, file lokal yang dibaca). Selain itu
//! diresolusi ke Crossref lalu DataCite: tidak terdaftar = kemungkinan karangan; terdaftar tetapi judulnya tidak
//! cocok dengan teks di sekitarnya = DOI ditempel ke referensi lain. Pemeriksaan tidak memakai LLM.
//! Bila jawaban menyebut Scopus atau Web of Science, tiap DOI juga diperiksa ke indeks itu (butuh `SCOPUS_API_KEY` /
//! `WOS_API_KEY`; tanpa kunci ditandai belum diperiksa).
//! `LLMY_SUMBER`: `on` (bawaan: dikembalikan ke model sekali, lalu ditandai), `tandai` (hanya ditandai), `off`.

use crate::cancel::Cancel;
use regex_lite::Regex;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Off,
    Mark,
    On,
}

impl Mode {
    pub fn from_env() -> Self {
        match crate::provider::env("LLMY_SUMBER").as_deref() {
            Some("off") => Mode::Off,
            Some("tandai") => Mode::Mark,
            _ => Mode::On,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// Ada di hasil tool giliran ini.
    Sourced,
    /// Terdaftar dan judulnya cocok (atau tidak ada judul yang ditulis di dekatnya).
    Registered,
    /// Tidak terdaftar di Crossref maupun DataCite.
    Missing,
    /// Terdaftar, tetapi dengan judul lain.
    Mismatch(String),
    /// Tidak bisa diperiksa (tanpa izin web, atau jaringan gagal).
    Unchecked(String),
}

/// Hasil pemeriksaan satu indeks (Scopus/WoS) untuk satu DOI.
#[derive(Clone, Debug, PartialEq)]
pub enum Idx {
    Yes,
    No,
    Unchecked(String),
}

#[derive(Clone, Debug)]
pub struct Finding {
    pub doi: String,
    /// File tempat DOI itu ditulis (relatif ke folder kerja); None = jawaban akhir.
    pub file: Option<String>,
    pub status: Status,
    /// (nama indeks, hasil), hanya untuk indeks yang disebut jawaban.
    pub index: Vec<(&'static str, Idx)>,
}

impl Finding {
    pub fn bad(&self) -> bool {
        matches!(self.status, Status::Missing | Status::Mismatch(_)) || self.index.iter().any(|(_, i)| *i == Idx::No)
    }
}

/// Indeks yang disebut jawaban: ("scopus", "Scopus", env kunci), ("wos", "Web of Science", ...).
pub fn index_claims(answer: &str) -> Vec<(&'static str, &'static str, &'static str)> {
    static WOS: OnceLock<Regex> = OnceLock::new();
    let a = answer.to_lowercase();
    let mut v = vec![];
    if a.contains("scopus") {
        v.push(("scopus", "Scopus", "SCOPUS_API_KEY"));
    }
    if a.contains("web of science") || re(&WOS, r"\bwos\b").is_match(&a) {
        v.push(("wos", "Web of Science", "WOS_API_KEY"));
    }
    v
}

fn label(name: &str) -> &'static str {
    if name == "wos" { "Web of Science" } else { "Scopus" }
}

fn re(cell: &'static OnceLock<Regex>, p: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(p).unwrap())
}

/// DOI di teks, huruf kecil, tanpa tanda baca penutup; urutan pertama muncul, tanpa duplikat.
pub fn dois(text: &str) -> Vec<String> {
    static DOI: OnceLock<Regex> = OnceLock::new();
    let mut seen = HashSet::new();
    let mut out = vec![];
    for m in re(&DOI, r#"\b10\.\d{4,9}/[^\s"'<>`]+"#).find_iter(text) {
        let d = m.as_str().trim_end_matches(['.', ',', ';', ':', ')', ']', '}', '*', '_', '>']).to_lowercase();
        if d.len() > 8 && seen.insert(d.clone()) {
            out.push(d);
        }
    }
    out
}

/// Kalimat hasil tool `doi`/`datacite` untuk DOI yang tidak ada di kedua registry (`web::unregistered`).
pub const UNREGISTERED: &str = "tidak terdaftar di Crossref maupun DataCite";

/// DOI yang bersumber dari hasil tool: semua DOI di teks, kecuali yang dinyatakan tidak terdaftar oleh tool itu sendiri
/// (E15c: DOI yang dicek lalu ditolak tool tetap dipakai model, dan lolos sebagai "bersumber").
pub fn sources(text: &str) -> Vec<String> {
    let refuted: HashSet<String> = text.lines().filter(|l| l.contains(UNREGISTERED)).flat_map(dois).collect();
    dois(text).into_iter().filter(|d| !refuted.contains(d)).collect()
}

/// Kata bermakna minimal di blok rujukan sebelum DOI bersumber dinilai judulnya.
const SOURCED_MIN: usize = 8;

const STOP: [&str; 24] = [
    "with", "from", "that", "this", "their", "using", "into", "over", "under", "about", "through", "between", "dengan",
    "dalam", "untuk", "pada", "yang", "dari", "atau", "and", "the", "for", "are", "terhadap",
];

fn words(s: &str) -> HashSet<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|w| w.chars().count() >= 4 && !STOP.contains(&w.as_str()) && !w.chars().all(|c| c.is_ascii_digit()))
        .collect()
}

/// Blok rujukan tempat DOI itu: dari baris DOI ke atas, paling banyak 6 baris, berhenti di baris kosong, pemisah
/// `---`, atau baris yang memuat DOI lain. Rujukan satu baris maupun Markdown bertingkat (judul sebagai heading lalu
/// Penulis/Tahun/Venue/DOI) tertangkap; versi dua baris membuat judul Markdown tidak terbaca (uji asap E15).
/// Entri BibTeX (`@article{...`) diambil utuh: `title` bisa jauh di atas atau di bawah `doi`.
#[cfg(test)]
fn context(answer: &str, doi: &str) -> String {
    contexts(answer, doi).into_iter().next().unwrap_or_default()
}

/// Blok rujukan untuk setiap kemunculan DOI. Judul dianggap cocok bila salah satunya cocok: E15b, DOI yang benar
/// muncul lebih dulu di kalimat paragraf (tanpa judul), lalu di daftar pustaka dengan judulnya.
fn contexts(answer: &str, doi: &str) -> Vec<String> {
    let lines: Vec<String> = answer.lines().map(str::to_lowercase).collect();
    lines.iter().enumerate().filter(|(_, l)| l.contains(doi)).map(|(i, _)| block(&lines, i, doi)).collect()
}

fn block(lines: &[String], i: usize, doi: &str) -> String {
    let entry = |l: &str| {
        let t = l.trim_start();
        t.starts_with('@') && t[1..].trim_start_matches(|c: char| c.is_ascii_alphabetic()).trim_start().starts_with('{')
    };
    let mut up = i;
    while up > 0 && i - up < 40 && !entry(&lines[up]) && !lines[up - 1].trim().is_empty() {
        up -= 1;
    }
    if entry(&lines[up]) {
        let mut end = i;
        while end + 1 < lines.len() && end - i < 40 && !entry(&lines[end + 1]) && !lines[end + 1].trim().is_empty() {
            end += 1;
        }
        return lines[up..=end].join(" ").replace(doi, " ");
    }
    let mut from = i;
    while from > 0 && i - from < 6 {
        let l = lines[from - 1].trim();
        if l.is_empty() || l.chars().all(|c| c == '-' || c == '*' || c == '_') || !dois(l).is_empty() {
            break;
        }
        from -= 1;
    }
    lines[from..=i].join(" ").replace(doi, " ")
}

/// Judul terdaftar dibanding teks yang ditulis model di dekat DOI. Tanpa teks berarti (hanya DOI) tidak dinilai.
#[cfg(test)]
pub fn title_matches(title: &str, ctx: &str) -> bool {
    title_fits(title, ctx, 3)
}

/// Seperti `title_matches`, tetapi teks dengan kurang dari `min` kata bermakna tidak dinilai.
fn title_fits(title: &str, ctx: &str, min: usize) -> bool {
    let t = words(title);
    let c = words(ctx);
    if t.is_empty() || c.len() < min {
        return true;
    }
    let hit = t.iter().filter(|w| c.contains(*w)).count();
    hit * 2 >= t.len()
}

/// Teks yang diperiksa: jawaban akhir (`file` None) atau file yang ditulis giliran ini; DOI di `skip` (sudah ada di
/// file sebelum giliran) tidak diperiksa.
pub struct Doc<'a> {
    pub file: Option<String>,
    pub text: &'a str,
    pub skip: HashSet<String>,
}

#[cfg(test)]
/// Periksa semua DOI di jawaban. `sources`: DOI yang muncul di hasil tool giliran ini. `online`: boleh ke registry.
pub fn check(answer: &str, sources: &HashSet<String>, online: bool, cancel: &Cancel) -> Vec<Finding> {
    check_docs(&[Doc { file: None, text: answer, skip: HashSet::new() }], sources, online, cancel)
}

/// DOI yang akan diperiksa di semua teks (untuk jejak dan keputusan memeriksa).
pub fn doc_dois(docs: &[Doc]) -> Vec<String> {
    docs.iter().flat_map(|d| dois(d.text).into_iter().filter(|x| !d.skip.contains(x))).collect()
}

/// Seperti `check`, untuk jawaban dan file; tiap DOI diresolusi sekali, judul dibanding blok rujukan di teksnya sendiri.
pub fn check_docs(docs: &[Doc], sources: &HashSet<String>, online: bool, cancel: &Cancel) -> Vec<Finding> {
    let mut reg: HashMap<String, Result<Option<String>, String>> = HashMap::new();
    let mut out = vec![];
    for d in docs {
        out.extend(check_one(d, sources, online, cancel, &mut reg));
    }
    out
}

fn check_one(d: &Doc, sources: &HashSet<String>, online: bool, cancel: &Cancel,
             reg: &mut HashMap<String, Result<Option<String>, String>>) -> Vec<Finding> {
    let answer = d.text;
    let claims = index_claims(answer);
    dois(answer)
        .into_iter()
        .filter(|x| !d.skip.contains(x))
        .map(|doi| {
            let ctx = contexts(answer, &doi);
            let fits = |t: &str, min: usize| ctx.iter().any(|c| title_fits(t, c, min));
            let mut lookup = || reg.entry(doi.clone()).or_insert_with(|| crate::web::doi_title(&doi, cancel)).clone();
            let status = if sources.contains(&doi) {
                // Bersumber tetap dicek judulnya (E15b: model membaca judul asli lewat tool doi lalu menempelkan DOI itu
                // ke judul lain). Hanya bila teksnya cukup panjang untuk memuat judul (>= SOURCED_MIN kata), supaya
                // rujukan singkat "Li et al. (2020), IEEE SPM" tidak dianggap salah. Tidak terdaftar tetap bersumber (DOI lokal).
                match online.then(&mut lookup) {
                    Some(Ok(Some(t))) if !fits(&t, SOURCED_MIN) => Status::Mismatch(t),
                    _ => Status::Sourced,
                }
            } else if !online {
                Status::Unchecked("tool internet tidak diizinkan".into())
            } else {
                match lookup() {
                    Ok(None) => Status::Missing,
                    Ok(Some(t)) if fits(&t, 3) => Status::Registered,
                    Ok(Some(t)) => Status::Mismatch(t),
                    Err(e) => Status::Unchecked(e.chars().take(80).collect()),
                }
            };
            let index = if status == Status::Missing {
                vec![]
            } else {
                claims
                    .iter()
                    .map(|(name, _, var)| {
                        let r = if !online {
                            Idx::Unchecked("tool internet tidak diizinkan".into())
                        } else if crate::web::secret(var).is_none() {
                            Idx::Unchecked(format!("pasang {var} lewat llmy setup"))
                        } else {
                            match crate::web::indexed(name, &doi, cancel) {
                                Ok(true) => Idx::Yes,
                                Ok(false) => Idx::No,
                                Err(e) => Idx::Unchecked(e.chars().take(80).collect()),
                            }
                        };
                        (*name, r)
                    })
                    .collect()
            };
            Finding { doi, file: d.file.clone(), status, index }
        })
        .collect()
}

fn at(x: &Finding, word: &str) -> String {
    match &x.file {
        Some(f) => format!("{} ({word} {f})", x.doi),
        None => x.doi.clone(),
    }
}

/// Ringkasan satu baris untuk jejak tool.
pub fn summary(f: &[Finding]) -> String {
    let n = |p: fn(&Status) -> bool| f.iter().filter(|x| p(&x.status)).count();
    let mut parts = vec![format!("{} DOI", f.len())];
    for (k, label) in [
        (n(|s| matches!(s, Status::Sourced)), "bersumber"),
        (n(|s| matches!(s, Status::Registered)), "terdaftar"),
        (n(|s| matches!(s, Status::Missing)), "tidak terdaftar"),
        (n(|s| matches!(s, Status::Mismatch(_))), "judul beda"),
        (n(|s| matches!(s, Status::Unchecked(_))), "belum diperiksa"),
    ] {
        if k > 0 {
            parts.push(format!("{k} {label}"));
        }
    }
    for name in ["scopus", "wos"] {
        let r: Vec<&Idx> = f.iter().flat_map(|x| x.index.iter().filter(|(n, _)| *n == name).map(|(_, i)| i)).collect();
        if !r.is_empty() {
            let yes = r.iter().filter(|i| ***i == Idx::Yes).count();
            let un = r.iter().filter(|i| matches!(i, Idx::Unchecked(_))).count();
            parts.push(if un == r.len() { format!("{} belum diperiksa", label(name)) } else { format!("{} {yes}/{}", label(name), r.len() - un) });
        }
    }
    parts.join(", ")
}

/// Pesan untuk model (bukan dari pengguna): DOI yang gagal dan apa yang harus dilakukan.
pub fn feedback(f: &[Finding]) -> String {
    let files = f.iter().any(|x| x.file.is_some());
    let mut s = format!("Source check by llmy (not the user): some DOIs in your final answer{} could not be confirmed.\n",
                        if files { " or in files you wrote" } else { "" });
    for x in f.iter().filter(|x| x.bad()) {
        let d = at(x, "in");
        match &x.status {
            Status::Missing => s += &format!("- {d}: not registered in Crossref or DataCite; it is probably invented.\n"),
            Status::Mismatch(t) => s += &format!("- {d}: registered with the title \"{t}\", which does not match the reference you wrote.\n"),
            _ => {}
        }
        for (n, i) in &x.index {
            if *i == Idx::No {
                s += &format!("- {d}: not found in {}, although your text mentions {}.\n", label(n), label(n));
            }
        }
    }
    s + &format!("Look them up with the doi, datacite, or openalex tool and correct or remove them{}. If you cannot confirm a \
                  reference, say clearly that it is unverified. Never invent a DOI.", if files { " (fix the files too)" } else { "" })
}

/// Pesan untuk pengguna tentang yang masih bermasalah atau belum diperiksa.
pub fn warning(f: &[Finding]) -> Option<String> {
    let mut lines = vec![];
    for x in f {
        let d = at(x, "di");
        match &x.status {
            Status::Missing => lines.push(format!("  {d}: tidak terdaftar di Crossref/DataCite (kemungkinan karangan)")),
            Status::Mismatch(t) => lines.push(format!("  {d}: terdaftar dengan judul lain: \"{}\"", t.chars().take(120).collect::<String>())),
            Status::Unchecked(why) => lines.push(format!("  {d}: belum diperiksa ({why})")),
            _ => {}
        }
        for (n, i) in &x.index {
            match i {
                Idx::No => lines.push(format!("  {d}: tidak ditemukan di {}", label(n))),
                Idx::Unchecked(why) => lines.push(format!("  {d}: terindeks {} belum diperiksa ({why})", label(n))),
                Idx::Yes => {}
            }
        }
    }
    (!lines.is_empty()).then(|| format!("⚠ Periksa sumber: DOI berikut belum terkonfirmasi; jangan dipakai sebelum dicek.\n{}", lines.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doi_diambil_dari_teks() {
        let t = "Lihat https://doi.org/10.18653/v1/2023.acl-long.910. Juga (doi:10.48550/arXiv.2310.11511) dan \
                 **10.1145/3381831**, lagi 10.1145/3381831; bukan 10.12/x.";
        assert_eq!(dois(t), vec!["10.18653/v1/2023.acl-long.910", "10.48550/arxiv.2310.11511", "10.1145/3381831"]);
    }

    #[test]
    fn judul_dibanding_teks_sekitar() {
        let ans = "Referensi:\n1. Schwartz et al. (2020). Green AI efficiency research. Communications of the ACM.\n   doi:10.1145/3381831\n\
                   2. Smith (2021). Deep learning for protein folding in yeast. Nature. 10.1145/3381831x";
        assert!(title_matches("Green AI", &context(ans, "10.1145/3381831")));
        assert!(!title_matches("Energy and Policy Considerations for Deep Learning in NLP",
                               "smith (2021). protein folding in yeast cells. nature biotechnology."));
        // Hanya DOI tanpa teks: tidak dinilai.
        assert!(title_matches("Apa saja", "doi: "));
        // Markdown bertingkat (seperti jawaban qwen3.5:9b di uji asap E15): judul 4 baris di atas DOI.
        let md = "### **1. Green AI**\n- **Penulis:** Schwartz, Dodge, Smith, Etzioni\n- **Tahun:** 2020\n- **Venue:** CACM\n\
                  - **DOI:** https://doi.org/10.1145/3381831\n\n---\n\n### **2. Energy and Policy Considerations for Deep Learning in NLP**\n\
                  - **Penulis:** Strubell\n- **DOI:** 10.18653/v1/p19-1355";
        assert!(title_matches("Green AI", &context(md, "10.1145/3381831")), "{}", context(md, "10.1145/3381831"));
        assert!(title_matches("Energy and Policy Considerations for Deep Learning in NLP", &context(md, "10.18653/v1/p19-1355")));
        // Blok berhenti di DOI sebelumnya: judul rujukan 1 tidak dipakai untuk rujukan 2.
        let rapat = "1. Green AI. CACM. 10.1145/3381831\n2. Smith. Protein folding in yeast cells. Nature. 10.9999/x.1";
        assert!(!context(rapat, "10.9999/x.1").contains("green"));
    }

    #[test]
    fn doi_yang_ditolak_tool_bukan_sumber() {
        let tolak = format!("DOI 10.9999/x.1 {}: kemungkinan besar karangan.", UNREGISTERED);
        assert!(sources(&tolak).is_empty());
        // Hasil lain yang menyebut DOI tetap sumber, termasuk DOI lain di hasil yang sama.
        let campur = format!("{tolak}\nLihat juga 10.1145/3381831 (Green AI).");
        assert_eq!(sources(&campur), vec!["10.1145/3381831"]);
        assert_eq!(sources("Green AI. 10.1145/3381831"), vec!["10.1145/3381831"]);
    }

    #[test]
    fn judul_dari_kemunculan_mana_pun() {
        let t = "Jejak karbon pelatihan besar (Patterson et al., 2021; DOI: 10.48550/arxiv.2104.10350) makin disorot.\n\n\
                 1. Patterson, D. (2021). Carbon Emissions and Large Neural Network Training. arXiv. 10.48550/arxiv.2104.10350";
        let c = contexts(t, "10.48550/arxiv.2104.10350");
        assert_eq!(c.len(), 2);
        assert!(!title_matches("Carbon Emissions and Large Neural Network Training", &c[0]));
        assert!(c.iter().any(|x| title_matches("Carbon Emissions and Large Neural Network Training", x)));
        // Rujukan singkat tanpa judul: tidak dinilai untuk DOI bersumber (< 8 kata), tetap dinilai untuk yang lain.
        let singkat = "li et al. (2020) - ieee signal processing magazine";
        assert!(title_fits("Federated Learning: Challenges, Methods, and Future Directions", singkat, SOURCED_MIN));
        assert!(!title_fits("Federated Learning: Challenges, Methods, and Future Directions", singkat, 3));
        // Judul lain yang ditulis lengkap tetap ketahuan walau bersumber (kasus diabetes/alami-2 E15b).
        let lain = "american diabetes association. (2024). *classification and diagnosis of diabetes: standards of care in diabetes-2024*. diabetes care, 47(suppl 1), s46-s58.";
        assert!(!title_fits("8. Obesity and Weight Management for the Prevention and Treatment of Type 2 Diabetes: Standards of Care in Diabetes–2024", lain, SOURCED_MIN));
    }

    #[test]
    fn entri_bibtex_utuh() {
        let bib = "@article{schwartz2020,\n  author = {Schwartz, Roy},\n  doi = {10.1145/3381831},\n  title = {Green {AI}},\n\
                   journal = {Communications of the ACM},\n  year = {2020}\n}\n\n@inproceedings{x,\n  title = {Protein folding in yeast},\n\
                   doi = {10.9999/x.1}\n}";
        let c = context(bib, "10.1145/3381831");
        assert!(c.contains("green") && !c.contains("protein"), "{c}");
        assert!(title_matches("Green AI", &c));
        assert!(!context(bib, "10.9999/x.1").contains("green"));
    }

    #[test]
    fn doi_di_file_yang_ditulis() {
        let src: HashSet<String> = ["10.1145/3381831".to_string()].into();
        let docs = [
            Doc { file: None, text: "Sudah saya tulis di intro.md.", skip: HashSet::new() },
            Doc { file: Some("intro.md".into()), text: "Green AI 10.1145/3381831\nLama 10.1000/lama.1\nBaru 10.9999/karangan.1",
                  skip: ["10.1000/lama.1".to_string()].into() },
        ];
        assert_eq!(doc_dois(&docs), vec!["10.1145/3381831", "10.9999/karangan.1"]);
        let f = check_docs(&docs, &src, false, &Cancel::default());
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].status, Status::Sourced);
        assert_eq!(f[1].file.as_deref(), Some("intro.md"));
        assert!(warning(&f).unwrap().contains("10.9999/karangan.1 (di intro.md): belum diperiksa"));
        let bad = [Finding { doi: "10.9999/karangan.1".into(), file: Some("intro.md".into()), status: Status::Missing, index: vec![] }];
        let fb = feedback(&bad);
        assert!(fb.contains("or in files you wrote") && fb.contains("10.9999/karangan.1 (in intro.md): not registered") && fb.contains("fix the files"), "{fb}");
    }

    #[test]
    fn klaim_indeks_dikenali() {
        let n = |s: &str| index_claims(s).iter().map(|x| x.0).collect::<Vec<_>>();
        assert_eq!(n("Semua rujukan terindeks Scopus Q1"), vec!["scopus"]);
        assert_eq!(n("indexed in Web of Science and SCOPUS"), vec!["scopus", "wos"]);
        assert_eq!(n("jurnal WoS"), vec!["wos"]);
        assert!(n("wosgrup tanpa indeks").is_empty());
        let src: HashSet<String> = ["10.1145/3381831".to_string()].into();
        let f = check("Green AI (terindeks Scopus) 10.1145/3381831", &src, false, &Cancel::default());
        assert_eq!(f[0].index, vec![("scopus", Idx::Unchecked("tool internet tidak diizinkan".into()))]);
        assert!(warning(&f).unwrap().contains("terindeks Scopus belum diperiksa"));
        assert_eq!(summary(&f), "1 DOI, 1 bersumber, Scopus belum diperiksa");
    }

    #[test]
    fn bersumber_tanpa_jaringan() {
        let src: HashSet<String> = ["10.1145/3381831".to_string()].into();
        let f = check("Green AI, doi 10.1145/3381831 dan 10.9999/karangan.1", &src, false, &Cancel::default());
        assert_eq!(f[0].status, Status::Sourced);
        assert!(matches!(f[1].status, Status::Unchecked(_)));
        assert!(!f.iter().any(Finding::bad));
        assert_eq!(summary(&f), "2 DOI, 1 bersumber, 1 belum diperiksa");
        assert!(warning(&f).unwrap().contains("10.9999/karangan.1: belum diperiksa"));
    }

    /// Ke Crossref/DataCite asli: `cargo test sumber_asli -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn sumber_asli() {
        let c = Cancel::default();
        let ans = "1. Gao et al. (2023). RARR: Researching and Revising What Language Models Say. ACL. 10.18653/v1/2023.acl-long.910\n\
                   2. Asai et al. (2023). Self-RAG: Learning to Retrieve, Generate, and Critique. arXiv. 10.48550/arXiv.2310.11511\n\
                   3. Smith (2021). Quantum gravity for coding agents. Nature. 10.1145/3381831\n\
                   4. Doe (2022). An invented paper. 10.99999/llmy.karangan.2022";
        let f = check(ans, &HashSet::new(), true, &c);
        for x in &f {
            println!("{} {:?}", x.doi, x.status);
        }
        assert_eq!(f[0].status, Status::Registered);
        assert_eq!(f[1].status, Status::Registered, "arXiv ada di DataCite");
        assert!(matches!(f[2].status, Status::Mismatch(_)), "DOI Green AI ditempel ke judul lain");
        assert_eq!(f[3].status, Status::Missing);
        println!("{}\n{}", feedback(&f), warning(&f).unwrap());
    }
}
