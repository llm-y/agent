//! Gambar untuk model (2026-12-06, usul pengguna): file atau unduhan dijadikan JPEG/PNG yang diterima semua API (Anthropic paling
//! ketat: <= 5 MB per gambar). Gambar besar diperkecil (sisi terpanjang `MAX_SIDE`), TIFF/BMP diubah ke JPEG lewat crate `image` (Rust
//! murni, hanya dekoder yang dipakai). HEIC/HEIF (foto iPhone) tidak punya dekoder Rust murni: dikonversi program di sistem bila ada
//! (`heif-convert`, ImageMagick, `sips` di macOS, `ffmpeg`), selain itu galat dengan cara memasangnya.

use std::path::Path;
use std::process::{Command, Stdio};

/// Sisi terpanjang gambar yang dikirim: model vision memperkecil lagi ke +-1.000-1.600 px.
const MAX_SIDE: u32 = 2000;
/// Gambar asli yang lebih kecil dari ini dan sisinya <= `MAX_SIDE` dikirim apa adanya (base64 +-4,7 MB, di bawah batas 5 MB).
const PASS_BYTES: usize = 3_500_000;
/// Masukan terbesar yang mau diproses.
pub const MAX_INPUT: u64 = 50 << 20;

#[derive(Debug, PartialEq)]
enum Kind {
    Jpeg,
    Png,
    Gif,
    Webp,
    Tiff,
    Bmp,
    Heic,
    Unknown,
}

fn kind(b: &[u8]) -> Kind {
    match b {
        [0xFF, 0xD8, 0xFF, ..] => Kind::Jpeg,
        [0x89, b'P', b'N', b'G', ..] => Kind::Png,
        [b'G', b'I', b'F', b'8', ..] => Kind::Gif,
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Kind::Webp,
        [b'I', b'I', 42, 0, ..] | [b'M', b'M', 0, 42, ..] => Kind::Tiff,
        [b'B', b'M', ..] => Kind::Bmp,
        _ if b.len() > 12 && &b[4..8] == b"ftyp" && [b"heic", b"heix", b"hevc", b"heim", b"heis", b"mif1", b"msf1", b"avif"].iter().any(|t| &b[8..12] == *t) => Kind::Heic,
        _ => Kind::Unknown,
    }
}

/// Ekstensi file gambar yang dikenali `read`.
pub const EXT: [&str; 9] = ["png", "jpg", "jpeg", "webp", "gif", "tif", "tiff", "bmp", "heic"];

/// Gambar siap kirim (base64) dan keterangan perubahan ("diperkecil dari 4032x3024", dsb.).
pub fn prepare(bytes: &[u8]) -> Result<(String, String), String> {
    let k = kind(bytes);
    if k == Kind::Heic {
        let jpg = heic_to_jpeg(bytes)?;
        let (b, note) = prepare(&jpg)?;
        return Ok((b, format!("HEIC diubah ke JPEG{}", if note.is_empty() { String::new() } else { format!(", {note}") })));
    }
    if k == Kind::Unknown {
        return Err("bukan gambar yang dikenali (png, jpg, webp, gif, tiff, bmp, heic)".into());
    }
    let dims = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok().and_then(|r| r.into_dimensions().ok());
    let small = dims.is_some_and(|(w, h)| w.max(h) <= MAX_SIDE);
    if matches!(k, Kind::Jpeg | Kind::Png | Kind::Gif | Kind::Webp) && bytes.len() <= PASS_BYTES && small {
        return Ok((crate::pdf::b64_of(bytes), String::new()));
    }
    let img = image::load_from_memory(bytes).map_err(|e| format!("gambar tidak bisa dibaca: {e}"))?;
    let (w, h) = (img.width(), img.height());
    let img = if w.max(h) > MAX_SIDE { img.resize(MAX_SIDE, MAX_SIDE, image::imageops::FilterType::Triangle) } else { img };
    let rgb = img.to_rgb8();
    let mut out = vec![];
    jpeg_encoder::Encoder::new(&mut out, 82)
        .encode(rgb.as_raw(), rgb.width() as u16, rgb.height() as u16, jpeg_encoder::ColorType::Rgb)
        .map_err(|e| e.to_string())?;
    let mut note = vec![];
    if matches!(k, Kind::Tiff | Kind::Bmp) {
        note.push(format!("{} diubah ke JPEG", if k == Kind::Tiff { "TIFF" } else { "BMP" }));
    }
    if (rgb.width(), rgb.height()) != (w, h) {
        note.push(format!("diperkecil dari {w}x{h} ke {}x{}", rgb.width(), rgb.height()));
    }
    Ok((crate::pdf::b64_of(&out), note.join(", ")))
}

/// HEIC -> JPEG lewat program di sistem (file sementara di folder state, dihapus sesudahnya).
fn heic_to_jpeg(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let dir = crate::sys::state_dir().unwrap_or_else(std::env::temp_dir).join("gambar-tmp");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let id = format!("{:016x}", crate::sys::fnv(bytes));
    let (src, dst) = (dir.join(format!("{id}.heic")), dir.join(format!("{id}.jpg")));
    std::fs::write(&src, bytes).map_err(|e| e.to_string())?;
    let s = src.to_string_lossy().into_owned();
    let d = dst.to_string_lossy().into_owned();
    let tries: [(&str, Vec<&str>); 5] = [
        ("heif-convert", vec![&s, &d]),
        ("magick", vec![&s, &d]),
        ("convert", vec![&s, &d]),
        ("sips", vec!["-s", "format", "jpeg", &s, "--out", &d]),
        ("ffmpeg", vec!["-loglevel", "error", "-y", "-i", &s, &d]),
    ];
    let mut out = None;
    for (prog, args) in tries.iter() {
        if crate::sys::which(prog).is_none() {
            continue;
        }
        let ok = Command::new(prog).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
        if ok && let Ok(b) = std::fs::read(&dst) {
            out = Some(b);
            break;
        }
    }
    let _ = std::fs::remove_file(&src);
    let _ = std::fs::remove_file(&dst);
    out.ok_or_else(|| {
        let how = if cfg!(target_os = "macos") { "sips bawaan macOS seharusnya ada" } else if cfg!(windows) { "pasang ImageMagick (winget install ImageMagick.ImageMagick)" } else { "pasang libheif-examples (heif-convert) atau imagemagick" };
        format!("foto HEIC butuh program pengubah di sistem: {how}; atau ubah dulu ke JPG")
    })
}

/// Baca file gambar dan siapkan.
pub fn from_file(path: &Path) -> Result<(String, String), String> {
    let m = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if m.len() > MAX_INPUT {
        return Err(format!("terlalu besar ({} MB > {} MB)", m.len() >> 20, MAX_INPUT >> 20));
    }
    prepare(&std::fs::read(path).map_err(|e| e.to_string())?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbImage::from_pixel(w, h, image::Rgb([200, 30, 30]));
        let mut b = vec![];
        image::DynamicImage::ImageRgb8(img).write_to(&mut std::io::Cursor::new(&mut b), image::ImageFormat::Png).unwrap();
        b
    }

    #[test]
    fn jenis_dan_ukuran() {
        assert_eq!(kind(b"\xFF\xD8\xFF\xE0"), Kind::Jpeg);
        assert_eq!(kind(b"\0\0\0\x18ftypheic\0\0"), Kind::Heic);
        assert_eq!(kind(b"BM\0\0"), Kind::Bmp);
        // Kecil: apa adanya.
        let small = png(100, 50);
        assert_eq!(prepare(&small).unwrap(), (crate::pdf::b64_of(&small), String::new()));
        // Besar: diperkecil ke JPEG.
        let (b, note) = prepare(&png(4000, 1000)).unwrap();
        assert!(b.starts_with("/9j/") && note == "diperkecil dari 4000x1000 ke 2000x500", "{note}");
        assert!(prepare(b"bukan gambar").is_err());
    }
}
