#!/usr/bin/env python3
"""icon.py [ВИД.png]: рисует значок приложения в res/ (нужны numpy, ffmpeg и cwebp).

Гора в духе Arch, из основания выглядывает робот в духе Android. Фона нет: под прозрачный адаптивный
значок Android подкладывает чёрное, поэтому это обычная картинка. ВИД.png показывает её на разных обоях.
"""
import pathlib, subprocess, sys, tempfile
import numpy as np

HERE = pathlib.Path(__file__).resolve().parent
N, FINE, SIDE = 192, 3, 59
at = ((np.arange(N * FINE) + 0.5) * SIDE / (N * FINE) - SIDE / 2).astype("f4")
x, y = np.meshgrid(at, at - 3.2)
rgb = lambda h: np.array([int(h[i:i + 2], 16) / 255 for i in (0, 2, 4)], "f4")
BLUE, LIT, SHADE, GREEN, INK = map(rgb, ("1fa2ea", "3cbcff", "1578bd", "35f07f", "060b11"))


def polygon(points):
    near, inside = np.full_like(x, 1e9), np.zeros(x.shape, bool)
    for (ax, ay), (bx, by) in zip(points, points[1:] + points[:1]):
        t = np.clip(((x - ax) * (bx - ax) + (y - ay) * (by - ay)) / ((bx - ax) ** 2 + (by - ay) ** 2), 0, 1)
        near = np.minimum(near, np.hypot(x - ax - t * (bx - ax), y - ay - t * (by - ay)))
        if ay != by:
            inside ^= ((ay > y) != (by > y)) & (x < (bx - ax) * (y - ay) / (by - ay) + ax)
    return np.where(inside, -near, near)


def bend(a, c, b):
    """Дуга от a до b, выгнутая к c."""
    return [tuple((1 - q) ** 2 * a[i] + 2 * q * (1 - q) * c[i] + q * q * b[i] for i in (0, 1)) for q in np.linspace(0, 1, 14)]


def fill(d):
    return np.clip(0.5 - d * (N * FINE / SIDE), 0, 1)[..., None]


# Гора: чуть вогнутые склоны, дуга снизу, две засечки.
slope = [(25.5 * u ** 1.14, -26 + 45.5 * u) for u in np.linspace(0, 1, 24)]
body = polygon(slope + bend((25.5, 19.5), (0, 6.5), (-25.5, 19.5))[1:-1] + [(-a, b) for a, b in reversed(slope)][:-1])
left = polygon(bend((-14, -21), (-5.5, -10.5), (1.2, -6.6)) + bend((1.2, -6.6), (-6, -8.6), (-15, -14.5))[1:])
right = polygon(bend((27, 14.2), (19.5, 10.4), (14.2, 9.6)) + bend((14.2, 9.6), (20, 12.6), (27, 18.6))[1:])
peak = np.maximum(body, np.maximum(-left, -right))
ridge = np.interp(y[:, 0], [-26, -6.6, 1, 8, 20], [0, 1.2, 4.2, 0.8, 3.5])[:, None]
color = SHADE + (LIT - SHADE) * fill(x - ridge)

# Робот: купол с усиками, снизу обрезан дугой горы.
R, CY = 9.6, 12.6


def ear(side):
    ax, ay, bx, by = side * R * 0.40, CY - R * 0.8, side * R * 0.74, CY - R * 1.36
    t = np.clip(((x - ax) * (bx - ax) + (y - ay) * (by - ay)) / ((bx - ax) ** 2 + (by - ay) ** 2), 0, 1)
    return np.hypot(x - ax - t * (bx - ax), y - ay - t * (by - ay)) - R * 0.1


dome = np.minimum(np.maximum(np.hypot(x, y - CY) - R, y - CY), np.maximum(abs(x) - R, abs(y - CY - 3) - 3.2))
head = np.maximum(np.minimum(dome, np.minimum(ear(-1), ear(1))), body)
eyes = np.hypot(abs(x) - R * 0.43, y - CY + R * 0.44) - R * 0.16
o = np.maximum(eyes, 0)[..., None]
face = INK + GREEN * (0.55 * np.exp(-o / 0.8) + 0.22 * np.exp(-o / 3.2))
core = np.exp(-(np.maximum(eyes + 1.1, 0)[..., None] / 0.75) ** 2) * 0.55
face = face * (1 - fill(eyes)) + (GREEN * (1 - core) + core) * fill(eyes)
color = color * (1 - fill(head)) + face * fill(head)

# Свечение яркое у самого края горы и гаснет до края картинки.
solid = fill(peak)
edge = np.clip((SIDE / 2 - np.maximum(abs(x), abs(y + 3.2))) / 3, 0, 1)[..., None]
out = np.maximum(peak, 0)[..., None]
glow = (0.55 * np.exp(-out / 0.9) + 0.35 * np.exp(-out / 2.6)) * edge * (1 - solid)
alpha = solid + glow
light = np.clip(color, 0, 1) * solid + BLUE * glow
shrink = lambda img: img.reshape(N, FINE, N, FINE, -1).mean((1, 3))
light, alpha = shrink(light), shrink(alpha)


def save(img, path):
    img = (np.clip(img, 0, 1) * 255 + 0.5).astype("uint8")
    kind = "rgba" if img.shape[2] == 4 else "rgb24"
    with tempfile.TemporaryDirectory() as t:
        subprocess.run(["ffmpeg", "-loglevel", "error", "-y", "-f", "rawvideo", "-pix_fmt", kind, "-s", f"{img.shape[1]}x{img.shape[0]}", "-i", "-", f"{t}/a.png"], input=img.tobytes(), check=True)
        if path.suffix == ".png":
            path.write_bytes(pathlib.Path(f"{t}/a.png").read_bytes())
        else:
            subprocess.run(["cwebp", "-quiet", "-q", "92", "-alpha_q", "100", f"{t}/a.png", "-o", str(path)], check=True)


out = HERE.parent / "res/mipmap-xxxhdpi"
out.mkdir(parents=True, exist_ok=True)
save(np.concatenate([light / np.maximum(alpha, 1e-4), alpha], -1), out / "ic_launcher.webp")

if len(sys.argv) > 1:
    row = []
    for wall in ("f4f5f7", "0b0d11", "2f6b4f", "c98a5a"):
        cell = np.ones((N + 48, N + 116, 3), "f4") * rgb(wall)
        cell[24:24 + N, 16:16 + N] = cell[24:24 + N, 16:16 + N] * (1 - alpha) + light
        for size, top in ((3, 40), (4, 140)):
            l, a = (v.reshape(N // size, size, N // size, size, -1).mean((1, 3)) for v in (light, alpha))
            spot = cell[top:top + len(l), N + 32:N + 32 + len(l)]
            spot[:] = spot * (1 - a) + l
        row.append(cell)
    save(np.concatenate([np.concatenate(row[:2], 1), np.concatenate(row[2:], 1)]), pathlib.Path(sys.argv[1]))
