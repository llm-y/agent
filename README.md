# agent

Agentic AI CLI berbasiskan Rust. Nama perintahnya `llmy`: agent untuk terminal yang ringan,
memakai model lokal lewat [Ollama](https://ollama.com), Claude, Google Gemini, atau API kompatibel OpenAI.

Simpan dan pilih API dari beberapa provider lewat `llmy api set` (disimpan di `~/.config/llmy/api.json`,
hanya terbaca pemilik) atau `/api` di dalam sesi. Memori cukup di `AGENTS.md`: bagian `## Memory`
milik proyek, atau `~/.config/llmy/AGENTS.md` yang terbawa ke semua proyek. Tanpa database.

Tool: `read` (juga per simbol), `ls` (pohon folder dengan ukuran), `head`, `tail`, `grep`, `edit` (juga beberapa bagian sekaligus), `write`,
`bash`, `script` (program Python atau Node untuk perubahan yang sama di banyak file sekaligus; model menerima
diff ringkasnya; `read` ulang atas file yang masih ada di percakapan dijawab "tidak berubah" atau dengan baris yang
berubah saja), `task` (sub-agent dengan context baru), `essence`, `remember`, dan tool internet
`curl`, `github`, `openalex`, `doi`, `datacite`, `spider`, `wikipedia`, `stackoverflow` tanpa kunci; `searxng` bila SearXNG terpasang
(`llmy searxng install` atau menu `llmy setup`: uv, Python, dan SearXNG tanpa container/admin, dinyalakan otomatis) atau
alamatnya diisi; `tavily`, `exa`, `linkup`, `firecrawl`, `scopus`, `wos`, dan
`brightdata` muncul bila kuncinya ada (env, atau menu `llmy setup` baris "Kunci tool internet"). Halaman panjang dibagi per bagian; dengan `find`, llmy memilih
paragraf yang paling cocok secara lokal (BM25), dan halaman yang sudah diambil tidak diambil ulang. Setiap tindakan ditanya, kecuali dengan `--allow` atau
mode auto (`--auto`, `/auto`, Shift+Tab).

Bahasa utama: Rust, JavaScript (croot.js), LaTeX, dan Python. Setelah edit, llmy sendiri menjalankan
pemeriksaan proyek (`cargo check`, `node --check`, kompilasi draft LaTeX, `py_compile`, juga `go build`, `tsc`,
atau `--verify <perintah>`) dan memberikan galatnya ke model. Isi file yang sudah gagal ditolak bila ditulis lagi.

Provider gratis (Groq, Cerebras, OpenRouter `:free`, Cohere, NVIDIA NIM, Cloudflare Workers AI,
Z.ai dan Zhipu BigModel (GLM Flash), Google AI Studio, Kilo, serta DeepSeek yang berbayar) bisa
dipasang lewat menu `llmy setup` (di dalam sesi: `/setup`; terbuka sendiri saat pertama kali bila belum ada
provider dan Ollama tidak jalan), atau cukup lewat env kuncinya (`GROQ_API_KEY`, `ZAI_API_KEY`, ...).
`--fallback a,b` berpindah ke model lain saat kuota habis.

Alur bawaan: satu loop, satu model. `--mode bdi` membagi kerja: perencana (bisa model lain, `--plan`)
memecah tugas, tiap tujuan dikerjakan pekerja dengan context baru, llmy memverifikasi, dan file
dikembalikan bila buntu. `/undo` mengembalikan file yang diubah giliran terakhir, termasuk lewat `bash`.

Harness: saat model menyatakan selesai, llmy menjalankan uji proyek dan mengembalikan kegagalannya ke model;
galat pemeriksaan disertai potongan kode di lokasinya (16 tugas, qwen3.5:9b: 33/48 → 45/48 benar); peta proyek
opsional (`LLMY_MAP=on`); `edit` toleran indentasi; penjaga antarmuka (tulis ulang file yang belum dibaca dan
`export` -> `module.exports` ditolak; nama publik yang hilang atau berubah diperingatkan; `LLMY_IFACE=off`); deteksi siklus panggilan (`LLMY_CYCLE=off`); batas waktu dengan peringatan 80% (`LLMY_BUDGET`);
git wajib (folder di-`git init` bila belum; snapshot di `refs/llmy/<sesi>` tanpa menyentuh branch/index; macet ->
file llmy kembali ke versi dengan uji lulus terbanyak);
argumen tool yang cacat diperbaiki; sub-agent baca-saja berjalan paralel; `llmy stats` meringkas metrik lokal.

Model lokal tanpa API (data tidak keluar komputer): `curl -fsSL https://ll.my.id/lokal.sh | sh` (Windows: `irm https://ll.my.id/lokal.ps1 | iex`)
memasang llama.cpp (build CUDA/Vulkan menurut driver, checksum diperiksa), Qwen abliterated 9B atau 27B (commit Hugging Face dipatok,
sha256), perintah `qwen-lokal start|stop|status|log`, dan profil `lokal` di llmy; llmy membaca ukuran context dari server llama.cpp.

Dokumen rumit (tabel, rumus, dua kolom, hasil scan): atur `LLMY_OXR_URL=http://host:8192` ke layanan [OXR](https://github.com/SoMarkAI/OXR)
lokal, dan tool `pdf` memakainya (PDF/gambar jadi Markdown), tetap di jaringan sendiri. Tanpa variabel itu, `pdf` memakai PDFium bawaan.
`LLMY_OXR_KEY` opsional.

Proxy: `--proxy`/`LLMY_PROXY` atau `HTTPS_PROXY`/`HTTP_PROXY`/`ALL_PROXY`/`NO_PROXY` (Windows: juga proxy sistem). `http://`, `https://`,
`socks5://`, `socks5h://` (DNS lewat proxy), login `user:password@`; berlaku untuk model API, tool internet, pembaruan, Telegram, dan
perintah yang dijalankan model. Proxy yang gagal tidak pernah diganti koneksi langsung; alamat komputer ini selalu langsung. CA tambahan:
`LLMY_CA_CERT`.

Browser: tool `browser` lewat [ekstensi Chrome](https://ll.my.id/extensions/) llmy, dipasang dengan `/chrome`, `llmy chrome install`, atau
ditawarkan saat permintaan butuh browser Anda; izin sendiri (`--allow browser`).

Skill buatan sendiri: sesudah koreksi pengguna, skill yang dipakai lalu gagal, atau pekerjaan panjang yang sempat gagal, llmy meninjau sesi
di latar dan mengusulkan skill baru atau perbaikan skill yang dipakai (juga yang dipasang dari katalog atau zip). Model mengusulkan, kode yang
memeriksa dan menulis: perintah dan URL harus pernah muncul di sesi, tanpa kunci dan path lokal, versi lama disimpan. Ditanya dulu;
`/skill belajar on|auto|off`, `/skill buatan|kembalikan|kunci|buka`, `LLMY_SKILL_BELAJAR` (di `-p` hanya `auto`).

Desktop: tool `desktop` lewat [m0x](https://github.com/n0z0/m0x) (mouse, keyboard, tangkapan layar, `jiggle` penjaga layar), dipasang
dengan `llmy m0x install` atau `/m0x`, izin sendiri (`--allow desktop`). GitHub: buat, isi, ubah, fork, clone, hapus repo lewat `gh` yang
login dengan token Anda (panduan izin token per operasi di situs).

Instalasi dan manual: <https://ll.my.id>

```sh
curl -fsSL https://ll.my.id/install.sh | sh   # Linux, macOS
irm https://ll.my.id/install.ps1 | iex        # Windows PowerShell
```

Dari sumber (Rust 1.91+ dan compiler C):

```sh
cargo install --locked --git https://github.com/llm-y/agent
```

## Pengembangan

```sh
cargo clippy --all-targets && cargo test && cargo build --release
```

Push ke `main` yang mengubah kode otomatis diuji, diberi tag, dan dirilis untuk Linux, macOS,
dan Windows (`.github/workflows/release.yml`). Pesan commit menentukan versinya: `feat:` atau
`#minor` menaikkan minor, `#major` menaikkan major, selain itu patch.

Lisensi GPL-3.0.

Gerbang sumber: DOI di jawaban akhir diperiksa ke hasil tool giliran itu, lalu Crossref dan DataCite (ada? judulnya
cocok?), dan ke Scopus/Web of Science bila jawaban menyebutnya; yang gagal dikembalikan ke model sekali, lalu
ditandai untuk pengguna. Tanpa memanggil model. `LLMY_SUMBER=tandai|off`.

Python lewat uv bila tersedia: uji proyek `uv run ... pytest` (pytest selalu ada, dependensi dari `.venv`/`uv.lock`/
`requirements.txt`), `script` lewat `uv run --no-project`, `pip install` di `bash` dialihkan ke `.venv`; cadangan
`python3` bila uv tidak siap. `LLMY_PYTHON=system` mematikannya.

`/model` tanpa argumen membuka menu pilihan model dari semua provider yang terpasang. Judul tab terminal mengikuti
keadaan llmy (ikon beranimasi saat bekerja; `LLMY_TITLE=off`). Ollama bisa di domain mana pun (`--url`, `LLMY_URL`,
profil); kunci (`OLLAMA_API_KEY` atau profil) hanya dikirim lewat https, untuk Ollama Cloud atau proxy berautentikasi.

