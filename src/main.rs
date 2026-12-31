mod agent;
mod aktif;
mod askpass;
mod berkas;
mod tanya;
mod anthropic;
mod api;
mod bib;
mod review;
mod job;
mod bdi;
mod belajar;
mod chrome;
mod desktop;
mod cancel;
mod dasar;
mod detect;
mod editor;
mod gemini;
mod gambar;
mod git;
mod gitx;
mod grep;
mod hooks;
mod http;
mod iface;
mod lapor;
mod memory;
mod metrics;
mod ollama;
mod openai;
mod oxr;
mod pantau;
mod perm;
mod provider;
mod proxy;
mod pyenv;
mod rules;
mod searx;
mod session;
mod setup;
mod pracari;
mod sumber;
mod pdf;
mod tectonic;
mod katalog;
mod skills;
mod sys;
mod tele;
mod text;
mod tools;
mod track;
mod ui;
mod tor;
mod update;
mod ur;
mod verify;
mod vision;
mod web;

use agent::{Agent, Cmd, Ev};
use cancel::Cancel;
use detect::Tools;
use perm::Perm;
use provider::{Provider, env};
use session::Session;
use std::io::{IsTerminal, Read, Write};
use std::sync::Arc;
use std::sync::mpsc::channel;

/// Diisi workflow rilis dari tag; build lokal memakai versi di Cargo.toml.
pub const VERSION: &str = match option_env!("LLMY_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};

const HELP: &str = "llmy - agent AI CLI yang ringan

Pakai:
  llmy [opsi]              mode interaktif
  llmy [opsi] -p <prompt>  sekali jalan (stdin ikut dibaca bila dipipa)
  llmy api [perintah]      atur API beberapa provider (set, list, use, remove)
  llmy stats               ringkasan metrik lokal per giliran (LLMY_METRICS=off mematikan)
  llmy lihat <gambar> [model] [pertanyaan]  salinan gambar oleh model vision (png, jpg, webp, gif, tiff, bmp, heic)
  llmy pdf [install|status|remove|info <file>|teks <file> [bagian]|salin <file> <halaman> [model]]  pembaca PDF llmy (PDFium, ±8 MB, tanpa admin; tool pdf untuk model:
                           urutan dua kolom, halaman, bagian menurut judul, find, daftar pustaka + DOI). Di dalam llmy: /pdf
  llmy tectonic [install|status|remove]  mesin LaTeX llmy (Tectonic, binary resmi, tanpa admin). LaTeX diperiksa dengan
                           Tectonic; LLMY_LATEX=pdflatex memakai TeX sistem. Di dalam llmy: /tectonic
  llmy proxy [ur [negara]|ur daftar|ur hapus]  proxy yang dipakai; proxy HTTPS URnetwork (https://ur.io) dari akun Anda
                           (UR_API_KEY): exit di ±100 negara, paket gratis 30 GiB/hari. Di dalam llmy: /proxy
  llmy tor [install|start|stop|status|remove]  Tor tanpa admin (Tor Expert Bundle resmi, ±35 MB): --proxy tor, /proxy tor
  llmy m0x [install|status|remove]     m0x terbaru (https://github.com/n0z0/m0x): tool desktop untuk mouse, keyboard, layar, jiggle;
                                       izin sendiri --allow desktop (tidak ikut --auto)
  llmy chrome [install|status|remove]  ekstensi Chrome llmy (https://github.com/llm-y/extensions): tool browser untuk
                           membuka, membaca, mengisi, dan mengeklik halaman di Chrome Anda (hanya tab di grup llmy). install
                           mendaftarkan llmy sebagai host native messaging di Chrome, Chromium, Brave, Edge, lalu mengunduh
                           ekstensinya ke folder state untuk Load unpacked (--no-download: hanya mendaftarkan).
                           Di dalam llmy: /chrome, atau ditawarkan saat permintaan butuh browser
  llmy skill [daftar|cari <kata>|pasang <nama>... [-g]|hapus <nama>]  Agent Skills dari https://ll.my.id/skill ke
                           .agents/skills (-g: semua proyek); skill dari llm-y/instruction juga memasang instruksi intinya
                           (AGENTS.md bila belum ada). Di dalam llmy: /skill; ditawarkan bila permintaan cocok (LLMY_SKILL_OFFER=off)
  llmy skill [buatan|belajar on|auto|off|kembalikan <nama>|kunci <nama>|buka <nama>]  skill yang dibuat dan diperbaiki llmy
                           sendiri dari pekerjaan Anda (/skill belajar [petunjuk] di chat; LLMY_SKILL_BELAJAR=on|auto|off)
  llmy bib cek <file.bib>  periksa setiap entri ke Crossref, DataCite, OpenAlex, dan Scopus (bila kuncinya ada);
                           exit 1 bila ada yang belum terverifikasi
  llmy lapor [catatan]     tautan laporan bug siap kirim ke @buglaporbot (Telegram); isinya ditampilkan dulu.
                           Di dalam llmy: /lapor. Ditawarkan sendiri saat giliran macet (LLMY_LAPOR=off)
  llmy setup               menu: pasang provider gratis (Groq, Cerebras, OpenRouter (:free),
                           Cohere, NVIDIA NIM, Cloudflare Workers AI, Z.ai, Gemini, Kilo; juga
                           DeepSeek berbayar) dan kunci tool internet. Di dalam llmy: /setup.
                           Dibuka sendiri bila belum ada provider dan Ollama tidak jalan. Kunci yang
                           dibutuhkan permintaan (Scopus, WoS, OpenAlex, bot Telegram, SearXNG) ditawarkan
                           saat itu juga, sekali per proses; pilihan Jangan tanya lagi disimpan
  llmy searxng [perintah]  SearXNG lokal untuk pencarian web tanpa kunci: install (uv, Python, dan
                           SearXNG tanpa admin), start, stop, status, remove

Opsi:
  -m, --model <nama>   model (env LLMY_MODEL, bawaan qwen3.5:9b atau profil bawaan)
                         <nama>            Ollama            (alamat: LLMY_URL)
                         anthropic/<nama>  Claude            (kunci: ANTHROPIC_API_KEY)
                         openai/<nama>     OpenAI/kompatibel (kunci: OPENAI_API_KEY,
                                           alamat: OPENAI_BASE_URL)
                         gemini/<nama>     Google Gemini     (kunci: GEMINI_API_KEY,
                                           alamat: GEMINI_BASE_URL)
                         <profil>/<nama>   profil tersimpan dari `llmy api`
      --url <url>      alamat untuk model yang dipilih
      --api-key <key>  kunci API hanya untuk sesi ini (tidak disimpan)
      --ctx <n>        ukuran context (env LLMY_CTX; bawaan 32768, cloud sampai 200000)
      --proxy <url>    proxy untuk semua koneksi llmy dan perintah yang dijalankannya:
                       http://, https://, socks5://, socks5h:// (DNS lewat proxy), boleh
                       user:pass@; ur atau ur:<negara> = proxy URnetwork akun Anda (UR_API_KEY,
                       llmy proxy ur); tor = Tor milik llmy (llmy tor install); warp[:port] =
                       klien Cloudflare WARP resmi dalam mode proxy; off = tanpa proxy (env LLMY_PROXY; bila tidak diisi:
                       HTTPS_PROXY, HTTP_PROXY, ALL_PROXY, NO_PROXY, proxy sistem Windows).
                       CA tambahan: LLMY_CA_CERT atau SSL_CERT_FILE (PEM)
      --tools <cara>   auto (bawaan), native, atau text: tool lewat teks, untuk server
                       tanpa tool calling. auto mencoba native dulu (env LLMY_TOOLS)
      --effort <e>     usaha model, thinking ikut menyala: low, medium, high, xhigh, max;
                       auto (bawaan sesi interaktif): mulai low, naik saat uji/tool gagal
                       atau berputar; off (bawaan -p): bawaan server. Model tanpa tingkat
                       (Ollama selain gpt-oss, NVIDIA): hanya thinking. env LLMY_EFFORT
  -c, --continue       lanjutkan sesi terakhir di folder ini
  -r, --resume <id>    lanjutkan sesi tertentu
      --sessions       daftar sesi di folder ini
      --no-session     jangan simpan sesi
      --allow <daftar> tanpa tanya: edit, bash, memory, web, telegram, browser, atau all (pisahkan dengan koma)
      --allow-bash <awalan,...>  bash tanpa tanya hanya untuk perintah yang diawali salah satu awalan ini (dipisah
                       koma), mis. './cekinbox.sh,./notif.sh'. Tiap perintah dalam ; && | dan for...do harus cocok;
                       $(...), backtick, <(...), dan pengalihan ke berkas (> x, >> x, 2> x, &> x; /dev/null dan 2>&1 boleh)
                       tidak pernah cocok. Yang tidak cocok ditanya (di -p: lihat --on-reject).
                       Env LLMY_ALLOW_BASH
      --deny-bash <awalan,...>   perintah yang diawali awalan ini selalu ditolak, juga dengan --auto/--allow bash,
                       mis. 'git push,git commit'; model diberi tahu dan giliran berlanjut. Dicocokkan juga sesudah
                       pembungkus (env, sudo, nice, nohup, timeout, ...), path program (/usr/bin/git), dan opsi global git
                       (-C, -c, --git-dir, --no-pager, ...). Penjaga kesalahan model, bukan sandbox: alias git dan skrip
                       tidak terbaca. Env LLMY_DENY_BASH
      --gate-cmd <cmd> gerbang akhir giliran yang dijalankan walau tidak ada file berubah (env LLMY_GATE_CMD). Exit != 0:
                       keluarannya dikembalikan ke model (maks. 2 kali), lalu berhenti dengan exit 1. Cetak keadaannya dulu
                       agar model tahu apa yang tertinggal, mis.
                       'out=\"$(./cekinbox.sh)\"; printf \"%s\\n\" \"$out\"; printf \"%s\\n\" \"$out\" | grep -q \"^tidak ada pesan\"'
      --on-reject <continue|stop>  (-p) tool tanpa izin: continue = model diberi tahu dan run berlanjut (maks. 3 per
                       giliran, lalu berhenti), stop = run berhenti dengan exit 1. Bawaan continue bila --gate-cmd dipasang
                       (klaim palsu dijaga gerbang), selain itu stop. Env LLMY_ON_REJECT
      --rules <file>   instruksi proyek hanya dari file ini (AGENTS.md/CLAUDE.md lain dan ~/.config/llmy/AGENTS.md tidak
                       dibaca); off = tanpa instruksi; noimport = sama dengan --no-import. Berkas bernama off/noimport: ./off.
                       Env LLMY_RULES
      --no-rules       sama dengan --rules off
      --hooks          percaya hook proyek (.claude/settings.json, misalnya AI-DLC) untuk run ini; di mode interaktif ditanya
                       sekali per isi. LLMY_HOOKS=on|off
      --no-import      @import di file instruksi tidak diikuti (disebut di baris Instruksi:)
      --json           (-p) stdout berisi satu objek JSON: jawaban, model yang menjawab, perpindahan ke cadangan, jumlah
                       tool, tool gagal dan ditolak (terpisah), alasan berhenti, exit. Tanpa --json, -p menulis satu baris
                       ringkasan ke stderr: n tool, n gagal (tanpa yang ditolak), n ditolak
      --verify <cmd>   periksa setelah edit dengan perintah ini (env LLMY_VERIFY); off mematikan.
                       Bawaan: cargo check, go build/vet, tsc, atau py_compile menurut proyek
                       (ditanya seperti bash, kecuali --auto atau --allow bash)
      --mode <alur>    loop (bawaan): satu loop, satu model. bdi: perencana memecah tugas,
                       tiap tujuan dikerjakan pekerja dengan context baru, diverifikasi, dan
                       dikembalikan bila buntu (env LLMY_MODE; interaktif: /mode)
      --plan <model>   model perencana mode bdi, mis. groq/openai/gpt-oss-120b (env LLMY_PLAN)
      --fallback <daftar>  model cadangan, dipisah koma: dipakai bergiliran bila kuota habis
                       atau server bermasalah (env LLMY_FALLBACK)
      --sub <model>    model sub-agent (tool task), mis. model lokal yang cepat (env LLMY_SUB).
      --review <model> peninjau: model lain memeriksa jawaban akhir dan diff, masalahnya dikembalikan ke model utama
                       sekali (LLMY_REVIEW_MAX). Beberapa dipisah koma, dicoba berurutan; auto = provider gratis yang
                       kuncinya ada. Env LLMY_REVIEW, simpan: llmy api review <...|off>, di dalam llmy: /review.
      --vision <model> model vision pembantu untuk model utama yang tidak bisa melihat gambar: halaman PDF scan,
                       pdf image=N, dan file gambar disalin model ini lalu diberikan sebagai teks. Bawaan lokal (model
                       vision di Ollama komputer ini); auto juga memakai API gratis berkunci yang teruji; off; atau
                       profil/model,... Env LLMY_VISION_MODEL, di dalam llmy: /vision.
                       Bawaan: model utama
      --auto           mode auto: setujui semua tanpa tanya (sama dengan --allow all), kecuali
                       path di luar folder kerja, di .git, atau file rahasia. Interaktif:
                       /auto atau Shift+Tab untuk menyalakan/mematikan
  -p, --print <prompt> sekali jalan
  -h, --help / -V, --version

Instruksi dibaca dari AGENTS.md (atau CLAUDE.md), akar git sampai folder kerja, dengan @import ala Claude Code (berkas di dalam
proyek, maks. 4 tingkat); jatahnya seperdelapan context model (8.000-64.000 byte), berkas sendiri didahulukan dari isi impor.
LLMY_SNAPSHOT=off: tanpa snapshot git (refs/llmy/*) di repo folder kerja, mis. job yang hanya menjalankan perintah di repo orang lain.
Memori: bagian Memory di AGENTS.md proyek, atau ~/.config/llmy/AGENTS.md untuk semua proyek.
API tersimpan di ~/.config/llmy/api.json (Windows: %APPDATA%\\llmy), hanya bisa dibaca pemiliknya.
Sesi disimpan di ~/.local/state/llmy/sessions (Windows: %LOCALAPPDATA%\\llmy), hanya bisa dibaca pemiliknya.
Tool internet tanpa kunci (curl, github, openalex, doi, datacite, spider, wikipedia, stackoverflow) selalu ada;
searxng muncul bila alamat SearXNG Anda ada (SEARXNG_URL atau llmy setup); tavily, exa, linkup, firecrawl,
scopus, dan brightdata muncul bila kuncinya ada di env (TAVILY_API_KEY, EXA_API_KEY,
LINKUP_API_KEY, FIRECRAWL_API_KEY, SCOPUS_API_KEY, BRIGHTDATA_API_KEY + BRIGHTDATA_ZONE) atau
tersimpan lewat `llmy setup`; wos dengan WOS_API_KEY. GITHUB_TOKEN opsional untuk github; OPENALEX_API_KEY opsional (gratis) untuk openalex.
Gerbang sumber: DOI di jawaban akhir diperiksa ke Crossref/DataCite (dan Scopus/WoS bila disebut) tanpa
memanggil model; yang gagal dikembalikan sekali lalu ditandai. LLMY_SUMBER=tandai hanya menandai, off mematikan;
LLMY_SUMBER=ketat juga mencocokkan tahun dan penulis pertama dan mewajibkan DOI di entri .bib baru;
LLMY_SUMBER=tegakkan membuang sendiri rujukan yang masih gagal sesudah dikembalikan (jawaban dan berkas giliran itu).
File .bib hanya menerima entri yang diambil llmy dari registry lewat tool bibtex (DOI: Crossref/DataCite; id OpenAlex;
EID Scopus); entri ketikan model ditolak atau dikembalikan, begitu juga \\bibitem dan entri filecontents yang diketik di .tex.
Entri lama di .bib yang dibaca/ditulis llmy diperiksa ke Crossref, DataCite, OpenAlex, dan Scopus (bila web diizinkan); yang belum
terverifikasi dilaporkan. LLMY_BIB=off mematikan semuanya. Bila permintaan meminta rujukan dan web diizinkan,
llmy mencari ke OpenAlex (atau Crossref) dulu dan memberikan rekamannya ke model sebelum menulis; LLMY_PRACARI=off mematikan.
Permintaan berita/hal terkini: tahun lampau dibuang dari kueri pencarian, hasil pencarian umum yang tipis dilengkapi Google
News, dan butir jawaban yang tidak ada di hasil tool dikembalikan sekali lalu ditandai. LLMY_DASAR=tandai|off.
Perintah bash/script tidak dibunuh oleh batas waktu: lewat batasnya (bawaan 120 dtk) perintah tetap jalan di latar sebagai
job (render, build panjang) dan model menunggunya dengan tool job; llmy -p menunggu job selesai sebelum keluar, keluar dari
llmy menghentikannya. LLMY_JOBS=off: dibunuh seperti dulu. Saat sibuk, Ctrl+C dua kali keluar.
/exit memperbarui memori proyek (## Memory di AGENTS.md) dari sesi itu: paling banyak 5 fakta pendek yang berdasar percakapan,
yang mirip menggantikan yang lama, dan satu baris di ## Sesi terakhir (5 baris). Esc melewati; LLMY_MEMORY_EXIT=off mematikan.
edit berlaku hanya di dalam folder kerja. bash berjalan dengan hak akses Anda.";

struct Opts {
    perm: Perm,
    prompt: Option<String>,
    /// Some(None) = sesi terakhir.
    resume: Option<Option<String>>,
    save: bool,
    list: bool,
    verify: Option<String>,
    flow: agent::Flow,
    plan: Option<String>,
    fallback: Vec<String>,
    sub: Option<String>,
    review: Option<String>,
    vision: Option<String>,
    /// `--effort auto` / `LLMY_EFFORT=auto`.
    effort_auto: bool,
    /// `--gate-cmd` / `LLMY_GATE_CMD`.
    gate_cmd: Option<String>,
    /// `--json`: ringkasan -p sebagai JSON di stdout.
    json: bool,
    /// `--on-reject` / `LLMY_ON_REJECT`; None = continue bila `--gate-cmd`, selain itu stop.
    on_reject: Option<bool>,
}

fn default_model() -> String {
    let cfg = api::Config::load();
    if let Some(def) = cfg.default {
        if let Some(m) = cfg.providers.get(&def).and_then(|p| p.model.as_deref()) {
            return format!("{def}/{m}");
        }
        if def == "ollama" {
            return "qwen3.5:9b".into();
        }
        return def;
    }
    "qwen3.5:9b".into()
}

fn parse() -> Result<(Opts, impl FnOnce() -> Result<Provider, String>), String> {
    let cfg = api::Config::load();
    let mut o = Opts {
        perm: Perm::default(), prompt: None, resume: None, save: true, list: false, verify: None,
        flow: agent::Flow::Loop, plan: env("LLMY_PLAN").or(cfg.plan), fallback: cfg.fallback, sub: env("LLMY_SUB"),
        review: env("LLMY_REVIEW").or(cfg.review),
        vision: env("LLMY_VISION_MODEL").or(cfg.vision),
        effort_auto: false,
        gate_cmd: env("LLMY_GATE_CMD").filter(|c| !c.trim().is_empty()),
        json: false,
        on_reject: None,
    };
    if let Some(v) = env("LLMY_ON_REJECT") {
        o.on_reject = Some(match v.as_str() {
            "continue" => true,
            "stop" => false,
            _ => return Err(format!("LLMY_ON_REJECT tidak mengenal `{v}` (continue atau stop)")),
        });
    }
    o.perm.bash_allow = env("LLMY_ALLOW_BASH").map(|s| perm::prefixes(&s)).unwrap_or_default();
    o.perm.bash_deny = env("LLMY_DENY_BASH").map(|s| perm::prefixes(&s)).unwrap_or_default();
    let mut rules = env("LLMY_RULES");
    let mut flow = env("LLMY_MODE").or(cfg.mode).unwrap_or("loop".into());
    if let Some(f) = env("LLMY_FALLBACK") {
        o.fallback = api::split_list(&f);
    }
    let mut model = env("LLMY_MODEL").unwrap_or_else(default_model);
    let mut ctx = env("LLMY_CTX");
    let mut tools = env("LLMY_TOOLS").unwrap_or("auto".into());
    o.verify = env("LLMY_VERIFY");
    let (mut url, mut api_key, mut think, mut effort) = (None, None, false, env("LLMY_EFFORT"));
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut val = || it.next().ok_or(format!("{a} butuh nilai"));
        match a.as_str() {
            "-h" | "--help" => {
                println!("{HELP}");
                std::process::exit(0);
            }
            "-V" | "--version" => {
                println!("llmy {VERSION}");
                std::process::exit(0);
            }
            "-m" | "--model" => model = val()?,
            "--url" => url = Some(val()?),
            "--api-key" => api_key = Some(val()?),
            "--ctx" => ctx = Some(val()?),
            // Sudah diterapkan di awal main (proxy::apply).
            "--proxy" => {
                val()?;
            }
            "-c" | "--continue" => o.resume = Some(None),
            "-r" | "--resume" => o.resume = Some(Some(val()?)),
            "--sessions" => o.list = true,
            "--no-session" => o.save = false,
            "--tools" => tools = val()?,
            // Tidak didokumentasikan lagi (thinking mengikuti --effort); tetap diterima agar skrip lama jalan.
            "--think" => think = true,
            "--effort" => {
                let e = val()?;
                if !["low", "medium", "high", "xhigh", "max", "auto", "off"].contains(&e.as_str()) {
                    return Err(format!("--effort tidak mengenal `{e}`"));
                }
                effort = Some(e);
            }
            "-p" | "--print" => o.prompt = Some(val()?),
            "--verify" => o.verify = Some(val()?),
            "--mode" => flow = val()?,
            "--plan" => o.plan = Some(val()?),
            "--sub" => o.sub = Some(val()?),
            "--review" => o.review = Some(val()?),
            "--vision" => o.vision = Some(val()?),
            "--fallback" => o.fallback = api::split_list(&val()?),
            "--auto" => o.perm.all.store(true, std::sync::atomic::Ordering::Relaxed),
            "--allow-bash" => o.perm.bash_allow.extend(perm::prefixes(&val()?)),
            "--deny-bash" => o.perm.bash_deny.extend(perm::prefixes(&val()?)),
            "--gate-cmd" => o.gate_cmd = Some(val()?).filter(|c| !c.trim().is_empty()),
            "--rules" => rules = Some(val()?),
            "--no-rules" => rules = Some("off".into()),
            "--no-import" => rules::no_import(),
            "--hooks" => hooks::force(),
            "--on-reject" => {
                o.on_reject = Some(match val()?.as_str() {
                    "continue" => true,
                    "stop" => false,
                    v => return Err(format!("--on-reject tidak mengenal `{v}` (continue atau stop)")),
                })
            }
            "--json" => o.json = true,
            "--allow" => {
                for s in val()?.split(',') {
                    match s {
                        "edit" => o.perm.allow_edit = true,
                        "bash" => o.perm.allow_bash = true,
                        "memory" => o.perm.allow_memory = true,
                        "web" => o.perm.allow_web = true,
                        "telegram" => o.perm.allow_telegram = true,
                        "browser" => o.perm.allow_browser = true,
                        "desktop" => o.perm.allow_desktop = true,
                        "all" => o.perm.all.store(true, std::sync::atomic::Ordering::Relaxed),
                        _ => return Err(format!("--allow tidak mengenal `{s}`")),
                    }
                }
            }
            _ => return Err(format!("opsi tidak dikenal: {a} (lihat --help)")),
        }
    }
    if let Some(e) = effort.as_deref().filter(|e| !["low", "medium", "high", "xhigh", "max", "auto", "off"].contains(e)) {
        return Err(format!("LLMY_EFFORT tidak mengenal `{e}`"));
    }
    if let Some(r) = rules {
        rules::set(&r)?;
    }
    // Sesi interaktif: effort otomatis (pengguna 2027-01-01). `-p` tetap bawaan server.
    if effort.is_none() && !think && o.prompt.is_none() {
        effort = Some("auto".into());
    }
    effort = effort.filter(|e| e != "off");
    o.effort_auto = effort.as_deref() == Some("auto");
    o.flow = agent::Flow::parse(&flow).ok_or(format!("--mode tidak mengenal `{flow}` (loop atau bdi)"))?;
    if o.plan.as_deref() == Some("off") {
        o.plan = None;
    }
    let ctx = ctx.map(|c| c.parse().ok().filter(|n| *n >= 4096).ok_or("ctx harus angka >= 4096")).transpose()?;
    let tools = Tools::parse(&tools).ok_or(format!("--tools tidak mengenal `{tools}` (auto, native, atau text)"))?;
    // Dibuat belakangan: `--sessions` tidak butuh kunci API.
    Ok((o, move || {
        let mut p = Provider::with_options(&model, url, api_key, ctx, Default::default())?;
        p.effort = effort.filter(|e| e != "auto");
        p.think = think || p.effort.is_some();
        p.set_tools(tools);
        Ok(p)
    }))
}

fn main() {
    sys::close_inherited();
    let raw_args: Vec<String> = std::env::args().collect();
    // Dijalankan Chrome sebagai host native messaging (argumen: origin ekstensi; Windows menambah --parent-window). Paling awal: host tidak
    // memakai jaringan, jadi LLMY_PROXY yang salah atau Tor yang lambat tidak boleh menghentikannya.
    if raw_args.get(1).is_some_and(|a| a.starts_with("chrome-extension://")) {
        std::process::exit(chrome::host());
    }
    chrome::repair();
    // Proxy (proxy.rs) sebelum thread atau subperintah apa pun: --proxy/LLMY_PROXY ditulis ke variabel standar untuk proses anak.
    let early_proxy = raw_args.iter().position(|a| a == "--proxy").and_then(|i| raw_args.get(i + 1).cloned());
    if let Err(e) = proxy::apply(early_proxy.as_deref()) {
        eprintln!("llmy: {e}");
        std::process::exit(2);
    }
    let sub = |i: usize| raw_args.get(i).map(String::as_str);
    if matches!(sub(1), Some("pdf" | "lihat" | "bib" | "stats" | "proxy" | "tor" | "lapor" | "tectonic" | "skill" | "--help" | "-h" | "--version" | "-V" | "--sessions")) {
        sys::quiet_sigpipe();
    }
    // Dipanggil sudo lewat SUDO_ASKPASS (askpass.rs): secepat mungkin, tanpa keluaran lain.
    if sub(1) == Some("askpass") {
        std::process::exit(askpass::client(&raw_args[2..]));
    }
    if sub(1) == Some("chrome") {
        std::process::exit(chrome::cli(&raw_args[2..]));
    }
    if sub(1) == Some("setup") || (sub(1) == Some("api") && sub(2) == Some("setup")) {
        std::process::exit(setup::cli());
    }
    if sub(1) == Some("searxng") {
        std::process::exit(searx::cli(&raw_args[2..]));
    }
    if sub(1) == Some("lapor") {
        std::process::exit(lapor::cli(&raw_args[2..]));
    }
    if sub(1) == Some("lihat") {
        std::process::exit(vision::cli(&raw_args[2..]));
    }
    if sub(1) == Some("pdf") {
        std::process::exit(pdf::cli(&raw_args[2..]));
    }
    if sub(1) == Some("tectonic") {
        std::process::exit(tectonic::cli(&raw_args[2..]));
    }
    if sub(1) == Some("tor") {
        std::process::exit(tor::cli(&raw_args[2..]));
    }
    if sub(1) == Some("proxy") {
        std::process::exit(ur::cli(&raw_args[2..]));
    }
    if sub(1) == Some("m0x") {
        std::process::exit(desktop::cli(&raw_args[2..]));
    }
    if sub(1) == Some("skill") {
        std::process::exit(katalog::cli(&raw_args[2..]));
    }
    if sub(1) == Some("bib") {
        std::process::exit(bib::cli(&raw_args[2..]));
    }
    if sub(1) == Some("update") {
        std::process::exit(update::cli(&raw_args[2..]));
    }
    if sub(1) == Some("stats") {
        std::process::exit(metrics::cli());
    }
    if raw_args.get(1).map(String::as_str) == Some("api") {
        std::process::exit(api::cli(&raw_args[2..]));
    }
    if setup::first_run(&raw_args) {
        eprintln!("\nllmy: belum ada provider tersimpan, dan Ollama tidak menjawab di {}.", setup::ollama_url());
        setup::term(setup::Use::First);
    }
    let (o, provider) = parse().unwrap_or_else(|e| die(&e));
    let cwd = std::env::current_dir().and_then(std::fs::canonicalize).unwrap_or_else(|e| die(&e.to_string()));
    let mut session = if o.save { session::root().map(|r| Session::new(&r, &cwd)) } else { None };
    if o.list {
        return list(session.as_ref());
    }
    let provider = provider().unwrap_or_else(|e| die(&e));
    let planner = o.plan.as_deref().map(|p| provider.switch(p).unwrap_or_else(|e| die(&format!("--plan: {e}"))));
    let subagent = o.sub.as_deref().map(|p| provider.switch(p).unwrap_or_else(|e| die(&format!("--sub: {e}"))));
    // Peninjau: yang gagal dibuat (kunci tidak ada, nama salah) dilewati dengan pesan, bukan menghentikan llmy.
    let review_spec = o.review.clone().filter(|r| r != "off").unwrap_or_default();
    let specs = if review_spec == "auto" { review::auto_specs(&provider.profile) } else { review::split(&review_spec) };
    let mut reviewers = vec![];
    for sp in &specs {
        match provider.switch(sp) {
            Ok(p) => reviewers.push(p),
            Err(e) => eprintln!("Peninjau {sp} dilewati: {e}"),
        }
    }
    let cancel = Arc::new(Cancel::default());
    let (tx, rx) = channel();
    let interactive = o.prompt.is_none();
    if interactive && !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
        die("mode interaktif butuh terminal; pakai -p <prompt>");
    }
    let history = match (&o.resume, &mut session) {
        (None, _) => vec![],
        (Some(id), Some(s)) => s.resume(id.as_deref()).unwrap_or_else(|e| die(&e)),
        (Some(_), None) => die("--continue/--resume tidak bisa dipakai tanpa penyimpanan sesi"),
    };
    // Git wajib (2026-11-28): snapshot, versi terbaik, dan pembanding antarmuka memakai repo folder kerja.
    let sid = session.as_mut().and_then(Session::id).unwrap_or_else(|| format!("p{}", std::process::id()));
    // LLMY_SNAPSHOT=off (laporan pengguna 2026-12-16): job yang hanya menjalankan perintah di repo tim lain tidak menulis refs/llmy/*
    // dan tidak meng-init git. Snapshot, versi terbaik, dan /undo berbasis git mati.
    let snap_off = env("LLMY_SNAPSHOT").is_some_and(|v| v == "off");
    let (repo, git_note) = match if snap_off { Ok(git::Open::Skipped(String::new())) } else { git::open(&cwd, &sid) } {
        Ok(git::Open::Repo(r)) => (Some(r), None),
        Ok(git::Open::Skipped(why)) => (None, Some(why)),
        Err(e) => die(&e),
    };
    let c = cancel.clone();
    sys::on_signal(move || {
        c.cancel();
        job::stop_all();
        crate::desktop::stop_jiggle();
        if interactive {
            // Terminal yang tidak lagi dibaca (mis. server `s` mati sementara llmy memegang master pty-nya) membuat
            // tulisan pemulihan tertahan selamanya: dibatasi 0,5 dtk, lalu keluar apa pun yang terjadi.
            let (tx, rx) = channel();
            std::thread::spawn(move || {
                ui::restore();
                let _ = tx.send(());
            });
            let _ = rx.recv_timeout(std::time::Duration::from_millis(500));
        }
    });
    let auto = o.perm.all.clone();
    let mut agent = Agent::new(provider, o.perm, interactive, cwd.clone(), cancel.clone(), tx.clone())
        .with_verify(o.verify)
        .with_session(session, history);
    agent.repo = repo;
    if let Some(n) = git_note.filter(|n| !n.is_empty()) {
        let _ = tx.send(agent::Ev::Info(n));
    }
    (agent.flow, agent.planner, agent.fallback, agent.subagent) = (o.flow, planner, o.fallback, subagent);
    (agent.reviewers, agent.review_spec) = (reviewers, review_spec);
    // Model vision pembantu: dicari saat pertama dibutuhkan (model utama tidak bisa melihat dan tool butuh gambar).
    agent.eyes_spec = o.vision.clone().unwrap_or_default();
    agent.effort_auto = o.effort_auto;
    if o.effort_auto {
        agent.effort_reset();
    }
    agent.gate_cmd = o.gate_cmd.clone();
    agent.on_reject_continue = o.on_reject.unwrap_or(o.gate_cmd.is_some());
    let (ctx, crx) = channel();
    std::thread::spawn(move || agent.serve(crx));
    match o.prompt {
        None => {
            // Pembaruan: dicek di latar (paling sering sekali sehari), ditawarkan lewat menu; tidak pernah di -p.
            if update::enabled() {
                let c = ctx.clone();
                std::thread::spawn(move || {
                    if let Some(t) = update::available() {
                        let _ = c.send(Cmd::Update(Some(t)));
                    }
                });
            }
            // Katalog skill untuk tawaran saat permintaan cocok: diperbarui di latar, paling sering sekali sehari.
            katalog::refresh_bg();
            // Password sudo dari bash: kotak tersamar di UI (Linux; selain itu sudo gagal cepat tanpa terminal).
            askpass::start(tx.clone());
            let r = ui::run(cwd, cancel, tx, rx, ctx, auto);
            askpass::stop();
            job::stop_all();
        crate::desktop::stop_jiggle();
            if let Err(e) = r {
                die(&e.to_string());
            }
        }
        Some(mut p) => {
            if !std::io::stdin().is_terminal() {
                let mut s = String::new();
                let _ = std::io::stdin().read_to_string(&mut s);
                if !s.trim().is_empty() {
                    p = format!("{p}\n\n{s}");
                }
            }
            let _ = ctx.send(Cmd::User(p));
            let code = print_mode(rx, o.resume.is_some(), o.json);
            job::wait_all(&cancel);
            job::stop_all();
        crate::desktop::stop_jiggle();
            std::process::exit(code);
        }
    }
}

fn list(session: Option<&Session>) {
    let v = session.map(|s| s.list()).unwrap_or_default();
    if v.is_empty() {
        println!("Belum ada sesi di folder ini.");
    }
    for e in v {
        let m = e.modified.elapsed().map_or(0, |d| d.as_secs() / 60);
        let age = match m {
            0 => "baru saja".into(),
            1..60 => format!("{m} menit lalu"),
            60..1440 => format!("{} jam lalu", m / 60),
            _ => format!("{} hari lalu", m / 1440),
        };
        println!("{:<22} {age:<15} {}", e.id, ui::sanitize(&e.title));
    }
}

/// Jawaban ke stdout, jejak tool ke stderr. `json`: stdout hanya satu objek JSON di akhir (jawaban + ringkasan).
fn print_mode(rx: std::sync::mpsc::Receiver<Ev>, replay: bool, json: bool) -> i32 {
    let mut code = 0;
    let mut nl = true;
    let mut old = replay;
    let (mut answer, mut last) = (String::new(), String::new());
    let mut summary: Option<serde_json::Value> = None;
    let mut errors: Vec<String> = vec![];
    let out = |s: &str| {
        if json {
            return;
        }
        let mut o = std::io::stdout();
        if o.write_all(s.as_bytes()).and_then(|_| o.flush()).is_err() {
            std::process::exit(1);
        }
    };
    for e in rx {
        match e {
            // Status pertama menandai akhir putar ulang riwayat.
            Ev::Status { .. } => old = false,
            Ev::Text(_) if old => {}
            Ev::Text(s) => {
                nl = s.ends_with('\n');
                answer += &s;
                out(&ui::sanitize(&s));
            }
            Ev::Summary(v) => summary = Some(v),
            Ev::Tool { title, detail } => {
                // --json: hasil = teks model terakhir (jawaban akhir), bukan gabungan semua teks giliran. Gerbang akhir juga
                // berupa langkah, jadi teks sebelum langkah disimpan dulu.
                if !answer.trim().is_empty() {
                    last = std::mem::take(&mut answer);
                }
                answer.clear();
                if !nl {
                    out("\n");
                    nl = true;
                }
                eprintln!("● {}", ui::sanitize(&title));
                for (c, _, l) in detail.iter().filter(|d| d.0 == '$') {
                    eprintln!("  {c} {}", ui::sanitize(l));
                }
            }
            Ev::ToolDone { summary, .. } => eprintln!("  └ {}", ui::sanitize(&summary)),
            Ev::Info(s) => {
                if !nl {
                    out("\n");
                    nl = true;
                }
                eprintln!("{}", ui::sanitize(&s));
            }
            Ev::Error(s) => {
                eprintln!("Error: {}", ui::sanitize(&s));
                errors.push(s);
                code = 1;
            }
            Ev::Report { url, .. } => eprintln!("Laporkan masalah ini ke @{} (isi terisi di Telegram, Anda yang menekan kirim):\n{url}", lapor::bot()),
            Ev::Done => break,
            _ => {}
        }
    }
    if !nl {
        out("\n");
    }
    let mut v = summary.unwrap_or_else(|| serde_json::json!({}));
    if json {
        v["result"] = (if answer.trim().is_empty() { last } else { answer }).trim().into();
        v["errors"] = errors.into();
        v["exit"] = code.into();
        println!("{v}");
    } else if v.get("end").is_some() {
        eprintln!("{}", summary_line(&v, code));
    }
    code
}

/// Satu baris ringkasan -p di stderr (log cron): akhir, model (dan cadangan), tool, gagal, ditolak, waktu.
fn summary_line(v: &serde_json::Value, code: i32) -> String {
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    let n = |k: &str| v[k].as_u64().unwrap_or(0);
    let mut model = s("model");
    if let Some(f) = v["fallback"].as_array().filter(|f| !f.is_empty()) {
        let steps: Vec<String> = f.iter().map(|x| format!("{} -> {} sesudah {} tool", x["from"].as_str().unwrap_or("?"), x["to"].as_str().unwrap_or("?"), x["after_tools"])).collect();
        model += &format!(" (cadangan: {})", steps.join("; "));
    }
    let reason = s("reason");
    let reason = if reason.is_empty() || reason == s("end") { String::new() } else { format!(" ({})", reason.chars().take(160).collect::<String>()) };
    let gate = match (n("gate_fail"), n("gate_cmd_fail")) {
        (0, 0) => String::new(),
        (a, b) => format!(", uji gagal {a}, gerbang akhir gagal {b}"),
    };
    format!("llmy: {}{reason} · {model} · {} tool, {} gagal, {} ditolak{gate} · {} dtk · exit {code}", s("end"), n("tools"), n("tool_fail"), n("denied"), v["secs"])
}

fn die(e: &str) -> ! {
    eprintln!("llmy: {e}");
    std::process::exit(2);
}
