//! Metrik lokal per giliran (`metrics.jsonl` di folder state llmy): angka saja, tanpa isi
//! percakapan, nama file, atau path. Untuk melihat pola kegagalan pemakaian nyata.
//! `LLMY_METRICS=off` mematikan; `llmy stats` meringkas.

use crate::sys;
use serde_json::{Value, json};
use std::io::Write;
use std::path::PathBuf;
use std::time::Instant;

#[derive(Default)]
pub struct Turn {
    pub steps: u32,
    pub tool_fail: u32,
    pub check_pass: u32,
    pub check_fail: u32,
    pub gate_pass: u32,
    pub gate_fail: u32,
    pub subagents: u32,
    pub repaired_args: u32,
    pub loose_edits: u32,
    /// Peringatan penjaga antarmuka dan siklus panggilan (E13).
    pub iface_warn: u32,
    pub iface_block: u32,
    /// Tulisan .bib yang ditolak/dikembalikan karena entrinya bukan dari registry (`bib.rs`).
    pub bib_block: u32,
    /// Peninjau (`review.rs`): panggilan yang menjawab, dan yang mengembalikan masalah ke model utama.
    pub review: u32,
    /// Kunci \\cite di naskah yang tidak ada di .bib (`Agent::cite_gate`).
    pub cite_missing: u32,
    /// Entri .bib yang dibaca/ditulis lewat tool dan belum terverifikasi ke registry (`Agent::bib_audit`).
    pub bib_unverified: u32,
    pub review_revise: u32,
    pub cycles: u32,
    /// Kenaikan effort otomatis (`--effort auto`, E19).
    pub effort_up: u32,
    /// Pertanyaan klarifikasi (tool `ask`) dan yang dijawab dengan ketikan sendiri.
    pub ask: u32,
    pub ask_text: u32,
    /// Tool `skill` (Agent Skills) yang berhasil.
    pub skill: u32,
    /// `read` ulang yang dijawab "tidak berubah" atau dengan diff saja.
    pub reread_same: u32,
    pub reread_diff: u32,
    /// Kembali ke snapshot git dengan uji lulus terbanyak.
    pub restored: u32,
    /// Panggilan tool `script` (codemod).
    pub scripts: u32,
    /// Gerbang sumber: DOI yang diperiksa, yang tidak terdaftar atau judulnya beda (akhir), dan umpan balik ke model.
    pub dois: u32,
    pub dois_bad: u32,
    pub source_fail: u32,
    /// Gerbang dasar: butir jawaban yang tidak ada di hasil pencarian (pemeriksaan terakhir yang gagal), umpan balik ke model.
    pub ground_bad: u32,
    pub ground_fail: u32,
    /// Jumlah panggilan model dan total token yang diproses (masukan + keluaran, semua panggilan).
    pub calls: u32,
    pub tokens_total: u64,
    /// Token masuk (termasuk cache), keluar, dan yang dibaca dari cache prompt, menurut laporan server (naskah A P3).
    pub tok_in: u64,
    pub tok_out: u64,
    pub tok_cache: u64,
    /// Mode `LLMY_SUMBER=tegakkan`: DOI yang dibuang llmy dari jawaban/berkas.
    pub src_removed: u32,
    /// Penjaga `.bib`: entri ketikan yang diganti llmy dengan entri resmi registry.
    pub bib_resolved: u32,
    /// Rekaman OpenAlex dari pencarian sebelum menulis (`pracari`, E16).
    pub pracari: u32,
    /// Tool yang ditolak (izin tidak ada di -p, ditolak pengguna, atau `--deny-bash`) dan gerbang `--gate-cmd` yang gagal.
    pub denied: u32,
    pub gate_cmd_fail: u32,
    pub start: Option<Instant>,
}

impl Turn {
    /// Satu panggilan model. Bila `LLMY_METRICS_LIVE=<berkas>`, angka giliran ini ditulis ulang ke berkas itu sesudah setiap panggilan:
    /// jalan yang dihentikan dari luar (timeout eksperimen, B0: E12 kehilangan metrik timeout) tetap punya metrik.
    pub fn count(&mut self, tokens: u64, u: crate::provider::Usage) {
        self.calls += 1;
        self.tokens_total += tokens;
        self.tok_in += u.input;
        self.tok_out += u.output;
        self.tok_cache += u.cache;
        live(self);
    }
}

/// Angka per giliran (tanpa isi): dipakai `write` dan `live`.
fn counters(t: &Turn) -> Value {
    let mut v = json!({
        "steps": t.steps, "tool_fail": t.tool_fail, "check_pass": t.check_pass, "check_fail": t.check_fail,
        "gate_pass": t.gate_pass, "gate_fail": t.gate_fail, "subagents": t.subagents,
        "repaired_args": t.repaired_args, "loose_edits": t.loose_edits, "iface_warn": t.iface_warn, "iface_block": t.iface_block, "bib_block": t.bib_block, "review": t.review, "cite_missing": t.cite_missing, "bib_unverified": t.bib_unverified, "review_revise": t.review_revise, "cycles": t.cycles, "effort_up": t.effort_up, "ask": t.ask, "ask_text": t.ask_text, "skill": t.skill, "reread_same": t.reread_same, "reread_diff": t.reread_diff, "restored": t.restored, "scripts": t.scripts, "dois": t.dois, "dois_bad": t.dois_bad, "source_fail": t.source_fail, "ground_bad": t.ground_bad, "ground_fail": t.ground_fail, "calls": t.calls, "tokens_total": t.tokens_total, "pracari": t.pracari,
    });
    // json! dibatasi kedalaman rekursi makronya: kolom baru ditambahkan di luar.
    v["denied"] = t.denied.into();
    v["gate_cmd_fail"] = t.gate_cmd_fail.into();
    v["tok_in"] = t.tok_in.into();
    v["tok_out"] = t.tok_out.into();
    v["tok_cache"] = t.tok_cache.into();
    v["src_removed"] = t.src_removed.into();
    v["bib_resolved"] = t.bib_resolved.into();
    v
}

/// `LLMY_METRICS_LIVE`: angka sementara giliran berjalan, ditulis atomik (berkas sementara lalu rename). Tidak bergantung `LLMY_METRICS`.
pub fn live(t: &Turn) {
    let Some(p) = crate::provider::env("LLMY_METRICS_LIVE").filter(|p| !p.is_empty()) else { return };
    let mut v = counters(t);
    v["secs"] = ((t.start.map_or(0.0, |s| s.elapsed().as_secs_f64()) * 10.0).round() / 10.0).into();
    v["partial"] = true.into();
    let tmp = format!("{p}.tmp-{}", std::process::id());
    if std::fs::write(&tmp, v.to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, &p);
    }
}

pub fn file() -> Option<PathBuf> {
    sys::state_dir().map(|d| d.join("metrics.jsonl"))
}

pub fn enabled() -> bool {
    crate::provider::env("LLMY_METRICS").is_none_or(|v| v != "off")
}

/// Tulis satu baris. Gagal menulis tidak mengganggu kerja.
pub fn write(t: &Turn, model: &str, flow: &str, end: &str, tokens: u64) {
    if !enabled() {
        return;
    }
    let Some(f) = file() else { return };
    if let Some(d) = f.parent() {
        let _ = sys::private_dir(d);
    }
    let secs = t.start.map_or(0.0, |s| s.elapsed().as_secs_f64());
    let mut v = counters(t);
    v["t"] = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()).into();
    v["v"] = crate::VERSION.into();
    v["model"] = model.into();
    v["flow"] = flow.into();
    v["end"] = end.into();
    v["secs"] = ((secs * 10.0).round() / 10.0).into();
    v["tokens"] = tokens.into();
    let open = std::fs::OpenOptions::new().create(true).append(true).open(&f);
    if let Ok(mut h) = open {
        let _ = writeln!(h, "{v}");
    }
}

/// Ringkasan baris metrik terakhir (untuk `llmy lapor`): model, akhir, langkah, tool gagal, versi.
pub fn last_line() -> Option<String> {
    let text = std::fs::read_to_string(file()?).ok()?;
    let v: serde_json::Value = text.lines().rev().filter_map(|l| serde_json::from_str::<Value>(l).ok()).find(|v| v["flow"] != "belajar")?;
    Some(format!("{} {} langkah={} tool_gagal={} uji_gagal={} v{}", v["model"].as_str().unwrap_or("?"), v["end"].as_str().unwrap_or("?"),
        v["steps"], v["tool_fail"], v["gate_fail"], v["v"].as_str().unwrap_or("?")))
}

/// `llmy stats`: ringkasan per model.
pub fn cli() -> i32 {
    let Some(f) = file() else {
        eprintln!("llmy stats: folder state tidak ditemukan");
        return 2;
    };
    let rows: Vec<Value> = std::fs::read_to_string(&f).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    if rows.is_empty() {
        println!("Belum ada metrik ({}).{}", f.display(), if enabled() { "" } else { " LLMY_METRICS=off." });
        return 0;
    }
    // Tinjauan skill (`belajar.rs`) bukan giliran pengguna: dihitung terpisah.
    let (learn, rows): (Vec<Value>, Vec<Value>) = rows.into_iter().partition(|r| r["flow"] == "belajar");
    let mut models: Vec<String> = rows.iter().filter_map(|r| r["model"].as_str().map(String::from)).collect();
    models.sort();
    models.dedup();
    println!("{:<34} {:>6} {:>7} {:>7} {:>9} {:>9} {:>8}", "model", "giliran", "selesai", "langkah", "tool gagal", "cek gagal", "uji gagal");
    for m in models {
        let r: Vec<&Value> = rows.iter().filter(|r| r["model"] == m.as_str()).collect();
        let n = r.len() as f64;
        let sum = |k: &str| r.iter().map(|x| x[k].as_f64().unwrap_or(0.0)).sum::<f64>();
        let done = r.iter().filter(|x| x["end"] == "Done").count();
        println!("{:<34} {:>6} {:>6.0}% {:>7.1} {:>9.1} {:>9.1} {:>8.1}", m.chars().take(34).collect::<String>(), r.len(),
            100.0 * done as f64 / n, sum("steps") / n, sum("tool_fail") / n, sum("check_fail") / n, sum("gate_fail") / n);
    }
    // Effort otomatis (`--effort auto`): giliran yang naik dan selesainya, dibanding giliran tanpa kenaikan (laporan pemakaian nyata, E19).
    let up: Vec<&Value> = rows.iter().filter(|r| r["effort_up"].as_u64().unwrap_or(0) > 0).collect();
    if !up.is_empty() {
        let done = |v: &[&Value]| if v.is_empty() { 0.0 } else { 100.0 * v.iter().filter(|x| x["end"] == "Done").count() as f64 / v.len() as f64 };
        let rest: Vec<&Value> = rows.iter().filter(|r| r["effort_up"].as_u64().unwrap_or(0) == 0).collect();
        let n: u64 = up.iter().map(|r| r["effort_up"].as_u64().unwrap_or(0)).sum();
        println!("\nEffort otomatis: {} giliran naik ({n} kenaikan), selesai {:.0}%; giliran lain selesai {:.0}%.", up.len(), done(&up), done(&rest));
    }
    if !learn.is_empty() {
        let n = |e: &str| learn.iter().filter(|r| r["end"] == e).count();
        let tok: u64 = learn.iter().map(|r| r["tokens_total"].as_u64().unwrap_or(0)).sum();
        println!("\nSkill: {} tinjauan sesi ({tok} token), {} usulan, {} disimpan, {} ditolak pengguna.", n("Usul") + n("Kosong") + n("Galat"), n("Usul"), n("Disimpan"), n("Ditolak"));
    }
    println!("\n{} giliran tercatat di {}", rows.len(), f.display());
    0
}
