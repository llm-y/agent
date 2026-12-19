//! Model vision pembantu ("mata", 2026-12-05, usul pengguna): model utama yang hanya teks tetap memegang loop; bila tool butuh
//! melihat gambar (halaman PDF hasil scan, `pdf image=N`, file gambar), kode llmy mengirim gambarnya ke model vision lain dengan
//! instruksi tetap (salin teks, tabel jadi Markdown, grafik dideskripsikan), dan hasilnya kembali sebagai teks hasil tool dengan
//! penanda. Pola sama dengan `--sub`/`--review`: model kedua dipanggil kode, riwayat tidak campur.
//! Pilihan: `--vision`, `LLMY_VISION_MODEL`, `/vision`, api.json `vision`. Bawaan `lokal` (model vision Ollama di komputer ini,
//! gambar tidak keluar); `auto` = lokal lalu provider gratis berkunci yang modelnya teruji; daftar `profil/model,...`; `off`.

use crate::cancel::Cancel;
use crate::provider::{Kind, Mode, Provider};
use serde_json::{Value, json};

pub const SYS: &str = "You transcribe one image for another AI model that cannot see images. Copy all text exactly as written, in reading \
order (columns left to right, top to bottom). Write tables as Markdown tables with every cell. Write formulas in LaTeX. For charts and \
figures, give the type, axis labels and units, legend, the values you can read, and the trend. Write [unreadable] for text you cannot \
read. Do not add explanations, summaries, or anything that is not in the image. If the request asks a question about the image, first \
describe in full detail the part of the image that the question is about, then transcribe the rest.";

/// Model vision gratis untuk `auto`, urut recall kata salinan halaman artikel (W07/W07b, 10 halaman), lalu waktu. Semua juga membaca
/// gambar uji "KODE-73519" (`scripts/uji-visi-provider.py`, 2026-12-05). Dikeluarkan: Cohere command-a-vision dan aya-vision (angka
/// yang tidak ada di halaman > 10%), Z.ai glm-4.6v-flash (429 di 20/20 panggilan). Kilo memakai model yang sama dengan OpenRouter
/// (tidak diukur W07).
/// W08: Gemini Flash habis kuota harian tier gratis (+-20 permintaan) di tengah 24 salinan -> dipindah ke belakang; Nemotron VL NVIDIA
/// sama akuratnya (W07 0,97; W08 11/11 tanpa soal yang salah) dan 8-9 dtk per gambar.
pub const TESTED: [(&str, &str); 6] = [
    ("nvidia", "nvidia/nemotron-3.5-super-vl-120b-a12b"),
    ("openrouter", "nvidia/nemotron-3.5-super-vl:free"),
    ("gemini", "gemma-4-26b-a4b-it"),
    ("cloudflare", "@cf/meta/llama-4-scout-17b-16e-instruct"),
    ("gemini", "gemini-flash-latest"),
    ("kilo", "nvidia/nemotron-3.5-super-vl:free"),
];

/// W07 (10 halaman artikel): qwen3.5:9b recall kata 0,89, angka 0,91; gemma4:12b recall 0,24 dengan 34% angka yang tidak ada di
/// halaman (mengarang nama penulis dan kalimat) -> tidak dipilih otomatis (tetap bisa diminta: `--vision ollama/gemma4:12b`).
const LOCAL_GOOD: [&str; 1] = ["qwen3.5"];
const LOCAL_BAD: [&str; 1] = ["gemma4:12b"];

/// Urutan model vision lokal: yang terukur baik dulu, yang terukur mengarang dibuang.
fn rank_local(mut v: Vec<String>) -> Vec<String> {
    v.retain(|m| !LOCAL_BAD.iter().any(|b| m.trim_start_matches("ollama/") == *b));
    v.sort_by_key(|m| !LOCAL_GOOD.iter().any(|g| m.contains(g)));
    v
}

/// Model vision di Ollama yang sedang dipakai/bawaan (kemampuan "vision" dari `/api/show`), paling banyak 2.
fn local(base: Option<&Provider>) -> Vec<String> {
    let spec = "ollama/_".to_string();
    let Ok(mut p) = Provider::with_options(&spec, base.filter(|b| b.kind == Kind::Ollama).map(|b| b.base.clone()), None, None, Default::default())
    else {
        return vec![];
    };
    let Ok(models) = p.models(&Cancel::default()) else { return vec![] };
    let mut out = vec![];
    for m in models.iter().filter(|m| !m.contains("embed") && !m.starts_with("bge")).take(12) {
        p.model = m.clone();
        if p.vision() {
            out.push(format!("ollama/{m}"));
        }
    }
    rank_local(out).into_iter().take(2).collect()
}

/// Provider gratis yang kuncinya ada (atau tanpa kunci), dengan model vision teruji.
fn remote() -> Vec<String> {
    let cfg = crate::api::Config::load();
    TESTED.iter().filter(|(prov, _)| {
        let Some(f) = crate::setup::find(prov) else { return false };
        f.keyless || cfg.providers.get(*prov).is_some_and(|p| p.key.is_some()) || f.env.iter().any(|e| crate::provider::env(e).is_some())
    }).map(|(p, m)| format!("{p}/{m}")).take(4).collect()
}

/// Model vision di provider berkunci yang tidak ada di `TESTED` (mis. hanya kunci Groq): daftar model provider, disaring menurut nama
/// (`provider::vision_name`). Cohere, Z.ai, dan BigModel tidak dipakai (W07: angka karangan, atau selalu 429).
fn discover() -> Vec<String> {
    let cfg = crate::api::Config::load();
    let mut out = vec![];
    for f in crate::setup::FREE.iter().filter(|f| !matches!(f.name, "cohere" | "zai" | "bigmodel" | "deepseek")) {
        let has = cfg.providers.get(f.name).is_some_and(|p| p.key.is_some()) || f.env.iter().any(|e| crate::provider::env(e).is_some());
        if !has || TESTED.iter().any(|(p, _)| *p == f.name) {
            continue;
        }
        let Ok(p) = Provider::with_options(&format!("{}/_", f.name), None, None, None, Default::default()) else { continue };
        let Ok(models) = p.models(&Cancel::default()) else { continue };
        out.extend(models.into_iter().filter(|m| crate::provider::vision_name(m)).take(1).map(|m| format!("{}/{m}", f.name)));
        if out.len() >= 2 {
            break;
        }
    }
    out
}

/// Model vision di internet yang bisa dipakai sekarang: yang teruji (W07) dulu, selain itu hasil penemuan.
pub fn remote_candidates() -> Vec<String> {
    let v = remote();
    if v.is_empty() { discover() } else { v }
}

/// Spesifikasi model pembantu menurut pilihan pengguna.
pub fn specs(choice: &str, main: Option<&Provider>) -> Vec<String> {
    match choice.trim() {
        "off" => vec![],
        // Kosong (bawaan): lokal dulu; bila tidak ada, `Agent::ensure_eyes` bertanya sebelum mengirim ke internet.
        "" | "lokal" | "local" => local(main),
        "auto" => {
            let mut v = local(main);
            v.extend(remote_candidates());
            v
        }
        s => crate::review::split(s),
    }
}

/// Salin satu gambar dengan model pembantu `p`. `what` menjelaskan asal gambar (mis. "Page 3 of artikel.pdf").
pub fn transcribe(p: &mut Provider, image: &str, what: &str, cancel: &Cancel) -> Result<(String, u64, crate::provider::Usage), String> {
    let msgs = vec![json!({"role":"system","content":SYS}), json!({"role":"user","content":format!("{what}. Transcribe it."),"images":[image]})];
    p.temperature = Some(0.0);
    // W07: salinan halaman tabel qwen3.5:9b terpotong di 1.200 token (522 dari 813 kata).
    p.out_cap = Some(4096);
    let r = p.chat(&msgs, &Value::Null, Mode::Summary, cancel, &mut |_| {})?;
    let t = r.content.trim();
    // Thinking yang ikut di teks dibuang.
    let t = t.rfind("</think>").map_or(t, |i| t[i + 8..].trim());
    if t.is_empty() {
        return Err("jawaban kosong".into());
    }
    Ok((t.to_string(), r.tokens, r.usage))
}

/// Cache salinan di folder state (gambar sama + model sama -> salinan sama; halaman PDF dirender deterministik).
pub fn cache_file(image: &str, what: &str, label: &str) -> Option<std::path::PathBuf> {
    let slug: String = label.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    // Pertanyaan berbeda atas gambar yang sama -> salinan berbeda.
    let key = crate::sys::fnv(image.as_bytes()) ^ crate::sys::fnv(what.as_bytes()).rotate_left(1);
    crate::pdf::cache_dir().map(|d| d.join(format!("mata-{key:016x}-{}-{slug}.txt", image.len())))
}

/// `llmy lihat <gambar> [profil/model] [pertanyaan ...]`: salinan satu file gambar oleh model vision (jalur yang sama dengan model
/// pembantu `--vision`), untuk mencoba model dan W08.
pub fn cli(args: &[String]) -> i32 {
    let Some(file) = args.first() else {
        eprintln!("pakai: llmy lihat <gambar> [profil/model] [pertanyaan ...]");
        return 2;
    };
    let (spec, rest) = match args.get(1) {
        Some(m) if m.contains('/') => (Some(m.clone()), &args[2..]),
        _ => (None, &args[1..]),
    };
    let Some(spec) = spec.or_else(|| specs("lokal", None).into_iter().next()) else {
        eprintln!("llmy lihat: tidak ada model vision lokal; beri model: llmy lihat <gambar> <profil/model>");
        return 1;
    };
    let name = std::path::Path::new(file).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    let q = rest.join(" ");
    let what = if q.trim().is_empty() { format!("Image file {name}") } else { format!("Image file {name}. Question about it: {q}") };
    let r = crate::gambar::from_file(std::path::Path::new(file)).and_then(|(img, note)| {
        if !note.is_empty() {
            eprintln!("{name}: {note}");
        }
        let mut p = Provider::with_options(&spec, None, None, None, Default::default())?;
        let t0 = std::time::Instant::now();
        let (t, ..) = transcribe(&mut p, &img, &what, &Cancel::default())?;
        eprintln!("{} · {:.1} dtk", p.label(), t0.elapsed().as_secs_f32());
        Ok(t)
    });
    match r {
        Ok(t) => {
            println!("{t}");
            0
        }
        Err(e) => {
            eprintln!("llmy lihat: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pilihan_mata() {
        assert!(specs("off", None).is_empty());
        assert_eq!(specs("zai/glm-4.6v-flash, ollama/gemma4:12b", None), ["zai/glm-4.6v-flash", "ollama/gemma4:12b"]);
        assert!(TESTED.iter().all(|(p, _)| crate::setup::find(p).is_some()), "provider teruji harus ada di setup::FREE");
        assert_eq!(rank_local(vec!["ollama/gemma4:12b".into(), "ollama/llava:7b".into(), "ollama/qwen3.5:9b".into()]),
                   ["ollama/qwen3.5:9b", "ollama/llava:7b"]);
        let a = cache_file("QUJD", "Image file a.png", "zai/glm-4.6v-flash").unwrap();
        assert!(a.to_string_lossy().ends_with("-4-zai_glm_4_6v_flash.txt"));
        assert_ne!(a, cache_file("QUJD", "Image file a.png. Question about it: berapa port?", "zai/glm-4.6v-flash").unwrap());
    }
}
