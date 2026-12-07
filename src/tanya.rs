//! Pertanyaan pilihan yang ditulis model sebagai teks (W10: qwen3.5:9b bertanya lewat teks dengan daftar bernomor pada 13/18
//! permintaan ambigu dan tidak pernah memanggil tool `ask`). Bila giliran selesai tanpa mengubah file dan jawaban akhirnya pertanyaan
//! dengan 2-6 pilihan bernomor, UI menampilkan pilihan itu sebagai menu (`setup::question_menu`); pilihan dikirim sebagai pesan berikutnya.
//! Diputuskan kode dari teks, bukan oleh model. Salah tangkap cukup Esc.

/// `LLMY_TANYA=off` mematikan menu dari teks.
pub fn on() -> bool {
    crate::provider::env("LLMY_TANYA").is_none_or(|v| v != "off")
}

/// Penanda butir: nomor (`1.`, `1)`) atau `-`/`*`/`•`. Hasil: (indentasi, nomor bila bernomor, isi).
fn marker(l: &str) -> Option<(usize, Option<usize>, String)> {
    let ind = l.len() - l.trim_start().len();
    let t = l.trim_start();
    if let Some(r) = t.strip_prefix(['-', '*', '•']) {
        return r.starts_with(' ').then(|| (ind, None, r.trim().to_string()));
    }
    let d: String = t.chars().take_while(char::is_ascii_digit).collect();
    let r = t[d.len()..].strip_prefix(['.', ')'])?;
    (!d.is_empty() && r.starts_with(' ')).then(|| (ind, d.parse().ok(), r.trim().to_string()))
}

/// Butir berupa pertanyaan terbuka ("Apa yang dipindahkan?", "Ke folder mana?"), bukan pilihan.
fn open_question(s: &str) -> bool {
    let s = s.replace("**", "").to_lowercase();
    let w: Vec<&str> = s.split(|c: char| !c.is_alphanumeric()).filter(|x| !x.is_empty()).take(4).collect();
    let qw = ["apa", "apakah", "mana", "bagaimana", "berapa", "kapan", "siapa", "mengapa", "kenapa", "what", "which", "where", "how", "when", "who", "why"];
    w.iter().any(|x| qw.contains(x))
}

/// (label, keterangan) per pilihan, bila `text` berakhir dengan pertanyaan pilihan.
pub fn parse(text: &str) -> Option<Vec<(String, String)>> {
    if text.contains("```") {
        return None;
    }
    let lines: Vec<&str> = text.lines().collect();
    // Blok daftar terakhir: dari baris daftar terakhir ke atas, selama baris kosong, butir, atau lanjutan menjorok.
    let last = lines.iter().rposition(|l| marker(l).is_some())?;
    let mut first = last;
    for i in (0..last).rev() {
        let l = lines[i];
        if marker(l).is_some() {
            first = i;
        } else if !(l.trim().is_empty() || l.starts_with([' ', '\t'])) {
            break;
        }
    }
    let mut end = last + 1;
    while end < lines.len() && !lines[end].trim().is_empty() && lines[end].starts_with([' ', '\t']) {
        end += 1;
    }
    let block = &lines[first..end];
    let top = block.iter().filter_map(|l| marker(l)).map(|m| m.0).min()?;
    // Butir tingkat atas; baris lain (sub-butir, lanjutan) jadi keterangan butir sebelumnya.
    let mut items: Vec<(Option<usize>, String, Vec<String>)> = vec![];
    for l in block {
        match marker(l) {
            Some((ind, n, s)) if ind == top => items.push((n, s, vec![])),
            _ if l.trim().is_empty() => {}
            _ => items.last_mut()?.2.push(marker(l).map(|m| m.2).unwrap_or_else(|| l.trim().to_string())),
        }
    }
    let n = items.len();
    let numbered = items[0].0.is_some();
    if !(2..=6).contains(&n)
        || items.iter().enumerate().any(|(k, (num, ..))| if numbered { *num != Some(k + 1) } else { num.is_some() })
    {
        return None;
    }
    let after = lines[end..].join("\n");
    if after.trim().chars().count() > 400 {
        return None;
    }
    let intro = lines[..first].iter().rev().find(|l| !l.trim().is_empty()).map(|l| l.trim()).unwrap_or("");
    let before: Vec<&str> = lines[..first].iter().rev().filter(|l| !l.trim().is_empty()).take(2).copied().collect();
    // Butir tanpa nomor hanya bila diperkenalkan sebagai pertanyaan ("Apakah Anda ingin:").
    if !numbered && !(intro.ends_with(':') || intro.ends_with('?')) {
        return None;
    }
    let q = format!("{}\n{}", before.join("\n"), after).to_lowercase();
    // Pertanyaannya sendiri: pengantar daftar ("Apakah Anda ingin:"), atau penutup sesudahnya ("Pilihan mana yang Anda inginkan?").
    let (il, al) = (intro.to_lowercase(), after.to_lowercase());
    if !(cue(&il) && (il.contains('?') || il.ends_with(':'))) && !(al.contains('?') && cue(&al)) {
        return None;
    }
    if ["ada yang lain", "ada lagi", "bantu lagi", "pertanyaan lain", "ingin ditanyakan", "ada pertanyaan", "anything else", "other question", "any question"].iter().any(|w| q.contains(w)) {
        return None;
    }
    // Daftar pertanyaan terbuka (kuesioner), bukan pilihan.
    if items.iter().filter(|(_, s, _)| open_question(s)).count() * 2 >= n {
        return None;
    }
    let clean = |s: &str| s.replace("**", "").replace('`', "").trim().trim_end_matches([':', '?']).trim().to_string();
    let out: Vec<(String, String)> = items
        .into_iter()
        .map(|(_, s, extra)| {
            let s = clean(&s);
            // "Label: keterangan" / "Label - keterangan".
            let (l, d) = [": ", " — ", " – ", " - "]
                .iter()
                .find_map(|sep| s.split_once(sep).filter(|(l, _)| l.chars().count() <= 60))
                .map(|(l, d)| (l.to_string(), d.to_string()))
                .unwrap_or((s.clone(), String::new()));
            let d = std::iter::once(d).chain(extra.iter().map(|e| clean(e))).filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" ");
            (l.chars().take(80).collect(), d.chars().take(300).collect())
        })
        .collect();
    if out.iter().any(|(l, _)| l.is_empty()) || out.iter().map(|(l, d)| l.len() + d.len()).sum::<usize>() / out.len() > 300 {
        return None;
    }
    Some(out)
}

/// Kata yang menandai pertanyaan memilih/memastikan maksud.
fn cue(q: &str) -> bool {
    ["mana", "pilih", "maksud", "apakah", "ingin", "mau ", "inginkan", "which", "choose", "prefer", "mean", "would you", "do you want", " atau ", "or "]
        .iter()
        .any(|w| q.contains(w))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pertanyaan_teks_jadi_pilihan() {
        // Jawaban qwen3.5:9b asli (W10, A1).
        let t = "Bisa tolong jelaskan konteks lebih spesifik? Apakah ini tentang:\n\n1. **SSH keys** (untuk remote server/Git)?\n2. **GPG keys** (untuk sign/verify)?\n3. **API keys** atau konfigurasi aplikasi lain?\n\nAtau apakah ada file konfigurasi tertentu yang harus saya periksa?";
        let o = parse(t).unwrap();
        assert_eq!(o.len(), 3);
        assert_eq!(o[0].0, "SSH keys (untuk remote server/Git)");
        let t = "Mau yang mana?\n1. Akun GitHub lain: alias Host di ~/.ssh/config\n   key global tetap\n2. Satu repo - core.sshCommand\n";
        assert_eq!(parse(t).unwrap(), vec![("Akun GitHub lain".into(), "alias Host di ~/.ssh/config key global tetap".into()), ("Satu repo".into(), "core.sshCommand".into())]);
        let t = "Apakah Anda ingin:\n1. Menghapus import yang tidak dipakai\n2. Menghapus fungsi lama()";
        assert_eq!(parse(t).unwrap().len(), 2);
    }

    #[test]
    fn butir_dan_kuesioner() {
        // qwen3.5:9b asli (W10 A1): pilihan berupa butir sesudah daftar pertanyaan bernomor.
        let t = "Saya perlu informasi lebih lanjut:\n\n1. **Jenis apa kunci yang Anda pakai?** (SSH key, GPG)\n2. **File konfigurasi mana** yang ada?\n\nApakah Anda ingin:\n\n- Membuat SSH public key kedua untuk Git?\n- Generate RSA/Ed25519 key pair?\n- Atau setting API key lain di konfigurasi?\n\nMohon jelaskan sedikit lebih detail.";
        let o = parse(t).unwrap();
        assert_eq!(o.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["Membuat SSH public key kedua untuk Git", "Generate RSA/Ed25519 key pair", "Atau setting API key lain di konfigurasi"]);
        // Kuesioner: butir pertanyaan terbuka.
        assert!(parse("Saya perlu tahu:\n1. File/folder apa yang ingin dipindahkan?\n2. Ke folder tujuan mana?\n\nBisa jelaskan lebih lanjut?").is_none());
        // Butir tanpa pengantar pertanyaan: ringkasan.
        assert!(parse("Sudah dicek.\n- a.py aman\n- b.py aman\nMau saya lanjutkan?").is_none());
        // Butir pertanyaan tanpa tanda tanya; daftar contoh di bawah pengantar yang bukan pertanyaan.
        assert!(parse("Silakan sebutkan:\n- File/folder mana yang dipindahkan\n- Nama folder tujuan\nMau yang mana?").is_none());
        assert!(parse("2. **Format apa yang diinginkan**?\n\nContoh masalah umum yang bisa saya bantu:\n- Indentasi\n- Baris panjang\n\nSilakan tunjukkan filenya!").is_none());
    }

    #[test]
    fn ringkasan_bukan_pertanyaan() {
        // Daftar langkah yang sudah dikerjakan, penutup basa-basi.
        assert!(parse("Selesai:\n1. Menambah fungsi kali\n2. Menjalankan tes\n\nAda yang bisa saya bantu lagi?").is_none());
        assert!(parse("Langkahnya:\n1. buka file\n2. simpan").is_none());
        assert!(parse("Perubahan:\n1. fungsi kali ditambah\n2. tes lulus\n\nApakah ada yang ingin ditanyakan?").is_none());
        // Satu butir, nomor tidak berurutan, daftar jauh di atas.
        assert!(parse("Mau yang mana?\n1. A").is_none());
        assert!(parse("Pilih yang mana?\n1. A\n3. B").is_none());
        let long = format!("Pilih yang mana?\n1. A\n2. B\n\n{}", "kalimat panjang penjelasan. ".repeat(30));
        assert!(parse(&long).is_none());
        assert!(parse("Yang mana?\n```\n1. a\n2. b\n```").is_none());
    }
}

/// Putar ulang pengurai pada jawaban model asli: `LLMY_TANYA_PUTAR=scratch/w10/hasil.jsonl cargo test putar_tanya -- --ignored --nocapture`.
#[cfg(test)]
mod putar {
    #[test]
    #[ignore]
    fn putar_tanya() {
        let Ok(p) = std::env::var("LLMY_TANYA_PUTAR") else { return };
        let mut n = std::collections::BTreeMap::<String, (u32, u32)>::new();
        for l in std::fs::read_to_string(p).unwrap().lines() {
            let r: serde_json::Value = serde_json::from_str(l).unwrap();
            let out = r["stdout"].as_str().unwrap_or("");
            let hit = super::parse(out);
            let key = format!("{} {}", r["hasil"].as_str().unwrap_or(""), &r["kode"].as_str().unwrap_or("")[..1]);
            let e = n.entry(key).or_default();
            e.0 += 1;
            e.1 += u32::from(hit.is_some());
            if let Some(o) = hit {
                println!("== {} {} {} #{}: {:?}", r["model"], r["lengan"], r["kode"], r["ulangan"], o.iter().map(|x| &x.0).collect::<Vec<_>>());
            }
        }
        for (k, (a, b)) in n {
            println!("{k}: {b}/{a} jadi menu");
        }
    }
}
