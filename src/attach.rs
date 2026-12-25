//! Berkas yang ikut dikirim bersama pesan. Batasnya sama dengan gateway
//! (`attachment_policy.py`), dicek di sini supaya galatnya muncul sebelum kirim.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context as _, Result};

const MB: u64 = 1024 * 1024;
const MAX_FILES: usize = 4;
const MAX_FILE: u64 = 6 * MB;
const MAX_VIDEO: u64 = 20 * MB;
const MAX_TOTAL: u64 = 24 * MB;

#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    Path(PathBuf),
    Bytes(Vec<u8>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Attachment {
    pub name: String,
    pub mime: &'static str,
    pub size: u64,
    pub source: Source,
}

impl Attachment {
    pub fn from_path(path: &Path) -> Result<Self> {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let info = std::fs::metadata(path).map_err(|err| unreadable(&name, &err))?;
        if !info.is_file() {
            bail!(trf!("{name} adalah folder. Lampirkan berkasnya satu per satu.", "{name} is a folder. Attach its files one by one."));
        }
        let mime = mime_for(&name).ok_or_else(|| anyhow!(trf!("Jenis berkas {name} belum didukung gateway.", "The gateway does not support this file type: {name}.")))?;
        Ok(Self { name, mime, size: info.len(), source: Source::Path(path.to_path_buf()) })
    }

    /// Gambar dari papan klip. Format yang ditolak gateway diubah ke PNG.
    pub fn from_image(mime: &str, bytes: Vec<u8>) -> Result<Self> {
        let (mime, bytes) = match mime {
            "image/png" => ("image/png", bytes),
            "image/jpeg" => ("image/jpeg", bytes),
            "image/webp" => ("image/webp", bytes),
            "image/gif" => ("image/gif", bytes),
            _ => ("image/png", png(&image::load_from_memory(&bytes).context(tr!("Gambar di papan klip tidak bisa dibaca", "The image on the clipboard could not be read"))?)?),
        };
        let name = format!("tempelan.{}", mime.trim_start_matches("image/"));
        Ok(Self { name, mime, size: bytes.len() as u64, source: Source::Bytes(bytes) })
    }

    pub fn is_image(&self) -> bool {
        self.mime.starts_with("image/")
    }

    pub fn is_video(&self) -> bool {
        self.mime.starts_with("video/")
    }
}

/// Galat Windows berbahasa sistem, jadi sebabnya ditulis ulang di sini.
pub fn unreadable(name: &str, err: &std::io::Error) -> anyhow::Error {
    match err.kind() {
        std::io::ErrorKind::NotFound => anyhow!(trf!("{name} tidak ditemukan. Mungkin sudah dipindahkan atau dihapus.", "{name} was not found. It may have been moved or deleted.")),
        std::io::ErrorKind::PermissionDenied => anyhow!(trf!("{name} tidak boleh dibaca oleh aplikasi ini.", "This app is not allowed to read {name}.")),
        // 32: sedang dikunci program lain.
        _ if err.raw_os_error() == Some(32) => anyhow!(trf!("{name} sedang dipakai program lain.", "{name} is in use by another program.")),
        _ => anyhow!(trf!("{name} tidak bisa dibaca: {err}", "{name} could not be read: {err}")),
    }
}

/// Tambahkan satu berkas kalau semuanya masih di dalam batas.
pub fn add(list: &mut Vec<Attachment>, item: Attachment) -> Result<()> {
    if list.iter().any(|a| a.source == item.source) {
        return Ok(());
    }
    if item.size == 0 {
        bail!(trf!("{} kosong.", "{} is empty.", item.name));
    }
    let limit = if item.is_video() { MAX_VIDEO } else { MAX_FILE };
    if item.size > limit {
        bail!(trf!("{} berukuran {}, batasnya {}.", "{} is {}, the limit is {}.", item.name, size_label(item.size), size_label(limit)));
    }
    let videos = list.iter().filter(|a| a.is_video()).count();
    if item.is_video() {
        if videos > 0 {
            bail!(tr!("Hanya satu video per pesan.", "Only one video per message."));
        }
    } else {
        if list.len() - videos >= MAX_FILES {
            bail!(trf!("Paling banyak {MAX_FILES} berkas per pesan.", "At most {MAX_FILES} files per message."));
        }
        let total: u64 = list.iter().filter(|a| !a.is_video()).map(|a| a.size).sum();
        if total + item.size > MAX_TOTAL {
            bail!(trf!("Jumlah ukuran lampiran melewati {}.", "The attachments add up to more than {}.", size_label(MAX_TOTAL)));
        }
    }
    list.push(item);
    Ok(())
}

pub fn size_label(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < MB {
        format!("{} KB", bytes / 1024)
    } else {
        format!("{:.1} MB", bytes as f64 / MB as f64).replace('.', ",")
    }
}

fn mime_for(name: &str) -> Option<&'static str> {
    let ext = name.rsplit_once('.')?.1.to_lowercase();
    Some(match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "pdf" => "application/pdf",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "json" => "application/json",
        "xml" => "application/xml",
        "yaml" | "yml" => "application/yaml",
        "toml" => "application/toml",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "md" => "text/markdown",
        "txt" | "log" | "ini" | "cfg" | "srt" | "vtt" | "sql" | "py" | "rs" | "js" | "ts" | "css" | "sh" | "ps1" | "bat"
        | "c" | "h" | "cpp" | "java" | "go" | "php" | "rb" | "tex" => "text/plain",
        _ => return None,
    })
}

fn png(image: &image::DynamicImage) -> Result<Vec<u8>> {
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png)?;
    Ok(out.into_inner())
}

/// Versi kecil untuk ditampilkan. Gambar asli tidak disimpan di memori.
pub fn thumbnail(bytes: &[u8]) -> Result<Vec<u8>> {
    shrink(bytes, 640, 480)
}

/// PNG yang muat di dalam kotak ini.
pub fn shrink(bytes: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16_000);
    limits.max_image_height = Some(16_000);
    limits.max_alloc = Some(256 * MB);
    reader.limits(limits);
    let image = reader.decode()?;
    png(&if image.width() > width || image.height() > height { image.thumbnail(width, height) } else { image })
}

/// Ukuran tampil PNG di dalam kotak, tanpa memperbesar. Dibaca dari kepala berkas.
pub fn fit(png: &[u8], max_w: f32, max_h: f32) -> (f32, f32) {
    let side = |at: usize| png.get(at..at + 4).map_or(1, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]])).max(1) as f32;
    let (w, h) = (side(16), side(20));
    let scale = (max_w / w).min(max_h / h).min(1.);
    (w * scale, h * scale)
}

/// Nama tanpa kode acak 12 digit yang ditambahkan gateway saat menyimpan.
pub fn display_name(name: &str) -> &str {
    match name.split_once('_') {
        Some((id, rest)) if id.len() == 12 && !rest.is_empty() && id.bytes().all(|b| b.is_ascii_hexdigit()) => rest,
        _ => name,
    }
}

/// Dibuka langsung hanya kalau jenisnya tidak bisa menjalankan apa pun.
/// Selain itu cukup ditunjukkan di folder.
pub fn opens_safely(name: &str) -> bool {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default();
    matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "mp4" | "webm" | "mov" | "mp3" | "wav" | "pdf" | "txt" | "md" | "csv" | "docx" | "xlsx" | "pptx"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_is_explained() {
        let err = Attachment::from_path(Path::new("tidak-ada-uji.txt")).unwrap_err();
        assert_eq!(format!("{err:#}"), "tidak-ada-uji.txt tidak ditemukan. Mungkin sudah dipindahkan atau dihapus.");
    }

    fn file(name: &str, size: u64) -> Attachment {
        Attachment { name: name.into(), mime: mime_for(name).unwrap(), size, source: Source::Path(name.into()) }
    }

    #[test]
    fn limits_match_the_gateway() {
        let mut list = Vec::new();
        assert!(add(&mut list, file("besar.pdf", 7 * MB)).is_err());
        assert!(add(&mut list, file("kosong.txt", 0)).is_err());
        for i in 0..4 {
            add(&mut list, file(&format!("{i}.png"), 10)).unwrap();
        }
        add(&mut list, file("0.png", 10)).unwrap();
        assert_eq!(list.len(), 4);
        assert!(add(&mut list, file("lima.png", 10)).is_err());
        add(&mut list, file("klip.mp4", 19 * MB)).unwrap();
        assert!(add(&mut list, file("dua.mp4", 10)).is_err());
    }

    #[test]
    fn names_and_types() {
        assert_eq!(display_name("01c10002c33a_catatan.pdf"), "catatan.pdf");
        assert_eq!(display_name("laporan_akhir.pdf"), "laporan_akhir.pdf");
        assert_eq!(mime_for("a.exe"), None);
        assert!(!opens_safely("a.bat") && !opens_safely("a.html") && opens_safely("a.PDF"));
    }

    #[test]
    fn thumbnails_shrink() {
        let big = png(&image::DynamicImage::new_rgb8(2000, 1000)).unwrap();
        let small = image::load_from_memory(&thumbnail(&big).unwrap()).unwrap();
        assert_eq!((small.width(), small.height()), (640, 320));
        assert_eq!(fit(&big, 300., 220.), (300., 150.));
        assert_eq!(Attachment::from_image("image/png", big).unwrap().name, "tempelan.png");
    }
}
