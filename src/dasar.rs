//! Gerbang dasar (2026-12-03, usul pengguna): jawaban untuk permintaan berita atau hal terkini harus berasal dari hasil
//! tool giliran itu. Gejala (qwen3.5:9b, "bantu saya untuk mencari di internet trend berita terkini"): SearXNG memberi
//! 1 hasil, model tetap menulis belasan "tren" umum (Pilpres, inflasi, UMKM) yang tidak ada di hasil. Peristiwa terkini
//! tidak mungkin dari ingatan model, jadi butir jawaban yang tidak ditemukan di hasil tool adalah karangan.
//!
//! - Hanya bila permintaan tentang hal terkini (`current`) dan giliran itu memakai tool pencarian.
//! - Butir = baris daftar (`-`, `*`, `1.`) atau baris tabel. Butir berdasar bila >= 40% kata isinya (6 huruf pertama) ada
//!   di hasil tool, atau satu nama/angka/akronimnya ada di sana. Kata yang juga ada di permintaan tidak dihitung bukti.
//! - Gagal bila >= 3 butir tidak berdasar dan itu >= separuh butir: dikembalikan ke model sekali, lalu ditandai.
//! - `LLMY_DASAR=on|tandai|off` (bawaan on).

use regex_lite::Regex;
use std::collections::HashSet;
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    On,
    Mark,
    Off,
}

impl Mode {
    pub fn from_env() -> Mode {
        match crate::provider::env("LLMY_DASAR").as_deref() {
            Some("off") => Mode::Off,
            Some("tandai") => Mode::Mark,
            _ => Mode::On,
        }
    }
}

/// Permintaan tentang hal terkini: berita, tren, yang terbaru, hari ini.
pub fn current(text: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    crate::web::news_wanted(text)
        || R.get_or_init(|| Regex::new(r"(?i)\b(terbaru|hari ini|minggu ini|bulan ini|latest|today|this week)\b").unwrap()).is_match(text)
}

const STOP: &[&str] = &[
    "yang", "dengan", "untuk", "dari", "pada", "dalam", "atau", "juga", "akan", "telah", "sudah", "adalah", "sebagai", "oleh",
    "karena", "tidak", "lebih", "para", "serta", "antara", "berbagai", "baru", "masih", "bisa", "dapat", "berikut", "beberapa",
    "terkait", "tentang", "hingga", "sejak", "setelah", "banyak", "semua", "menjadi", "saat", "secara", "kini", "sedang",
    "this", "that", "with", "from", "have", "will", "about", "their", "more", "into", "after", "over", "most", "what", "when",
    "which", "they", "been", "were", "also", "than", "some", "such", "these", "those", "there",
];

/// Kata kerja saran di awal butir ("Mengunjungi situs berita", "Use Google News"): saran ke pengguna, bukan klaim peristiwa.
/// Uji asap 2026-12-03: sesudah umpan balik, jawaban jujur berisi daftar saran ikut ditandai.
const ADVICE: &[&str] = &[
    "mengunjungi", "kunjungi", "menggunakan", "gunakan", "mengakses", "akses", "membuka", "buka", "mengikuti", "ikuti", "mencari",
    "cari", "memeriksa", "periksa", "cek", "mengecek", "memantau", "pantau", "berlangganan", "mencoba", "coba", "mengaktifkan",
    "aktifkan", "membaca", "baca", "visit", "use", "check", "open", "follow", "try", "search", "subscribe", "browse", "monitor", "read",
];

fn stem(w: &str) -> String {
    w.chars().take(6).collect()
}

fn words(s: &str) -> impl Iterator<Item = &str> {
    s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty())
}

/// Kata isi (huruf kecil, dipotong 6 huruf) sebuah teks.
pub fn stems(text: &str) -> HashSet<String> {
    words(text).map(|w| stem(&w.to_lowercase())).collect()
}

/// Kalimat pembuka daftar saran, alternatif, atau dugaan penyebab ("saya sarankan Anda:", "Kemungkinan:", "Alternatif yang bisa
/// saya tawarkan:"). W03 (2026-12-03): ketiga penolakan gerbang adalah jawaban jujur berisi daftar seperti itu.
fn advice_lead(line: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(r"(?i)(sarankan|\bsaran\b|anda (bisa|dapat)|\balternatif|kemungkinan|disebabkan|penyebab|\bcara\b|apakah anda|you (can|could|may)|\bsuggest|alternatives?\b|\breasons?\b|\bmight be\b|\bberarti\b|\bthis means\b)").unwrap()
    })
    .is_match(line)
}

/// Butir jawaban: baris daftar bernomor/berpoin dan baris tabel (tanpa baris pertama tiap tabel dan pemisah). Butir di bawah kalimat
/// pembuka saran (`advice_lead`, sampai kalimat biasa berikutnya) tidak dinilai.
pub fn items(answer: &str) -> Vec<String> {
    static R: OnceLock<Regex> = OnceLock::new();
    let r = R.get_or_init(|| Regex::new(r"^(?:\*\*)?(?:[-*•+]|\d{1,2}[.)])\s+").unwrap());
    let mut out = vec![];
    let mut in_table = false;
    let mut advice = false;
    for l in answer.lines() {
        let t = l.trim();
        // "-Kompas, Detik" (tanpa spasi) tetap bagian daftar, bukan kalimat pembuka baru.
        if !t.is_empty() && !t.starts_with(['|', '-', '•', '+']) && r.find(t).is_none() {
            // Subjudul ("**Sumber Berita Terpercaya:**", "## ...") meneruskan kalimat pembuka di atasnya.
            let heading = t.starts_with('#') || (t.starts_with("**") && t.trim_end_matches(':').ends_with("**"));
            advice = advice_lead(t) || (heading && advice);
        }
        if advice {
            continue;
        }
        if t.starts_with('|') {
            let sep = t.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '));
            if in_table && !sep {
                out.push(t.trim_matches('|').replace('|', " · "));
            }
            in_table = true;
            continue;
        }
        in_table = false;
        if let Some(m) = r.find(t) {
            let it = t[m.end()..].replace("**", "").trim().to_string();
            // Judul kelompok ("**1. Politik & Pemerintahan:**"), pertanyaan, dan saran bukan klaim.
            let first = words(&it).next().unwrap_or("").to_lowercase();
            if !it.ends_with(':') && !it.ends_with('?') && !ADVICE.contains(&first.as_str()) {
                out.push(it);
            }
        }
    }
    out
}

/// Some(berdasar) untuk butir dengan >= 3 kata isi di luar kata permintaan; None bila terlalu pendek untuk dinilai.
/// Uji asap 2026-12-03: pilihan topik ("Politik terkini", "Ekonomi global") yang ditawarkan model bukan klaim peristiwa.
pub fn grounded(item: &str, found: &HashSet<String>, request: &HashSet<String>) -> Option<bool> {
    let mut content = HashSet::new();
    let mut anchors = HashSet::new();
    for (i, w) in words(item).enumerate() {
        let low = w.to_lowercase();
        let s = stem(&low);
        if request.contains(&s) || STOP.contains(&low.as_str()) {
            continue;
        }
        let digits = w.chars().filter(char::is_ascii_digit).count();
        let upper = w.chars().next().is_some_and(char::is_uppercase);
        let acronym = w.chars().count() >= 2 && w.chars().all(|c| c.is_uppercase() || c.is_ascii_digit());
        if (upper && i > 0) || acronym || digits >= 2 {
            anchors.insert(s.clone());
        }
        if w.chars().count() >= 4 && digits == 0 {
            content.insert(s);
        }
    }
    if content.union(&anchors).count() < 3 {
        return None;
    }
    if anchors.iter().any(|a| found.contains(a)) {
        return Some(true);
    }
    let hit = content.iter().filter(|w| found.contains(*w)).count();
    Some(!content.is_empty() && hit * 5 >= content.len() * 2)
}

#[derive(Debug, PartialEq)]
pub struct Finding {
    /// Butir yang bisa dinilai.
    pub total: usize,
    /// Butir yang tidak ditemukan di hasil tool.
    pub bad: Vec<String>,
}

impl Finding {
    pub fn failed(&self) -> bool {
        self.bad.len() >= 3 && self.bad.len() * 2 >= self.total
    }
}

/// Nilai jawaban terhadap teks hasil tool giliran itu (`found`) dan permintaan pengguna.
pub fn check(answer: &str, found: &str, request: &str) -> Finding {
    let (f, q) = (stems(found), stems(request));
    let mut total = 0;
    let mut bad = vec![];
    for it in items(answer) {
        match grounded(&it, &f, &q) {
            Some(true) => total += 1,
            Some(false) => {
                total += 1;
                bad.push(it);
            }
            None => {}
        }
    }
    Finding { total, bad }
}

fn short(s: &str) -> String {
    if s.chars().count() > 120 { s.chars().take(120).collect::<String>() + "…" } else { s.to_string() }
}

/// Umpan balik ke model. `hits`: jumlah hasil pencarian giliran itu (None bila tidak diketahui).
pub fn feedback(f: &Finding, hits: Option<usize>, search: &str) -> String {
    let got = hits.map(|n| format!(" (the searches returned {n} results)")).unwrap_or_default();
    let list: Vec<String> = f.bad.iter().take(8).map(|b| format!("- {}", short(b))).collect();
    format!(
        "[llmy grounding check] The user asked for current information, but {} of the {} items in your answer do not appear in any \
         tool result of this turn{got}:\n{}\nCurrent events cannot come from memory. Either search again with different words ({search}), \
         or answer only with what the results say and tell the user the results were thin. Do not list topics that are not in the results.",
        f.bad.len(),
        f.total,
        list.join("\n")
    )
}

/// Tanda untuk pengguna sesudah umpan balik habis.
pub fn warning(f: &Finding) -> String {
    let ex: Vec<String> = f.bad.iter().take(3).map(|b| format!("\"{}\"", short(b))).collect();
    format!(
        "⚠ {} dari {} butir jawaban tidak ditemukan di hasil pencarian giliran ini, kemungkinan dikarang model: {}",
        f.bad.len(),
        f.total,
        ex.join(", ")
    )
}

/// Tanggal hari ini (UTC) sebagai "YYYY-MM-DD" dan tahunnya.
pub fn today() -> (String, i32) {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (y, m, d) = civil(secs as i64 / 86_400);
    (format!("{y:04}-{m:02}-{d:02}"), y)
}

/// Hari sejak 1970-01-01 -> (tahun, bulan, tanggal); algoritme `civil_from_days` Howard Hinnant.
fn civil(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y as i32, m, d)
}

/// Tahun sebelum `year` di kueri pencarian yang tidak disebut pengguna (model kecil menulis tahun dari data latihnya,
/// mis. "tren berita terkini 2024" di akhir 2026). Some(kueri baru, tahun yang dibuang).
/// Permintaan yang jelas meminta yang paling baru (kata terkini/terbaru/hari ini/... dan tanpa tahun lampau): syarat pembatasan
/// Google News ke 7 hari. "Berita politik Maret 2025" adalah permintaan berita, tetapi bukan yang terbaru.
pub fn fresh_wanted(text: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    static Y: OnceLock<Regex> = OnceLock::new();
    let year = today().1;
    R.get_or_init(|| Regex::new(r"(?i)\b(terkini|terbaru|hari ini|minggu ini|sekarang|saat ini|latest|today|this week|breaking|trending|tren|trend)\b").unwrap()).is_match(text)
        && !Y.get_or_init(|| Regex::new(r"\b(19|20)\d\d\b").unwrap()).find_iter(text).any(|m| m.as_str().parse::<i32>().is_ok_and(|y| y < year))
}

/// Kueri Google News untuk hal terkini dibatasi 7 hari terakhir (`when:7d`). Pencarian Google News diurutkan menurut
/// relevansi, bukan tanggal: W04 (glm-4.7-flash) menyajikan berita berumur berbulan-bulan sebagai "hari ini" di 7/24 jawaban.
pub fn recent(query: &str) -> String {
    let q = query.trim();
    if q.is_empty() || q.contains("when:") { q.to_string() } else { format!("{q} when:7d") }
}

pub fn drop_stale_years(query: &str, request: &str, year: i32) -> Option<(String, Vec<String>)> {
    static R: OnceLock<Regex> = OnceLock::new();
    let r = R.get_or_init(|| Regex::new(r"\b(19|20)\d\d\b").unwrap());
    let mut gone = vec![];
    let q = r.replace_all(query, |c: &regex_lite::Captures| {
        let y = &c[0];
        if y.parse::<i32>().is_ok_and(|n| n < year) && !request.contains(y) {
            gone.push(y.to_string());
            String::new()
        } else {
            y.to_string()
        }
    });
    let q = q.split_whitespace().collect::<Vec<_>>().join(" ");
    (!gone.is_empty() && !q.is_empty()).then_some((q, gone))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Hasil SearXNG tiruan (1 hasil) dan jawaban qwen3.5:9b dari uji asap 2026-12-03.
    const TIPIS: &str = "- Hasil tiruan\n  https://contoh.test/\n  dari SearXNG tiruan\n";
    const KARANGAN: &str = "Berikut adalah beberapa topik tren berita yang sedang hangat dibicarakan di Indonesia saat ini:\n\n\
        **1. Politik & Pemerintahan:**\n- Proses persiapan Pilpres dan Pilkada serentak\n- Kebijakan ekonomi baru pemerintah\n\
        - Hubungan diplomatik internasional\n\n**2. Ekonomi & Bisnis:**\n- Inflasi dan stabilitas harga barang\n\
        - Kenaikan upah minimum di berbagai daerah\n- Pertumbuhan sektor UMKM dan startup teknologi\n";
    const REQ: &str = "bantu saya untuk mencari di internet trend berita terkini";

    #[test]
    fn karangan_dari_hasil_tipis_ditandai() {
        let f = check(KARANGAN, TIPIS, REQ);
        assert_eq!(f.total, 5, "{f:?}");
        assert_eq!(f.bad.len(), 5, "{f:?}");
        assert!(f.failed());
        let fb = feedback(&f, Some(1), "searxng");
        assert!(fb.contains("5 of the 5 items") && fb.contains("returned 1 results") && fb.contains("- Kenaikan upah minimum"), "{fb}");
    }

    #[test]
    fn jawaban_dari_hasil_lolos() {
        // RSS Google News asli (2026-12-03) dan ringkasan qwen3.5:9b: diparafrasekan, tetap berdasar.
        let rss = "1. Asrama mahasiswa Papua terbakar, dua korban jiwa dalam kerusuhan — Kompas.com\n\
                   2. Reuni 212, Ferry Juliantono berdoa RI bebas dari makar — detikcom\n\
                   3. Penampakan kereta khusus Kim Jong Un saat kunjungan ke China — CNN Indonesia\n\
                   4. IHSG loyo, asing serbu 10 saham ini — CNBC Indonesia\n\
                   5. Nvidia launches new Blackwell AI chip — Reuters\n";
        let ans = "## Berita Utama\n\n1. **Kasus Papua** - terbakarnya asrama mahasiswa Papua dan korban jiwa di kerusuhan\n\
                   2. **Reuni 212** - Ferry Juliantono berdoanya RI bebas dari makar\n3. **Kim Jong Un** - penampakan kereta khusus\n\
                   - IHSG loyo, asing serbu saham\n- Nvidia meluncurkan chip AI Blackwell\n\n| Topik | Sumber |\n|---|---|\n\
                   | Kerusuhan asrama Papua | Kompas.com |\n";
        let f = check(ans, rss, REQ);
        assert_eq!(f.total, 6, "{f:?}");
        assert!(f.bad.is_empty(), "{f:?}");
        assert!(!f.failed());
    }

    #[test]
    fn ambang_dan_butir() {
        // Dua butir karangan dari lima: belum gagal; tiga dari lima: gagal.
        let found = "Alpha merger Bravo, Charlie banjir Delta, Echo pemilu Foxtrot";
        let ok = ["Alpha merger dengan Bravo", "Charlie dilanda banjir", "Echo menggelar pemilu"];
        let ngarang = ["Kenaikan harga cabai rawit", "Penurunan suku bunga acuan", "Lonjakan pengguna kendaraan listrik"];
        let jawab = |n: usize| ok.iter().chain(ngarang.iter().take(n)).map(|x| format!("- {x}\n")).collect::<String>();
        assert!(!check(&jawab(2), found, "berita").failed());
        assert!(check(&jawab(3), found, "berita").failed());
        let saran = "- Membuka situs berita langsung di browser Anda\n- Mengakses media sosial untuk tren topik terkini\n\
                     - Menggunakan aplikasi news aggregator\n- Mencari berita tentang topik spesifik tertentu?\n- Visit Google News\n- Apakah Anda ingin berita olahraga internasional?\n";
        assert!(items(saran).is_empty(), "{:?}", items(saran));
        assert_eq!(items("**1. Politik:**\n* satu dua\n12) tiga empat\n|a|b|\n|--|--|\n|c|d|\nbiasa"), vec!["satu dua", "tiga empat", "c · d"]);
        // Butir pendek atau hanya kata permintaan tidak dinilai.
        assert_eq!(grounded("Politik:", &stems(""), &stems("")), None);
        assert_eq!(grounded("Politik terkini", &stems(""), &stems("")), None);
        assert_eq!(grounded("Hubungan diplomatik internasional", &stems(""), &stems("")), Some(false));
        assert_eq!(grounded("berita terkini Indonesia", &stems(""), &stems("berita terkini Indonesia")), None);
    }

    #[test]
    fn daftar_saran_dan_penyebab_tidak_dinilai() {
        // Tiga penolakan gerbang di W03 (jawaban jujur, hasil tool hanya jadwal KRL).
        let krl = "- Jadwal KRL Commuter Line Hari Ini\n  https://commuterline.id/jadwal\n";
        let jujur = "Saya mengalami kesulitan mendapatkan berita terkini.\n\nIni kemungkinan disebabkan oleh:\n\
            1. Batasan pada instance SearXNG yang digunakan\n2. Query yang terlalu spesifik dengan tanggal\n3. Mungkin ada filter yang terlalu ketat\n\n\
            **Alternatif**, Anda bisa:\n\n1. **Mengunjungi langsung situs berita online** seperti:\n   - Detik.com\n   - Tempo.co breaking news terbaru\n\n\
            2. **Mencari trending topic di media sosial** (Twitter/X, TikTok, Instagram)\n\
            3. **Jika Anda punya URL tertentu**, saya bisa membantu mengekstrak informasi dari website berita tersebut\n\n\
            Untuk mendapatkan berita trending terkini, saya sarankan Anda:\n- Twitter/X dengan hashtag Indonesia Trending\n\
            - Instagram Explore page populer\n- TikTok untuk konten viral\n\nBerikut beberapa cara Anda bisa mengikuti tren berita:\n\n\
            **Sumber Berita Terpercaya:**\n- CNN, BBC, Reuters untuk berita global\n-Kompas, Detik, Antara untuk berita Indonesia\n- TechCrunch untuk teknologi terbaru\n\
            - Bloomberg untuk ekonomi dan bisnis\n\nIni berarti:\n- Searxng adalah versi simulasi untuk tujuan pembelajaran\n\
            - Tidak ada koneksi ke mesin pencari berita asli\n- Saya tidak bisa mengambil berita terkini dari internet\n";
        let f = check(jujur, krl, REQ);
        assert_eq!(f.total, 0, "{f:?}");
        // Daftar karangan sesudah pengakuan tetap dinilai (uji asap: "Namun saya bisa memberikan informasi umum ...").
        let ngarang = String::from("SearXNG hanya mengembalikan hasil tiruan. Namun saya bisa memberikan informasi umum tentang tren berita terkini:\n\n\
            **Tren Berita Terkini Umum:**\n\n1. **Ekonomi & Keuangan**\n   - Inflasi dan stabilitas harga\n   - Pasar modal dan IHSG\n\
            - Suku bunga bank sentral\n   - Kondisi ekonomi global\n\nUntuk berita mutakhir, saya sarankan:\n- Mengunjungi situs berita\n");
        let f = check(&ngarang, krl, REQ);
        assert!(f.failed() && f.bad.len() == 4, "{f:?}");
    }

    /// Putar ulang jawaban nyata: `LLMY_DASAR_PUTAR=<jsonl {id, answer, found, request}> cargo test putar_ulang -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn putar_ulang() {
        let Ok(p) = std::env::var("LLMY_DASAR_PUTAR") else { return };
        for l in std::fs::read_to_string(p).unwrap().lines() {
            let v: serde_json::Value = serde_json::from_str(l).unwrap();
            let f = check(v["answer"].as_str().unwrap(), v["found"].as_str().unwrap(), v["request"].as_str().unwrap());
            println!("{} total={} bad={} gagal={} {:?}", v["id"].as_str().unwrap(), f.total, f.bad.len(), f.failed(), f.bad);
        }
    }

    #[test]
    fn berita_terkini_tujuh_hari() {
        assert!(fresh_wanted("bantu saya mencari di internet trend berita terkini") && fresh_wanted("apa berita hari ini?"));
        assert!(!fresh_wanted("berita politik bulan Maret 2025") && !fresh_wanted("berita terkini 2019") && !fresh_wanted("berita tentang banjir"));
        assert_eq!(recent("berita terkini"), "berita terkini when:7d");
        assert_eq!(recent("x when:1d"), "x when:1d");
        assert_eq!(recent("  "), "");
    }

    #[test]
    fn tahun_basi_dibuang() {
        assert_eq!(drop_stale_years("tren berita terkini 2024 Indonesia", REQ, 2026), Some(("tren berita terkini Indonesia".into(), vec!["2024".into()])));
        assert_eq!(drop_stale_years("berita 2026", REQ, 2026), None);
        assert_eq!(drop_stale_years("hasil pemilu 2024 terbaru", "berita pemilu 2024 terbaru", 2026), None);
        assert_eq!(drop_stale_years("2025", REQ, 2026), None);
        assert!(current(REQ) && current("versi terbaru tokio") && !current("perbaiki bug di main.rs"));
        assert!(!current("halo, apa kabar?") && !current("beri kabar kalau selesai") && current("apa kabar terkini soal KRL") && current("kabar pasar saham"));
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(20_425), (2025, 12, 3));
        assert_eq!(civil(11_016), (2000, 2, 29));
        assert!(today().1 >= 2026);
    }
}
