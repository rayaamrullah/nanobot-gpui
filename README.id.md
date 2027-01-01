<div align="center">

<img src="docs/icon.png" width="96" alt="Ikon nanobot GPUI">

# nanobot GPUI

**Klien desktop [nanobot](https://github.com/HKUDS/nanobot) tanpa browser di dalamnya.**

Ditulis dengan Rust dan [GPUI](https://github.com/zed-industries/zed), digambar langsung lewat DirectX.

[Unduh untuk Windows](https://github.com/rayaamrullah/nanobot-gpui/releases/latest) · [English](README.md)

</div>

![Jendela nanobot GPUI bertema gelap: jawaban berisi tabel dan diagram](docs/dark.png)

Aplikasi ini menyambung ke gateway nanobot yang sudah berjalan di komputermu. Sesi, model, dan agent tetap diurus gateway. Yang diganti hanya jendelanya.

## Yang bisa dilakukan

- **Baca jawaban dengan nyaman.** Tabel, kode, dan diagram Mermaid tampil di kolom baca. Diagram digambar di komputermu, tidak dikirim ke layanan lain.
- **Lihat kerja agent seperlunya.** Puluhan langkah dilipat jadi satu baris, misalnya "8 langkah · 23 dtk", dan bisa dibuka.
- **Balas beberapa pesan sekaligus.** Tiap pesan yang dibalas diberi nomor, jadi kamu cukup menulis "yang kedua: setuju".
- **Atur topik.** Cari sampai ke isi pesan, sematkan, cabangkan, arsipkan, dan buka sampai empat topik berdampingan.
- **Antre pesan.** Pesan yang dikirim saat agent sibuk menunggu gilirannya.
- **Kelola jadwal.** Lihat, ubah, jeda, dan jalankan automation, termasuk dalam kalender.
- **Lampirkan berkas dan bicara.** Tempel, seret, atau rekam suara.

Percakapan Signal dan Telegram juga bisa dibaca. Balasan dari aplikasi ini hanya tampil di sini, tidak terkirim ke sana.

![Membalas tiga pesan sekaligus, masing-masing bernomor](docs/reply.png)

Tema mengikuti Windows, atau dipilih sendiri di menu Settings. Bahasa bawaannya Inggris; bahasa Indonesia bisa dipilih di menu Settings.

![Jendela yang sama dengan tema terang](docs/light.png)

## Ukuran

Diukur di satu laptop Windows 11, build rilis:

| | |
|---|---|
| Jendela muncul | sekitar 0,4 detik |
| RAM | 77 sampai 95 MB di pemakaian biasa |
| Ukuran berkas | sekitar 67 MB, hampir separuhnya perender Mermaid |

## Mulai

Yang dibutuhkan: Windows 11 dan nanobot yang gateway serta WebUI-nya sudah aktif.

1. Unduh `nanobot-gpui.exe` dari [rilis terbaru](https://github.com/rayaamrullah/nanobot-gpui/releases/latest). Tidak ada installer, jadi taruh di folder mana saja.
2. Nyalakan gateway dengan `nanobot gateway`.
3. Buka `nanobot-gpui.exe`.

Berkasnya belum ditandatangani, jadi Windows SmartScreen mungkin memberi peringatan. Pilih **More info**, lalu **Run anyway**, atau bangun sendiri.

Alamat dan rahasianya dibaca dari `~/.nanobot/config.json`. Berkas itu tidak pernah diubah langsung oleh aplikasi ini.

### Bangun sendiri

Yang dibutuhkan: [Rust](https://rustup.rs) dengan toolchain MSVC.

```powershell
git clone https://github.com/rayaamrullah/nanobot-gpui
cd nanobot-gpui
cargo build --release
powershell -ExecutionPolicy Bypass -File assets\shortcuts.ps1
```

Baris terakhir membuat pintasan "nanobot GPUI" di Desktop dan Start Menu. Pintasan itu mengarah ke folder `target\release`, jadi jangan hapus foldernya.

### Pintasan keyboard

| Pintasan | Fungsi |
|---|---|
| Ctrl N | Topik baru |
| Ctrl K | Cari topik dan isi pesan |
| Ctrl B | Tampilkan atau sembunyikan daftar topik |
| Ctrl L | Fokus ke kotak pesan |
| Alt ↑, Alt ↓ | Lompat ke pesanmu sebelum atau sesudahnya |
| Enter, Shift Enter | Kirim, baris baru |

## Batasan

- Diuji dengan nanobot 0.5.1. Protokol WebUI nanobot bisa berubah kapan saja, dan versi lain mungkin tidak cocok.
- Hanya dicoba di Windows 11.
- Kunci akses, penyedia model, channel, MCP, dan pemasangan skill tetap diatur lewat WebUI.
- Draf dan antrean pesan hilang saat aplikasi ditutup.
- Rekaman suara diubah jadi teks oleh layanan transkripsi yang kamu pasang di nanobot.
- Mikrofon sungguhan dan server jarak jauh lewat SSH belum teruji penuh.

## Tentang proyek ini

Ini proyek pribadi dan tidak berafiliasi dengan tim nanobot. Kodenya vibe coded: ditulis oleh Claude, sedangkan arah, keputusan, dan uji pakainya dari saya. Laporan bug boleh, tetapi tidak ada janji kapan dijawab.

Catatan desain ada di [DESIGN.md](DESIGN.md). Jaringan dipegang `src/worker.rs`, event diubah jadi blok di `src/transcript.rs`, dan tampilannya digambar mulai dari `src/view.rs`. Tes dijalankan dengan `cargo test`.

Lisensi: [MIT](LICENSE).
