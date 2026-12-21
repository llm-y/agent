//! Pekerjaan latar (2026-12-04, laporan pengguna: render audio/video melewati batas `bash` 120/600 dtk, dibunuh, diulang
//! model, dibunuh lagi). Perintah `bash`/`script` yang melewati batas waktunya tidak dibunuh: prosesnya dipindah ke sini
//! dan tetap jalan, keluarannya terus dibaca. Model memantaunya dengan tool `job` (wait, tail, stop). Esc menghentikan
//! giliran, bukan job; job dihentikan saat llmy keluar (tidak ada proses yatim). `LLMY_JOBS=off`: perilaku lama (dibunuh).

use crate::cancel::Cancel;
use crate::tools::{Capped, Output};
use std::process::{Child, ExitStatus};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub fn on() -> bool {
    crate::provider::env("LLMY_JOBS").as_deref() != Some("off")
}

struct Job {
    id: u32,
    cmd: String,
    pid: u32,
    child: Child,
    buf: Arc<Mutex<Capped>>,
    start: Instant,
    end: Option<(ExitStatus, Instant)>,
}

static JOBS: Mutex<Vec<Job>> = Mutex::new(Vec::new());

/// Batas satu `wait` bila `seconds` diisi; 0 = sampai selesai. Esc menghentikan penantian kapan saja.
pub const WAIT_MAX: u64 = 86_400;
const TAIL: usize = 3000;

/// Ambil alih proses yang melewati batas waktu. Mengembalikan nomor job.
pub fn adopt(cmd: &str, child: Child, pid: u32, buf: Arc<Mutex<Capped>>, start: Instant) -> u32 {
    let mut g = JOBS.lock().unwrap_or_else(|e| e.into_inner());
    let id = g.iter().map(|j| j.id).max().unwrap_or(0) + 1;
    g.push(Job { id, cmd: cmd.chars().take(200).collect(), pid, child, buf, start, end: None });
    id
}

fn poll(j: &mut Job) {
    if j.end.is_none()
        && let Ok(Some(s)) = j.child.try_wait()
    {
        j.end = Some((s, Instant::now()));
    }
}

/// Akhir keluaran: baris progres yang ditimpa `\r` (ffmpeg, tqdm) hanya bagian terakhirnya.
fn tail(buf: &Arc<Mutex<Capped>>) -> String {
    let raw = buf.lock().unwrap_or_else(|e| e.into_inner()).peek(TAIL * 4);
    let lines: Vec<&str> = raw.lines().map(|l| l.rsplit('\r').find(|x| !x.trim().is_empty()).unwrap_or("")).collect();
    let mut out = lines.join("\n");
    if out.len() > TAIL {
        let cut = (out.len() - TAIL..out.len()).find(|i| out.is_char_boundary(*i)).unwrap_or(0);
        out = format!("…{}", &out[cut..]);
    }
    if out.trim().is_empty() { "(belum ada output)".into() } else { out }
}

fn mins(d: Duration) -> String {
    let s = d.as_secs();
    if s < 120 { format!("{s} dtk") } else { format!("{} mnt {} dtk", s / 60, s % 60) }
}

fn report(j: &Job) -> Output {
    let out = tail(&j.buf);
    match j.end {
        Some((s, t)) => {
            let code = s.code().unwrap_or(-1);
            let took = mins(t - j.start);
            Output {
                text: format!("Job {} finished after {took} with exit {code}: {}\n{out}", j.id, j.cmd),
                summary: format!("job {} selesai · exit {code} · {took}", j.id),
                ok: s.success(),
            }
        }
        None => {
            let took = mins(j.start.elapsed());
            Output {
                text: format!("Job {} is still running ({took} so far): {}\nLatest output:\n{out}\n[Wait again with job wait, or stop it with job stop. Do not start the same command again.]", j.id, j.cmd),
                summary: format!("job {} masih jalan · {took}", j.id),
                ok: true,
            }
        }
    }
}

/// Perintah yang sedang ditunggu (bash/script berjalan, atau job yang di-`wait`): UI menampilkan lama dan baris keluaran
/// terakhirnya di baris status, supaya render yang panjang terlihat bergerak.
static LIVE: Mutex<Option<(Instant, Arc<Mutex<Capped>>)>> = Mutex::new(None);

pub struct Live;

impl Live {
    pub fn watch(start: Instant, buf: &Arc<Mutex<Capped>>) -> Live {
        *LIVE.lock().unwrap_or_else(|e| e.into_inner()) = Some((start, buf.clone()));
        Live
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        *LIVE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// (detik berjalan, baris keluaran terakhir yang tidak kosong).
pub fn live() -> Option<(u64, String)> {
    let g = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    let (start, buf) = g.as_ref()?;
    Some((start.elapsed().as_secs(), last_line(buf)))
}

/// Baris keluaran terakhir yang tidak kosong (progres `\r` hanya bagian terakhirnya), maks. 100 karakter.
fn last_line(buf: &Arc<Mutex<Capped>>) -> String {
    let raw = buf.lock().unwrap_or_else(|e| e.into_inner()).peek(600);
    let last = raw.lines().rev().map(|l| l.rsplit('\r').find(|x| !x.trim().is_empty()).unwrap_or("").trim()).find(|l| !l.is_empty()).unwrap_or("");
    last.chars().take(100).collect()
}

/// Job latar yang masih jalan, untuk panel UI (`aktif`): (nomor, perintah, detik berjalan, baris keluaran terakhir).
pub fn overview() -> Vec<(u32, String, u64, String)> {
    let mut g = JOBS.lock().unwrap_or_else(|e| e.into_inner());
    g.iter_mut().filter_map(|j| {
        poll(j);
        j.end.is_none().then(|| (j.id, j.cmd.clone(), j.start.elapsed().as_secs(), last_line(&j.buf)))
    }).collect()
}

/// Jalankan tool `job`. `id` 0 = job terakhir.
pub fn run(op: &str, id: u32, secs: u64, cancel: &Cancel) -> Output {
    let pick = |g: &mut Vec<Job>| -> Option<usize> {
        if id == 0 { g.len().checked_sub(1) } else { g.iter().position(|j| j.id == id) }
    };
    match op {
        "list" => {
            let mut g = JOBS.lock().unwrap_or_else(|e| e.into_inner());
            if g.is_empty() {
                return Output { text: "No background jobs.".into(), summary: "tidak ada job".into(), ok: true };
            }
            let mut text = String::new();
            for j in g.iter_mut() {
                poll(j);
                let st = match j.end {
                    Some((s, _)) => format!("finished, exit {}", s.code().unwrap_or(-1)),
                    None => format!("running {}", mins(j.start.elapsed())),
                };
                text += &format!("job {}: {st}: {}\n", j.id, j.cmd);
            }
            Output { summary: format!("{} job", g.len()), text, ok: true }
        }
        "stop" => {
            let mut g = JOBS.lock().unwrap_or_else(|e| e.into_inner());
            let Some(i) = pick(&mut g) else { return Output::err(format!("job {id} tidak ada")) };
            let j = &mut g[i];
            poll(j);
            if j.end.is_none() {
                crate::sys::kill_tree(j.pid);
                let _ = j.child.wait();
                j.end = j.child.try_wait().ok().flatten().map(|s| (s, Instant::now()));
            }
            let mut o = report(j);
            o.summary = format!("job {} dihentikan", j.id);
            o.ok = true;
            o
        }
        "tail" | "wait" => {
            let _live = (op == "wait").then(|| {
                let g = JOBS.lock().unwrap_or_else(|e| e.into_inner());
                let j = if id == 0 { g.last() } else { g.iter().find(|j| j.id == id) };
                j.map(|j| Live::watch(j.start, &j.buf))
            }).flatten();
            // wait 0 = sampai selesai (Esc tetap menghentikan penantian, job tetap jalan).
            let until = match (op, secs) {
                ("wait", 0) => None,
                ("wait", n) => Some(Instant::now() + Duration::from_secs(n.min(WAIT_MAX))),
                _ => Some(Instant::now()),
            };
            loop {
                {
                    let mut g = JOBS.lock().unwrap_or_else(|e| e.into_inner());
                    let Some(i) = pick(&mut g) else { return Output::err(format!("job {id} tidak ada")) };
                    poll(&mut g[i]);
                    if g[i].end.is_some() || until.is_some_and(|u| Instant::now() >= u) || cancel.is_set() {
                        return report(&g[i]);
                    }
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        }
        _ => Output::err("action: wait, tail, stop, atau list"),
    }
}

/// Job yang masih jalan: (nomor, perintah).
pub fn running() -> Vec<(u32, String)> {
    let mut g = JOBS.lock().unwrap_or_else(|e| e.into_inner());
    g.iter_mut().filter_map(|j| {
        poll(j);
        j.end.is_none().then(|| (j.id, j.cmd.clone()))
    }).collect()
}

/// `llmy -p` selesai sementara job masih jalan: tunggu sampai selesai (render tidak terbuang); Ctrl+C menghentikan.
pub fn wait_all(cancel: &Cancel) {
    let left = running();
    if left.is_empty() {
        return;
    }
    let l: Vec<String> = left.iter().map(|(i, c)| format!("job {i} ({})", c.chars().take(60).collect::<String>())).collect();
    eprintln!("Menunggu {} selesai (Ctrl+C menghentikan)…", l.join(", "));
    while !running().is_empty() && !cancel.is_set() {
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// Saat llmy keluar: hentikan semua job yang masih jalan.
pub fn stop_all() {
    let mut g = JOBS.lock().unwrap_or_else(|e| e.into_inner());
    for j in g.iter_mut() {
        poll(j);
        if j.end.is_none() {
            crate::sys::kill_tree(j.pid);
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn ekor_progres_dan_lama() {
        let b = Arc::new(Mutex::new(Capped::new(10_000)));
        b.lock().unwrap().push(b"mulai\nframe=1\rframe=2\rframe=3\nselesai\n");
        assert_eq!(tail(&b), "mulai\nframe=3\nselesai");
        assert_eq!(mins(Duration::from_secs(61)), "61 dtk");
        assert_eq!(mins(Duration::from_secs(185)), "3 mnt 5 dtk");
    }
}
