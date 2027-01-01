//! Bahasa antarmuka. Kedua teks ditulis berdampingan di tempat pemakaiannya,
//! jadi terjemahan yang hilang atau salah isian ketahuan saat kompilasi.

use std::sync::atomic::{AtomicBool, Ordering};

// Bawaannya Inggris. Tes memeriksa teks Indonesia, jadi mulai dari sana.
static ENGLISH: AtomicBool = AtomicBool::new(!cfg!(test));

pub fn english() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}

pub fn set(english: bool) {
    ENGLISH.store(english, Ordering::Relaxed);
}

/// Kode yang dikirim ke gateway supaya balasan perintahnya sebahasa.
pub fn code() -> &'static str {
    if english() { "en" } else { "id" }
}

/// "1 steps" jadi "1 step"; bahasa Indonesia tidak punya bentuk jamak.
pub fn count(text: String) -> String {
    if english() && text.starts_with("1 ") {
        return text.strip_suffix('s').map(str::to_string).unwrap_or(text);
    }
    text
}

macro_rules! tr {
    ($id:literal, $en:literal) => {
        if crate::lang::english() { $en } else { $id }
    };
}

macro_rules! trf {
    ($id:literal, $en:literal $(, $arg:expr)* $(,)?) => {
        if crate::lang::english() { format!($en $(, $arg)*) } else { format!($id $(, $arg)*) }
    };
}
