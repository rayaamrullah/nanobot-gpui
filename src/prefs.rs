//! Setelan tampilan milik aplikasi ini, terpisah dari config nanobot.

use std::path::PathBuf;

use gpui_kit::{App, Global};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Look {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub theme: Look,
    /// Ukuran huruf percakapan dalam piksel.
    pub text: f32,
    pub by_project: bool,
    pub english: bool,
    /// Bunyi saat jawaban selesai.
    pub sound: bool,
    /// Langkah agent langsung terbuka, bukan terlipat.
    pub steps_open: bool,
    /// Kartu pratinjau tautan. Bawaannya mati: situsnya jadi tahu ada yang membuka.
    pub links: bool,
    /// Salinan gambar latar milik aplikasi ini.
    pub backdrop: Option<String>,
    /// Lapisan di atas gambar latar lebih tipis.
    pub backdrop_clear: bool,
}

impl Global for Prefs {}

impl Default for Prefs {
    fn default() -> Self {
        Self { theme: Look::System, text: 15., by_project: false, english: false, sound: false, steps_open: false, links: false, backdrop: None, backdrop_clear: false }
    }
}

pub fn sizes() -> [(&'static str, f32); 4] {
    [
        (tr!("Kecil", "Small"), 14.),
        (tr!("Sedang", "Medium"), 15.),
        (tr!("Besar", "Large"), 17.),
        (tr!("Sangat besar", "Extra large"), 19.),
    ]
}

/// `NANOBOT_GUI_PREFS` menunjuk berkas lain; dipakai untuk uji.
fn path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("NANOBOT_GUI_PREFS").filter(|p| !p.is_empty()) {
        return Some(path.into());
    }
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("nanobot-gpui").join("tampilan.json"))
}

fn parse(raw: &str) -> Prefs {
    let mut prefs: Prefs = serde_json::from_str(raw.trim_start_matches('\u{feff}')).unwrap_or_default();
    prefs.text = if prefs.text.is_finite() { prefs.text.clamp(12., 24.) } else { 15. };
    prefs
}

/// Berkas yang hilang atau rusak berarti setelan bawaan.
pub fn load() -> Prefs {
    let prefs = path().and_then(|p| std::fs::read_to_string(p).ok()).map(|raw| parse(&raw)).unwrap_or_default();
    crate::lang::set(prefs.english);
    prefs
}

pub fn get(cx: &App) -> Prefs {
    cx.try_global::<Prefs>().cloned().unwrap_or_default()
}

pub fn save(prefs: Prefs, cx: &mut App) -> std::io::Result<()> {
    let raw = serde_json::to_string_pretty(&prefs)?;
    crate::lang::set(prefs.english);
    cx.set_global(prefs);
    let path = path().ok_or_else(|| std::io::Error::other(tr!("folder setelan tidak ditemukan", "settings folder not found")))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, raw)
}

/// Simpan salinan yang sudah dikecilkan, supaya hemat RAM dan tidak hilang
/// kalau berkas aslinya dipindah.
pub fn keep_backdrop(source: &std::path::Path) -> anyhow::Result<String> {
    let dir = path().and_then(|p| p.parent().map(PathBuf::from)).ok_or_else(|| anyhow::anyhow!("%APPDATA%"))?;
    keep_in(source, &dir)
}

fn keep_in(source: &std::path::Path, dir: &std::path::Path) -> anyhow::Result<String> {
    let png = crate::attach::shrink(&std::fs::read(source)?, 1_920, 1_920)?;
    std::fs::create_dir_all(dir)?;
    let target = dir.join(format!("latar-{}.png", chrono::Local::now().timestamp_millis()));
    std::fs::write(&target, png)?;
    Ok(target.to_string_lossy().into_owned())
}

/// Hanya berkas `latar-*.png` di folder setelan yang boleh dihapus.
pub fn forget_backdrop(old: &str) {
    if let Some(dir) = path().as_deref().and_then(|p| p.parent()) {
        forget_in(old, dir);
    }
}

fn forget_in(old: &str, dir: &std::path::Path) {
    let old = PathBuf::from(old);
    let ours = old.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("latar-") && n.ends_with(".png"));
    if ours && old.parent() == Some(dir) {
        let _ = std::fs::remove_file(old);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_our_own_copy_is_removed() {
        let root = std::env::temp_dir().join(format!("nanobot-gpui-latar-{}", std::process::id()));
        let own = root.join("setelan");
        std::fs::create_dir_all(&root).unwrap();
        let source = root.join("latar-asli.png");
        image::RgbImage::new(4_000, 100).save(&source).unwrap();
        let copy = keep_in(&source, &own).unwrap();
        assert_eq!(image::image_dimensions(&copy).unwrap().0, 1_920);
        forget_in(source.to_str().unwrap(), &own);
        assert!(source.exists());
        forget_in(&copy, &own);
        assert!(!std::path::Path::new(&copy).exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn damaged_or_old_files_still_open() {
        assert_eq!(parse("rusak"), Prefs::default());
        assert_eq!(parse(r#"{"theme":"dark","baru":1}"#), Prefs { theme: Look::Dark, ..Prefs::default() });
        assert_eq!(parse(r#"{"text":900}"#).text, 24.);
    }
}
