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
read. Do not add explanations, summaries, or anything that is not in the image.";

/// Model vision gratis untuk `auto`, urut recall kata salinan halaman artikel (W07/W07b, 10 halaman), lalu waktu. Semua juga membaca
/// gambar uji "KODE-73519" (`scripts/uji-visi-provider.py`, 2026-12-05). Dikeluarkan: Cohere command-a-vision dan aya-vision (angka
/// yang tidak ada di halaman > 10%), Z.ai glm-4.6v-flash (429 di 20/20 panggilan). Kilo memakai model yang sama dengan OpenRouter
/// (tidak diukur W07).
pub const TESTED: [(&str, &str); 6] = [
    ("gemini", "gemini-flash-latest"),
    ("nvidia", "nvidia/nemotron-3.5-super-vl-120b-a12b"),
    ("gemini", "gemma-4-26b-a4b-it"),
    ("openrouter", "nvidia/nemotron-3.5-super-vl:free"),
    ("cloudflare", "@cf/meta/llama-4-scout-17b-16e-instruct"),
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

/// Spesifikasi model pembantu menurut pilihan pengguna.
pub fn specs(choice: &str, main: Option<&Provider>) -> Vec<String> {
    match choice.trim() {
        "off" => vec![],
        "" | "lokal" | "local" => local(main),
        "auto" => {
            let mut v = local(main);
            v.extend(remote());
            v
        }
        s => crate::review::split(s),
    }
}

/// Salin satu gambar dengan model pembantu `p`. `what` menjelaskan asal gambar (mis. "Page 3 of artikel.pdf").
pub fn transcribe(p: &mut Provider, image: &str, what: &str, cancel: &Cancel) -> Result<(String, u64), String> {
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
    Ok((t.to_string(), r.tokens))
}

/// Cache salinan di folder state (gambar sama + model sama -> salinan sama; halaman PDF dirender deterministik).
pub fn cache_file(image: &str, label: &str) -> Option<std::path::PathBuf> {
    let slug: String = label.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    crate::pdf::cache_dir().map(|d| d.join(format!("mata-{:016x}-{}-{slug}.txt", crate::sys::fnv(image.as_bytes()), image.len())))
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
        let a = cache_file("QUJD", "zai/glm-4.6v-flash").unwrap();
        assert!(a.to_string_lossy().ends_with("-4-zai_glm_4_6v_flash.txt"));
    }
}
