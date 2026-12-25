"""Menggambar ikon aplikasi: gelembung chat dengan dua mata. Jalankan: python assets/ikon.py"""
import pathlib
from PIL import Image, ImageDraw

COKELAT, MADU = (0x3B, 0x2A, 0x1E, 255), (0xE0, 0xA7, 0x66, 255)
UKURAN = (16, 20, 24, 32, 40, 48, 64, 128, 256)


def gambar(n):
    k = 8  # digambar besar lalu dikecilkan supaya tepinya halus
    s = n * k
    im = Image.new("RGBA", (s, s))
    d = ImageDraw.Draw(im)
    p = lambda *v: [round(x * n) * k if n <= 24 else x * s for x in v]
    d.rounded_rectangle([0, 0, s - 1, s - 1], s * 0.22, COKELAT)
    d.rounded_rectangle(p(0.19, 0.22, 0.81, 0.69), s * 0.15, MADU)
    d.polygon([(s * 0.30, s * 0.62), (s * 0.30, s * 0.85), (s * 0.54, s * 0.66)], MADU)
    for x in (0.34, 0.57):
        d.rounded_rectangle(p(x, 0.36, x + 0.09, 0.55), s * 0.045, COKELAT)
    return im.resize((n, n), Image.LANCZOS)


if __name__ == "__main__":
    semua = [gambar(n) for n in UKURAN]
    tujuan = pathlib.Path(__file__).with_name("nanobot.ico")
    semua[-1].save(tujuan, sizes=[(n, n) for n in UKURAN], append_images=semua[:-1])
