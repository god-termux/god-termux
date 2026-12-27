#!/usr/bin/env python3
"""icon.py: рисует значок приложения в res/ (нужны numpy, ffmpeg и cwebp).

Холст 108×108 dp, как у адаптивных значков Android; всё важное внутри круга 66 dp.
С аргументом-файлом сохраняет ещё и вид под масками лаунчера.
"""
import pathlib, subprocess, sys, tempfile
import numpy as np

HERE = pathlib.Path(__file__).resolve().parent
N = 432
y, x = (np.mgrid[0:N * 2, 0:N * 2] + 0.5) * 108 / (N * 2) - 54
rgb = lambda h: np.array([int(h[i:i + 2], 16) / 255 for i in (0, 2, 4)])


def box(cx, cy, w, h, r):
    qx, qy = abs(x - cx) - w / 2 + r, abs(y - cy) - h / 2 + r
    return np.hypot(np.maximum(qx, 0), np.maximum(qy, 0)) + np.minimum(np.maximum(qx, qy), 0) - r


def polygon(points):
    near, inside = np.full_like(x, 1e9), np.zeros(x.shape, bool)
    for (ax, ay), (bx, by) in zip(points, points[1:] + points[:1]):
        t = np.clip(((x - ax) * (bx - ax) + (y - ay) * (by - ay)) / ((bx - ax) ** 2 + (by - ay) ** 2), 0, 1)
        near = np.minimum(near, np.hypot(x - ax - t * (bx - ax), y - ay - t * (by - ay)))
        if ay != by:
            inside ^= ((ay > y) != (by > y)) & (x < (bx - ax) * (y - ay) / (by - ay) + ax)
    return np.where(inside, -near, near)


def fill(d):
    return np.clip(0.5 - d * (N * 2 / 108), 0, 1)[..., None]


def lamp(light, d, color, power):
    """Ровная заливка и сдержанное свечение вокруг неё."""
    out = np.maximum(d, 0)[..., None]
    halo = color * power * (0.42 * np.exp(-out / 1.6) + 0.20 * np.exp(-out / 6))
    return (light + halo) * (1 - fill(d)) + fill(d) * color


def small(img):
    return img.reshape(N, 2, N, 2, -1).mean((1, 3))


def save(img, path, quality="92"):
    img = (np.clip(img, 0, 1) * 255 + 0.5).astype("uint8")
    kind = "rgba" if img.shape[2] == 4 else "rgb24"
    with tempfile.TemporaryDirectory() as t:
        subprocess.run(["ffmpeg", "-loglevel", "error", "-y", "-f", "rawvideo", "-pix_fmt", kind, "-s", f"{img.shape[1]}x{img.shape[0]}", "-i", "-", f"{t}/a.png"], input=img.tobytes(), check=True)
        if path.suffix == ".png":
            path.write_bytes(pathlib.Path(f"{t}/a.png").read_bytes())
        else:
            subprocess.run(["cwebp", "-quiet", "-q", quality, "-alpha_q", "100", f"{t}/a.png", "-o", str(path)], check=True)


STYLES = {  # фон сверху и снизу, «>», курсор
    "graphite": ("1a1f27", "0b0e13", "e9eef5", "35e07a"),
    "phosphor": ("0f1a14", "050806", "35f07f", "35f07f"),
    "amber": ("1c1a17", "0b0a08", "f2efe9", "ffab2e"),
}
top, bottom, sign, cursor = (rgb(c) for c in STYLES[sys.argv[2] if len(sys.argv) > 2 else "graphite"])
back = top + (bottom - top) * np.clip((y[..., None] + 36) / 72, 0, 1)

light = np.zeros((N * 2, N * 2, 3))
light = lamp(light, polygon([(1.7, 0), (-12.3, -15.5), (-20.9, -15.5), (-6.9, 0), (-20.9, 15.5), (-12.3, 15.5)]), sign, 0.55 if (sign == cursor).all() else 0.22)
light = lamp(light, box(11.8, 12.7, 19, 5.6, 0.6), cursor, 1.0)
alpha = np.clip(light.max(-1, keepdims=True), 0, 1)
front = np.concatenate([np.minimum(light, 1) / np.maximum(alpha, 1e-4), alpha], -1)
back, front = small(back), small(np.concatenate([front[..., :3] * alpha, alpha], -1))
flat = back * (1 - front[..., 3:]) + front[..., :3]
front[..., :3] /= np.maximum(front[..., 3:], 1e-4)

out = HERE.parent / "res/mipmap-xxxhdpi"
out.mkdir(parents=True, exist_ok=True)
save(back, out / "ic_launcher_back.webp", "80")
save(front, out / "ic_launcher_front.webp")

if len(sys.argv) > 1:
    # Лаунчер показывает середину 72×72 dp под своей маской.
    cut = flat[72:360, 72:360]
    v, u = (np.mgrid[0:288, 0:288] + 0.5) / 144 - 1
    masks = [np.hypot(u, v) < 0.98, (abs(u) ** 5 + abs(v) ** 5) < 0.95]
    grey, gap = np.ones((288, 1, 3)) * 0.9, 24
    row = [np.repeat(grey, gap, 1)]
    for m in masks:
        row += [np.where(m[..., None], cut, 0.9), np.repeat(grey, gap, 1)]
    for size in (4, 6):
        tiny = (np.where(masks[1][..., None], cut, 0.9)).reshape(288 // size, size, 288 // size, size, 3).mean((1, 3))
        pad = np.ones((288, tiny.shape[1], 3)) * 0.9
        pad[100:100 + tiny.shape[0]] = tiny
        row += [pad, np.repeat(grey, gap, 1)]
    save(np.concatenate(row, 1), pathlib.Path(sys.argv[1]))
