//! Peninjau (evaluator–optimizer, 2026-12-04, usul pengguna: memakai kunci API gratis yang banyak). Sesudah model utama
//! memberi jawaban akhir dan semua gerbang deterministik lulus, model lain membaca permintaan pengguna, jawaban, diff file
//! giliran itu, status pemeriksaan, dan cuplikan hasil tool, lalu memberi putusan OK atau daftar masalah. Masalah
//! dikembalikan ke model utama sebagai pesan pengguna (riwayat hanya bertambah), paling banyak `LLMY_REVIEW_MAX` kali (1).
//! Beberapa peninjau dicoba berurutan: kunci gratis sering 429. `--review`, `LLMY_REVIEW`, `/review`, `llmy api review`;
//! `auto` = provider gratis yang kuncinya ada, selain provider model utama. Belum diukur dengan model asli.

pub const SYS: &str = "You review another AI assistant's work before the user sees it. You get the user's request, the assistant's \
final answer, the file changes it made, the results of automatic checks, and excerpts of the tool results it used. Report only real \
problems: claims that are wrong or not supported by the tool results, parts of the request that were not done, bugs in the changed \
code, failing checks. Do not comment on style, wording, or things that are fine, and do not invent requirements. Reply in exactly \
this form, nothing else:\nVERDICT: OK\nor\nVERDICT: REVISE\n- <problem: where, why, what to do>\n- <problem ...>";

/// Batas isi yang dikirim ke peninjau (model gratis: context dan token per menit kecil).
const DIFF_MAX: usize = 12_000;
const SEEN_MAX: usize = 6_000;
const ANSWER_MAX: usize = 8_000;

pub fn max_rounds() -> u32 {
    crate::provider::env("LLMY_REVIEW_MAX").and_then(|v| v.parse().ok()).unwrap_or(1)
}

fn tail(s: &str, n: usize) -> &str {
    if s.len() <= n {
        return s;
    }
    let mut i = s.len() - n;
    while !s.is_char_boundary(i) {
        i += 1;
    }
    &s[i..]
}

fn head(s: &str, n: usize) -> &str {
    if s.len() <= n {
        return s;
    }
    let mut i = n;
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    &s[..i]
}

/// Isi pesan untuk peninjau.
pub fn ask(request: &str, answer: &str, diff: &str, checks: &str, evidence: &str) -> String {
    let mut s = format!("## User request\n{}\n\n## Assistant's final answer\n{}\n", request.trim(), head(answer.trim(), ANSWER_MAX));
    if !diff.trim().is_empty() {
        let d = if diff.len() > DIFF_MAX { format!("{}\n... (diff cut)", head(diff, DIFF_MAX)) } else { diff.to_string() };
        s += &format!("\n## File changes this turn\n{d}\n");
    }
    if !checks.is_empty() {
        s += &format!("\n## Automatic checks\n{checks}\n");
    }
    if !evidence.trim().is_empty() {
        s += &format!("\n## Tool results this turn (latest part)\n{}\n", tail(evidence.trim(), SEEN_MAX));
    }
    s
}

#[derive(Debug, PartialEq)]
pub enum Verdict {
    Ok,
    Revise(Vec<String>),
    /// Balasan tanpa bentuk yang diminta: dianggap tidak ada temuan.
    Unclear,
}

pub fn parse(text: &str) -> Verdict {
    // Thinking yang ikut di teks (`<think>...</think>`) dibuang dulu.
    let t = match text.rfind("</think>") {
        Some(i) => &text[i + 8..],
        None => text,
    };
    let up = t.to_uppercase();
    let Some(i) = up.rfind("VERDICT:") else { return Verdict::Unclear };
    let rest = &t[i + 8..];
    let first = rest.split_whitespace().next().unwrap_or("").to_uppercase();
    if first.starts_with("OK") {
        return Verdict::Ok;
    }
    if !first.starts_with("REVISE") {
        return Verdict::Unclear;
    }
    let items: Vec<String> = rest
        .lines()
        .skip(1)
        .map(str::trim)
        .filter_map(|l| l.strip_prefix("- ").or_else(|| l.strip_prefix("* ")).or_else(|| l.strip_prefix("• ")))
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .take(10)
        .collect();
    if items.is_empty() { Verdict::Unclear } else { Verdict::Revise(items) }
}

pub fn feedback(who: &str, items: &[String]) -> String {
    format!(
        "[llmy review by {who}] Another model reviewed your answer and reported:\n- {}\nCheck each point against the user's request and \
         the tool results. Fix what is right (use tools if needed); if a point is wrong, say so briefly. Then give your final answer.",
        items.join("\n- ")
    )
}

/// `auto`: provider gratis yang kuncinya ada (env atau api.json), urut seperti menu setup, selain provider model utama;
/// model yang tersimpan di profilnya, atau saran pertama. Paling banyak 3. DeepSeek (berbayar) tidak dipilih.
pub fn auto_specs(main_profile: &str) -> Vec<String> {
    candidates(main_profile).into_iter().take(3).collect()
}

/// Semua calon peninjau (menu `/review`): provider gratis berkunci selain provider utama, urut seperti `auto`.
pub fn candidates(main_profile: &str) -> Vec<String> {
    let cfg = crate::api::Config::load();
    crate::setup::FREE
        .iter()
        .filter(|f| f.name != main_profile && f.name != "deepseek" && !f.keyless)
        .filter_map(|f| {
            let saved = cfg.providers.get(f.name);
            let has_key = saved.is_some_and(|p| p.key.is_some()) || f.env.iter().any(|e| crate::provider::env(e).is_some());
            if !has_key {
                return None;
            }
            let model = saved.and_then(|p| p.model.clone()).or_else(|| f.models.first().map(|m| m.to_string()))?;
            Some(format!("{}/{model}", f.name))
        })
        .collect()
}

pub fn split(spec: &str) -> Vec<String> {
    spec.split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn putusan_diurai() {
        assert_eq!(parse("VERDICT: OK"), Verdict::Ok);
        assert_eq!(parse("<think>hmm VERDICT: REVISE</think>\nverdict: ok."), Verdict::Ok);
        assert_eq!(parse("VERDICT: REVISE\n- angka 41 salah, seharusnya 42\n* uji belum dijalankan\n"),
            Verdict::Revise(vec!["angka 41 salah, seharusnya 42".into(), "uji belum dijalankan".into()]));
        assert_eq!(parse("VERDICT: REVISE\ntanpa butir"), Verdict::Unclear);
        assert_eq!(parse("Looks good to me."), Verdict::Unclear);
    }

    #[test]
    fn isi_untuk_peninjau_dibatasi() {
        let s = ask("hitung", "42", &"+x\n".repeat(10_000), "passed", &"y".repeat(20_000));
        assert!(s.contains("## User request\nhitung") && s.contains("(diff cut)") && s.contains("## Automatic checks\npassed"));
        assert!(s.len() < DIFF_MAX + SEEN_MAX + 1_000);
        assert!(!ask("a", "b", "", "", "").contains("File changes"));
        assert_eq!(split(" groq/a, ,cerebras/b "), vec!["groq/a", "cerebras/b"]);
    }
}
