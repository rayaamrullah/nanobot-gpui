# Desain

Arah: tenang, jawaban jadi pusat. Token ada di `src/look.rs`.

- **Warna:** gelapnya hangat, cokelat arang (`#1D1916`) dengan teks krem dan aksen madu (`#E0A766`). Terangnya netral bernuansa hijau tipis dengan aksen hijau pinus (`#1D6B57`). Aksen hanya untuk kirim, tautan, kursor, dan status berjalan. Tema ikut Windows; `NANOBOT_GUI_THEME=light|dark` memaksa.
- **Huruf:** Segoe UI Variable, jatuh ke Segoe UI. Jawaban 15px dengan jarak baris 1,65; antarmuka 14px; keterangan 12px. Kode Cascadia Code atau Consolas.
- **Ukuran:** sidebar 256px, kolom baca maksimum 744px, baris daftar 34px, radius 7px dan 12px.
- **Aktivitas tool:** satu baris per giliran ("8 langkah · 23 dtk"), dibuka kalau perlu. Narasi antara ikut terlipat (`src/transcript.rs`).
- **Pesan user:** gelembung kanan. Jawaban tanpa gelembung.
- **Gerak:** hanya spinner dan pudar teks saat streaming.
