//! OXR (SoMark, github.com/SoMarkAI/OXR): pengurai dokumen lokal PDF/gambar menjadi Markdown (tabel jadi HTML, rumus jadi LaTeX,
//! urutan baca). Dipakai sebagai mesin alternatif tool `pdf` bila `LLMY_OXR_URL` diatur ke layanan OXR di komputer ini atau LAN
//! (tanpa kunci; dokumen tidak keluar ke cloud). llmy hanya KLIEN HTTP layanan ini: kode OXR tidak dibundel, jadi lisensi OXR tidak
//! membebani llmy, seperti halnya llmy memakai Ollama/SearXNG/llama.cpp.
//!
//! API: `POST {url}/v1/parse/sync` multipart (`file`, `api_key`, `output_formats=markdown`) -> JSON
//! `{code, message, data:{result:{outputs:{markdown}}}}`; `code != 0` berarti galat (status HTTP tetap 200).

use crate::cancel::Cancel;
use crate::http::{self, Req};
use serde_json::Value;

/// Alamat server OXR dari `LLMY_OXR_URL` (tanpa garis miring akhir). Kosong/takvalid = tidak dipakai (tool `pdf` tetap PDFium).
pub fn url() -> Option<String> {
    let u = crate::provider::env("LLMY_OXR_URL")?;
    let u = u.trim_end_matches('/');
    (!u.is_empty() && http::valid_base(u)).then(|| u.to_string())
}

/// OXR dikonfigurasi, jadi tool `pdf` memakainya alih-alih PDFium.
pub fn enabled() -> bool {
    url().is_some()
}

/// Kunci API opsional; server contoh menerima nilai apa pun. Bawaan "llmy".
fn key() -> String {
    crate::provider::env("LLMY_OXR_KEY").unwrap_or_else(|| "llmy".into())
}

/// Urai `data` (isi PDF/gambar) menjadi Markdown lewat OXR di `LLMY_OXR_URL`.
pub fn parse(name: &str, data: &[u8], cancel: &Cancel) -> Result<String, String> {
    let base = url().ok_or("LLMY_OXR_URL tidak diatur")?;
    post_parse(&base, &key(), name, data, cancel)
}

/// Inti permintaan (base eksplisit, bisa diuji tanpa env).
pub fn post_parse(base: &str, api_key: &str, name: &str, data: &[u8], cancel: &Cancel) -> Result<String, String> {
    let boundary =
        format!("llmy{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
    // Nama file di header bagian: tanpa kutip dan ganti baris.
    let safe: String = name.chars().map(|c| if c == '"' || c == '\\' || c.is_control() { '_' } else { c }).collect();
    let mut body = Vec::with_capacity(data.len() + 512);
    let mut part = |k: &str, v: &str| {
        body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n").as_bytes());
    };
    part("api_key", api_key);
    part("output_formats", "markdown");
    body.extend(
        format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{safe}\"\r\nContent-Type: application/octet-stream\r\n\r\n")
            .as_bytes(),
    );
    body.extend(data);
    body.extend(format!("\r\n--{boundary}--\r\n").as_bytes());
    let headers = [("Content-Type", format!("multipart/form-data; boundary={boundary}"))];
    let req = Req { base, method: "POST", path: "/v1/parse/sync", headers: &headers, body: "" };
    let mut raw = String::new();
    http::upload(&req, &body, cancel, &mut |l| {
        raw.push_str(l);
        raw.push('\n');
        Ok(())
    })
    .map_err(|f| {
        if f.status > 0 {
            format!("OXR di {base}: HTTP {} {}", f.status, f.msg)
        } else {
            format!("OXR di {base}: {} (layanan OXR belum menyala atau tak terjangkau; nyalakan, atau hapus LLMY_OXR_URL)", f.msg)
        }
    })?;
    let v: Value = serde_json::from_str(&raw).map_err(|e| format!("balasan OXR bukan JSON: {e}"))?;
    if v["code"].as_i64().unwrap_or(-1) != 0 {
        return Err(format!("OXR menolak dokumen: {}", v["message"].as_str().unwrap_or("galat tak dikenal")));
    }
    let md = v["data"]["result"]["outputs"]["markdown"].as_str().ok_or("OXR tidak mengembalikan markdown")?;
    if md.trim().is_empty() {
        return Err("OXR mengembalikan markdown kosong".into());
    }
    Ok(md.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// Server OXR tiruan satu-permintaan: balas `reply` (string JSON) untuk POST apa pun. Kembalikan base `http://127.0.0.1:port`.
    /// Membaca seluruh permintaan (header + body sesuai Content-Length) sebelum membalas: di macOS/BSD, menutup soket yang masih
    /// punya byte permintaan belum terbaca memicu RST ("Connection reset by peer"), sehingga klien kehilangan balasan.
    fn mock(reply: &'static str) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = l.accept() {
                let mut data = Vec::new();
                let mut buf = [0u8; 4096];
                let (mut head_end, mut clen) = (None::<usize>, 0usize);
                loop {
                    match s.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            data.extend_from_slice(&buf[..n]);
                            if head_end.is_none()
                                && let Some(p) = data.windows(4).position(|w| w == b"\r\n\r\n")
                            {
                                head_end = Some(p + 4);
                                let head = String::from_utf8_lossy(&data[..p]).to_lowercase();
                                clen = head
                                    .lines()
                                    .find_map(|line| line.strip_prefix("content-length:").and_then(|v| v.trim().parse().ok()))
                                    .unwrap_or(0);
                            }
                            if head_end.is_some_and(|he| data.len() >= he + clen) {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
                let body = reply.as_bytes();
                let _ = s.write_all(
                    format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len())
                        .as_bytes(),
                );
                let _ = s.write_all(body);
                let _ = s.flush();
            }
        });
        base
    }

    #[test]
    fn oxr_markdown_diambil() {
        let base = mock(r##"{"code":0,"message":"ok","warnings":[],"data":{"task_id":"t","error":null,"result":{"file_name":"x.pdf","outputs":{"markdown":"# Judul\n\n| a | b |\n|---|---|\n| 1 | 2 |"}},"metadata":{}}}"##);
        let md = post_parse(&base, "llmy", "x.pdf", b"%PDF-1.4 palsu", &Cancel::default()).unwrap();
        assert!(md.contains("# Judul"), "markdown: {md}");
        assert!(md.contains("| a | b |"));
    }

    #[test]
    fn oxr_code_galat_jadi_err() {
        let base = mock(r##"{"code":1137,"message":"file rusak","warnings":[],"data":null}"##);
        let e = post_parse(&base, "llmy", "x.pdf", b"bukan pdf", &Cancel::default()).unwrap_err();
        assert!(e.contains("file rusak"), "galat: {e}");
    }

    #[test]
    fn oxr_markdown_kosong_jadi_err() {
        let base = mock(r##"{"code":0,"message":"ok","warnings":[],"data":{"task_id":"t","error":null,"result":{"file_name":"x.pdf","outputs":{"markdown":"   "}},"metadata":{}}}"##);
        assert!(post_parse(&base, "llmy", "x.pdf", b"x", &Cancel::default()).is_err());
    }
}
