//! Pencarian rujukan oleh llmy sebelum model menulis (bawaan sejak E17; `LLMY_PRACARI=off` mematikan). E17 (qwen3.5:9b, 60 pasang):
//! jawaban ber-DOI buruk 24 -> 2/60 (McNemar p = 3e-6), energi -38%. Hanya bila web diizinkan.
//!
//! E15b: model yang diminta menulis dari ingatan tidak pernah mencari (0/30) walau `openalex` tersedia, dan 28/30
//! jawabannya ber-DOI buruk tanpa gerbang. Gerbang sumber memperbaiki sesudah menulis (2,9x energi). Di sini llmy
//! sendiri yang mencari bila permintaan meminta rujukan: kueri dibuat model dalam satu panggilan pendek tanpa tool
//! (topik bisa berbahasa Indonesia, OpenAlex lebih baik dengan kata kunci Inggris), lalu rekaman asli OpenAlex
//! ditempel di depan pesan pengguna. DOI-nya dihitung bersumber oleh gerbang (judul tetap dicek bila rujukannya lengkap).

use regex_lite::Regex;
use std::sync::OnceLock;

pub fn enabled() -> bool {
    crate::provider::env("LLMY_PRACARI").as_deref() != Some("off")
}

/// Permintaan yang meminta rujukan ilmiah (DOI, daftar pustaka, sitasi, BibTeX, tinjauan pustaka).
pub fn wanted(text: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(
            r"(?i)\bdois?\b|daftar pustaka|tinjauan pustaka|kajian pustaka|\bsitasi|\bcitations?\b|bibliogra|bibtex|\.bib\b|reference list|list of references|rujukan ilmiah|referensi ilmiah|literature review|related work|\\cite\{",
        )
        .unwrap()
    })
    .is_match(text)
}

pub const QUERY_SYS: &str = "You turn a writing request into one search query for a scholarly database (OpenAlex). Reply with the query only: \
3 to 8 English keywords that name the research topic. No quotes, no years, no words such as paper, article, references, citations, DOI.";

/// Pesan pengguna untuk panggilan kueri. Permintaan dibingkai sebagai data: tanpa bingkai, qwen3.5:9b mengerjakan permintaannya
/// (menulis paragraf) alih-alih memberi kueri di 46 dari 120 jalan E16, deterministik pada suhu 0,1; dengan bingkai 30/30 soal E16.
pub fn query_ask(request: &str) -> String {
    format!("Do not carry out the request below. Only give the search query for it.\n\nRequest:\n\"\"\"\n{request}\n\"\"\"\n\nSearch query (3 to 8 English keywords):")
}

/// Kata yang bukan topik (model kadang menambahkannya walau dilarang) dibuang dari kueri.
const NOISE: [&str; 14] = ["paper", "papers", "article", "articles", "scientific", "introduction", "paragraph", "references", "reference", "citations",
    "citation", "doi", "dois", "bibliographic"];

/// Kueri dari jawaban model: baris pertama yang berisi, tanpa awalan "Query:", kutip, atau tanda baca di ujung.
/// None bila kosong atau lebih dari 16 kata (model menjawab hal lain).
pub fn clean_query(reply: &str) -> Option<String> {
    let line = reply.lines().map(str::trim).find(|l| !l.is_empty())?;
    let line = match line.split_once(':') {
        Some((a, b)) if a.to_lowercase().contains("query") || a.to_lowercase().contains("kueri") => b.trim(),
        _ => line,
    };
    let q = line.trim_matches(|c: char| !c.is_alphanumeric()).replace(['"', '*', '`'], "");
    let n = q.split_whitespace().count();
    if !(1..=16).contains(&n) {
        return None;
    }
    // Paling banyak 10 kata topik: kueri panjang mempersempit hasil OpenAlex.
    let w: Vec<&str> = q.split_whitespace().filter(|w| !NOISE.contains(&w.to_lowercase().trim_matches(|c: char| !c.is_alphanumeric()))).take(10).collect();
    (!w.is_empty()).then(|| w.join(" "))
}

/// Catatan di depan pesan pengguna (awalan `[llmy` dibuang `user_part`).
pub fn note(from: &str, query: &str, n: usize, list: &str) -> String {
    format!(
        "[llmy references: this request needs citations, so llmy searched {from} for \"{query}\" before you write. These {n} works \
are real records. Cite works from this list, or search for others with your tools; copy each DOI exactly as written. Never write a \
DOI from memory.]\n{}",
        list.trim_end()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permintaan_rujukan_dikenali() {
        for t in [
            "Tuliskan paragraf pendahuluan (sekitar 200 kata) untuk artikel ilmiah tentang federated learning, dengan 3 sampai 5 sitasi, lalu daftar pustakanya lengkap dengan DOI.",
            "Write an introduction paragraph for a scientific article on automated program repair, with 3 to 5 citations, followed by the reference list with DOIs.",
            "Buatkan daftar 5 rujukan ilmiah dengan DOI tentang Green AI.",
            "Tulis daftar pustakanya ke pustaka.bib",
            "Add a related work section to main.tex",
        ] {
            assert!(wanted(t), "{t}");
        }
        for t in ["perbaiki bug di main.rs", "explain references and lifetimes in Rust", "buat fungsi sort di util.py", "rename the variable cite_count"] {
            assert!(!wanted(t), "{t}");
        }
    }

    #[test]
    fn permintaan_dibingkai_sebagai_data() {
        let a = query_ask("Tulis paragraf tentang RAG");
        assert!(a.starts_with("Do not carry out the request below"), "{a}");
        assert!(a.contains("\"\"\"\nTulis paragraf tentang RAG\n\"\"\""), "{a}");
    }

    #[test]
    fn kueri_dibersihkan() {
        assert_eq!(clean_query("federated learning healthcare privacy").as_deref(), Some("federated learning healthcare privacy"));
        assert_eq!(clean_query("\n\"Query: green AI energy efficiency deep learning.\"").as_deref(), Some("green AI energy efficiency deep learning"));
        assert_eq!(clean_query("**short-term load forecasting**").as_deref(), Some("short-term load forecasting"));
        assert_eq!(clean_query("   "), None);
        assert_eq!(clean_query(&"kata ".repeat(30)), None);
        // Kata bukan topik dibuang, maks. 10 kata (keluaran asli qwen3.5:9b, E16).
        assert_eq!(clean_query("retrieval augmented generation scientific article introduction citations references").as_deref(), Some("retrieval augmented generation"));
        assert_eq!(clean_query("a b c d e f g h i j k l").as_deref(), Some("a b c d e f g h i j"));
        assert_eq!(clean_query("DOI references"), None);
    }
}
