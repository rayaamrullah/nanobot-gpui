# nanobot-gpui

Klien desktop nanobot dengan GPUI. Gateway harus menyala (`nanobot gateway`).

    cargo run --release
    cargo test

Pintasan di Desktop dan Start Menu dibuat sekali saja, setelah build rilis:

    powershell -ExecutionPolicy Bypass -File assets\pintasan.ps1

Alamat dan rahasia dibaca dari `~/.nanobot/config.json`, tidak pernah ditulis.

| Pintasan | Fungsi |
|---|---|
| Ctrl N | Topik baru |
| Ctrl K | Cari topik |
| Ctrl B | Tampilkan atau sembunyikan daftar topik |
| Ctrl L | Fokus ke kotak pesan |
| Enter, Shift Enter | Kirim, baris baru |

`src/worker.rs` memegang jaringan, `src/transcript.rs` mengubah event jadi blok,
`src/view.rs` menggambar. Modul protokol lain disalin dari `../nanobot-gui-rs`.
