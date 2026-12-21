//! Panel aktivitas di UI (pengguna 2026-12-22: sub-agent hanya tampil sebagai satu baris "▶ sub-agent: …" lalu hilang dari
//! pandangan; tidak terlihat berapa yang bekerja, sedang apa, dan berapa job shell yang jalan). Sub-agent yang hidup dicatat di
//! sini (berurutan maupun paralel baca-saja); UI menggambar satu baris per sub-agent dan per job latar (`job::overview`) di atas
//! baris spinner, dan jumlahnya di baris spinner/footer. Hanya angka dan judul tool: tidak ada isi yang dikirim ke mana pun.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

struct Sub {
    id: u64,
    label: String,
    start: Instant,
    steps: usize,
    last: String,
}

static SUBS: Mutex<Vec<Sub>> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(1);

/// Sub-agent yang sedang bekerja; dicatat selama hidup, dihapus saat di-drop (juga saat giliran berhenti di tengah jalan).
pub struct Guard(u64);

impl Guard {
    pub fn id(&self) -> u64 {
        self.0
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        SUBS.lock().unwrap_or_else(|e| e.into_inner()).retain(|s| s.id != self.0);
    }
}

pub fn begin(label: &str) -> Guard {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let label = label.split_whitespace().collect::<Vec<_>>().join(" ");
    SUBS.lock().unwrap_or_else(|e| e.into_inner()).push(Sub { id, label, start: Instant::now(), steps: 0, last: String::new() });
    Guard(id)
}

/// Satu tool dipanggil sub-agent `id` (judul tool seperti di log).
pub fn step(id: u64, title: &str) {
    let mut g = SUBS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = g.iter_mut().find(|s| s.id == id) {
        s.steps += 1;
        s.last = title.split_whitespace().collect::<Vec<_>>().join(" ");
    }
}

/// (label, detik berjalan, langkah, tool terakhir).
pub fn subs() -> Vec<(String, u64, usize, String)> {
    SUBS.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|s| (s.label.clone(), s.start.elapsed().as_secs(), s.steps, s.last.clone())).collect()
}

/// Lama berjalan, kasar: di bawah semenit tidak ditulis, supaya panel tidak berubah tiap detik (tiap perubahan = gambar ulang).
fn coarse(secs: u64) -> String {
    match secs {
        s if s < 60 => String::new(),
        s if s < 3600 => format!(" · {} mnt", s / 60),
        s => format!(" · {} jam {} mnt", s / 3600, s / 60 % 60),
    }
}

/// Baris panel: sub-agent dulu, lalu job latar `(nomor, perintah, detik, baris keluaran terakhir)`; maks. `max` baris,
/// sisanya "+N lagi". Teks belum disanitasi.
pub fn rows(subs: &[(String, u64, usize, String)], jobs: &[(u32, String, u64, String)], max: usize) -> Vec<String> {
    let mut v: Vec<String> = subs.iter().map(|(label, secs, steps, last)| {
        let last = if last.is_empty() { String::new() } else { format!(" · {last}") };
        format!("  ▸ {label}{} · {steps} langkah{last}", coarse(*secs))
    }).collect();
    v.extend(jobs.iter().map(|(id, cmd, secs, line)| {
        let cmd = cmd.split_whitespace().collect::<Vec<_>>().join(" ");
        let line = if line.is_empty() { String::new() } else { format!(" · {line}") };
        format!("  ▸ job {id}: {cmd}{}{line}", coarse(*secs))
    }));
    if v.len() > max {
        let more = v.len() - max + 1;
        v.truncate(max - 1);
        v.push(format!("  … +{more} lagi"));
    }
    v
}

/// Ringkasan untuk baris spinner/footer: " · 2 sub-agent · 1 job".
pub fn counts(subs: usize, jobs: usize) -> String {
    let mut s = String::new();
    if subs > 0 {
        s += &format!(" · {subs} sub-agent");
    }
    if jobs > 0 {
        s += &format!(" · {jobs} job");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_sub_agent_dan_job() {
        let subs = vec![
            ("sub-agent: Buat 3 skill".to_string(), 130, 14, "write .agents/skills/x/SKILL.md".to_string()),
            ("sub-agent 2/3 (baca): Cari foo".to_string(), 12, 0, String::new()),
        ];
        let jobs = vec![(3, "cargo  build\n--release".to_string(), 250, "Compiling serde".to_string())];
        assert_eq!(rows(&subs, &jobs, 6), [
            "  ▸ sub-agent: Buat 3 skill · 2 mnt · 14 langkah · write .agents/skills/x/SKILL.md",
            "  ▸ sub-agent 2/3 (baca): Cari foo · 0 langkah",
            "  ▸ job 3: cargo build --release · 4 mnt · Compiling serde",
        ]);
        // Terlalu banyak: baris terakhir jadi "+N lagi", total tetap max.
        let many: Vec<_> = (0..5).map(|i| (format!("sub-agent {i}"), 0, 1, String::new())).collect();
        let r = rows(&many, &jobs, 4);
        assert_eq!(r.len(), 4);
        assert_eq!(r[3], "  … +3 lagi");
        assert_eq!(counts(2, 1), " · 2 sub-agent · 1 job");
        assert_eq!(counts(0, 0), "");
        assert_eq!(coarse(3700), " · 1 jam 1 mnt");
    }

    #[test]
    fn sub_agent_tercatat_selama_hidup() {
        let g = begin("sub-agent:   uji\ncatat");
        step(g.id(), "read  a.rs");
        step(g.id(), "grep foo");
        let mine = |l: &[(String, u64, usize, String)]| l.iter().find(|s| s.0 == "sub-agent: uji catat").cloned();
        assert_eq!(mine(&subs()).map(|s| (s.2, s.3)), Some((2, "grep foo".to_string())));
        drop(g);
        assert!(mine(&subs()).is_none());
    }
}
