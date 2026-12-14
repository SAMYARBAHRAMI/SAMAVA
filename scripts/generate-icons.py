#!/usr/bin/env python3
"""Regenerate every Samava platform icon from the 1024px master.

Source of truth: assets/samava-1024.png (squircle tile, transparent
corners, navy gradient, purple "S", mint play triangle + EQ bars).

Outputs (all derived directly from the master, never chained resizes):
  assets/samava.png                  256px general/desktop icon
  assets/samava.ico                  Windows: 16/24/32/48/64/128/256
  assets/samava_64.rgba              64x64 raw RGBA window icon (egui)
  packaging/linux/share/icons/hicolor/<size>x<size>/apps/
      io.github.samyarbahrami.samava.png
                                     Linux hicolor theme icons
                                     16/24/32/48/64/128/256/512, named
                                     after the app id so the .desktop
                                     Icon= key resolves at every size
                                     (no SVG: there is no vector master,
                                     and a PNG wrapped in SVG would be
                                     a fake scalable icon)
  assets/macos/Samava.iconset/*.png  macOS iconset (10 standard sizes)
  assets/macos/Samava.icns           same artwork packed as .icns
  android/.../mipmap-*/ic_launcher{,_round}.png
                                     legacy launcher icons 48..192
  android/.../drawable-nodpi/ic_launcher_foreground.png
                                     adaptive-icon foreground (432px,
                                     mark fitted inside the 66dp safe
                                     zone so no launcher mask clips it)
  android/.../drawable-nodpi/ic_launcher_monochrome.png
                                     Android 13+ themed-icon silhouette
  fastlane/.../{en-US,fa-IR}/images/icon.png
                                     512px full-bleed store icon

Platform adaptations (intentional, do not "fix" to match pixel-for-pixel):
  * macOS: artwork is scaled to 824px and centred on a transparent
    1024px canvas, per Apple's Big Sur icon grid. A full-bleed tile
    would render visibly larger than native Mac icons.
  * Android adaptive foreground: only the mark (S/triangle/bars) on
    transparency, scaled so every mark pixel lies inside the 66dp
    safe-zone circle; the navy gradient comes from
    drawable/ic_launcher_background.xml.
  * Store icon: master composited over the same navy gradient so the
    corners are opaque/full-bleed (Play/F-Droid apply their own mask).
  * Legacy round icon: the adaptive composition (gradient + mark
    fitted to the safe zone) under a circular mask, so the outer EQ
    bars are not clipped the way a circular crop of the tile would.

Usage:
  python3 scripts/generate-icons.py           # regenerate in place
  python3 scripts/generate-icons.py --check   # verify, write nothing

Requires Pillow (pip install pillow). No network, no other deps.
"""

import io
import struct
import sys
from pathlib import Path

from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent.parent
MASTER_PATH = ROOT / "assets" / "samava-1024.png"

# Sampled from the master / ic_launcher_background.xml (#2E254F -> #151226,
# diagonal top-left to bottom-right).
GRADIENT_TOP = (46, 37, 79)
GRADIENT_BOTTOM = (21, 18, 38)
MARK_COLORS = [(180, 155, 255), (120, 219, 198)]  # purple S/bars, mint

ICO_SIZES = [16, 24, 32, 48, 64, 128, 256]
# freedesktop hicolor sizes. 128 is the AppStream/Flathub floor;
# 512 covers HiDPI docks and software-centre detail pages.
HICOLOR_SIZES = [16, 24, 32, 48, 64, 128, 256, 512]
APP_ID = "io.github.samyarbahrami.samava"
MIPMAPS = {  # density bucket -> legacy launcher size (48dp base)
    "mdpi": 48,
    "hdpi": 72,
    "xhdpi": 96,
    "xxhdpi": 144,
    "xxxhdpi": 192,
}
# macOS iconset filename -> pixel size, and the .icns OSType for it.
ICONSET = [
    ("icon_16x16.png", 16, b"icp4"),
    ("icon_16x16@2x.png", 32, b"ic11"),
    ("icon_32x32.png", 32, b"icp5"),
    ("icon_32x32@2x.png", 64, b"ic12"),
    ("icon_128x128.png", 128, b"ic07"),
    ("icon_128x128@2x.png", 256, b"ic13"),
    ("icon_256x256.png", 256, b"ic08"),
    ("icon_256x256@2x.png", 512, b"ic14"),
    ("icon_512x512.png", 512, b"ic09"),
    ("icon_512x512@2x.png", 1024, b"ic10"),
]
MACOS_ARTWORK = 824  # Apple icon grid: 824px artwork in a 1024px canvas
ADAPTIVE_CANVAS = 432  # 108dp at xxxhdpi (4x)
ADAPTIVE_SAFE_RADIUS = 130  # 66dp safe zone = 264px diameter; 2px margin


def resize(img: Image.Image, size: int) -> Image.Image:
    """Direct LANCZOS resize from the given (master-resolution) image."""
    if img.size == (size, size):
        return img.copy()
    return img.resize((size, size), Image.LANCZOS)


def gradient(size: int) -> Image.Image:
    """Opaque diagonal navy gradient matching the master's tile."""
    img = Image.new("RGB", (size, size))
    px = img.load()
    denom = max(1, 2 * size - 2)
    for y in range(size):
        for x in range(size):
            t = (x + y) / denom
            px[x, y] = tuple(
                round(GRADIENT_TOP[i] + (GRADIENT_BOTTOM[i] - GRADIENT_TOP[i]) * t)
                for i in range(3)
            )
    return img.convert("RGBA")


def full_bleed(master: Image.Image, size: int) -> Image.Image:
    """Master over the navy gradient: opaque corners, no transparency."""
    base = gradient(size)
    base.alpha_composite(resize(master, size))
    return base


def circular_crop(img: Image.Image) -> Image.Image:
    """Apply an antialiased circular alpha mask (legacy round icon)."""
    size = img.width
    ss = 4  # supersample the mask edge
    mask = Image.new("L", (size * ss, size * ss), 0)
    ImageDraw.Draw(mask).ellipse([0, 0, size * ss - 1, size * ss - 1], fill=255)
    mask = mask.resize((size, size), Image.LANCZOS)
    out = img.copy()
    alpha = out.getchannel("A")
    out.putalpha(Image.composite(alpha, Image.new("L", (size, size), 0), mask))
    return out


def extract_mark(master: Image.Image) -> Image.Image:
    """Lift the purple/mint mark off the navy tile onto transparency.

    Each pixel is modelled as alpha*mark_color + (1-alpha)*background,
    where the background is the known diagonal gradient. Solving for
    alpha per pixel recovers clean antialiased edges instead of a
    hard colour-key fringe.
    """
    w, h = master.size
    src = master.load()
    out = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    dst = out.load()
    denom = max(1, w + h - 2)
    for y in range(h):
        for x in range(w):
            r, g, b, a = src[x, y]
            if a == 0:
                continue
            t = (x + y) / denom
            bg = tuple(
                GRADIENT_TOP[i] + (GRADIENT_BOTTOM[i] - GRADIENT_TOP[i]) * t
                for i in range(3)
            )
            best = None
            for color in MARK_COLORS:
                d = [color[i] - bg[i] for i in range(3)]
                dd = sum(v * v for v in d)
                alpha = sum(((r, g, b)[i] - bg[i]) * d[i] for i in range(3)) / dd
                alpha = min(1.0, max(0.0, alpha))
                residual = sum(
                    ((r, g, b)[i] - (bg[i] + alpha * d[i])) ** 2 for i in range(3)
                )
                if best is None or residual < best[0]:
                    best = (residual, alpha, color)
            _, alpha, color = best
            alpha *= a / 255.0
            if alpha > 0.004:
                dst[x, y] = (*color, round(alpha * 255))
    return out


def adaptive_layer(mark: Image.Image, monochrome: bool) -> Image.Image:
    """Centre the mark in the 432px adaptive canvas, fitted to the
    66dp safe-zone circle so circle/squircle/square masks never clip
    the EQ bars (the previous foreground overflowed the safe zone)."""
    bbox = mark.getchannel("A").point(lambda v: 255 if v > 10 else 0).getbbox()
    crop = mark.crop(bbox)
    # Farthest mark pixel from the crop centre sets the scale.
    alpha = crop.getchannel("A").load()
    cx, cy = crop.width / 2, crop.height / 2
    max_r = 0.0
    for y in range(crop.height):
        for x in range(crop.width):
            if alpha[x, y] > 10:
                max_r = max(max_r, ((x + 0.5 - cx) ** 2 + (y + 0.5 - cy) ** 2) ** 0.5)
    scale = ADAPTIVE_SAFE_RADIUS / max_r
    new_w, new_h = round(crop.width * scale), round(crop.height * scale)
    resized = crop.resize((new_w, new_h), Image.LANCZOS)
    if monochrome:
        white = Image.new("RGBA", resized.size, (255, 255, 255, 255))
        white.putalpha(resized.getchannel("A"))
        resized = white
    canvas = Image.new("RGBA", (ADAPTIVE_CANVAS, ADAPTIVE_CANVAS), (0, 0, 0, 0))
    canvas.alpha_composite(
        resized,
        ((ADAPTIVE_CANVAS - new_w) // 2, (ADAPTIVE_CANVAS - new_h) // 2),
    )
    return canvas


def macos_canvas(master: Image.Image) -> Image.Image:
    """1024px transparent canvas with the tile at Apple's 824px grid."""
    canvas = Image.new("RGBA", (1024, 1024), (0, 0, 0, 0))
    offset = (1024 - MACOS_ARTWORK) // 2
    canvas.alpha_composite(resize(master, MACOS_ARTWORK), (offset, offset))
    return canvas


def png_bytes(img: Image.Image) -> bytes:
    buf = io.BytesIO()
    img.save(buf, format="PNG", optimize=True)
    return buf.getvalue()


def ico_bytes(master: Image.Image) -> bytes:
    """Multi-size .ico with PNG-compressed frames (Vista+; also fine
    for the Windows 7/8 legacy build). Each frame is resized directly
    from the master so small sizes stay as sharp as possible."""
    frames = [(size, png_bytes(resize(master, size))) for size in ICO_SIZES]
    header = struct.pack("<HHH", 0, 1, len(frames))
    offset = len(header) + 16 * len(frames)
    entries, payload = b"", b""
    for size, data in frames:
        entries += struct.pack(
            "<BBBBHHII",
            size % 256,  # 256 is stored as 0
            size % 256,
            0,  # palette colours
            0,  # reserved
            1,  # colour planes
            32,  # bits per pixel
            len(data),
            offset,
        )
        payload += data
        offset += len(data)
    return header + entries + payload


def icns_bytes(iconset_pngs: dict) -> bytes:
    """Pack the iconset PNGs into an .icns container."""
    body = b""
    for name, _size, ostype in ICONSET:
        data = iconset_pngs[name]
        body += ostype + struct.pack(">I", len(data) + 8) + data
    return b"icns" + struct.pack(">I", len(body) + 8) + body


def build_outputs(master: Image.Image) -> dict:
    """Map of repo-relative path -> file bytes for every generated icon."""
    outputs = {}

    outputs["assets/samava.png"] = png_bytes(resize(master, 256))
    outputs["assets/samava.ico"] = ico_bytes(master)
    outputs["assets/samava_64.rgba"] = resize(master, 64).tobytes()

    for size in HICOLOR_SIZES:
        outputs[
            f"packaging/linux/share/icons/hicolor/{size}x{size}/apps/{APP_ID}.png"
        ] = png_bytes(resize(master, size))

    mac = macos_canvas(master)
    iconset_pngs = {}
    for name, size, _ostype in ICONSET:
        data = png_bytes(resize(mac, size))
        iconset_pngs[name] = data
        outputs[f"assets/macos/Samava.iconset/{name}"] = data
    outputs["assets/macos/Samava.icns"] = icns_bytes(iconset_pngs)

    mark = extract_mark(master)

    # Legacy round icon = adaptive composition under a circular mask:
    # render the 108dp adaptive canvas, take the centre 72dp viewport
    # launchers show, then mask it round.
    adaptive_canvas = gradient(ADAPTIVE_CANVAS)
    adaptive_canvas.alpha_composite(adaptive_layer(mark, monochrome=False))
    inset = (ADAPTIVE_CANVAS - 288) // 2
    round_source = adaptive_canvas.crop(
        (inset, inset, inset + 288, inset + 288)
    )

    res = "android/app/src/main/res"
    for bucket, size in MIPMAPS.items():
        outputs[f"{res}/mipmap-{bucket}/ic_launcher.png"] = png_bytes(
            resize(master, size)
        )
        outputs[f"{res}/mipmap-{bucket}/ic_launcher_round.png"] = png_bytes(
            circular_crop(resize(round_source, size))
        )
    outputs[f"{res}/drawable-nodpi/ic_launcher_foreground.png"] = png_bytes(
        adaptive_layer(mark, monochrome=False)
    )
    outputs[f"{res}/drawable-nodpi/ic_launcher_monochrome.png"] = png_bytes(
        adaptive_layer(mark, monochrome=True)
    )

    store = png_bytes(full_bleed(master, 512))
    for locale in ("en-US", "fa-IR"):
        outputs[f"fastlane/metadata/android/{locale}/images/icon.png"] = store

    return outputs


def main() -> int:
    check = "--check" in sys.argv[1:]
    master = Image.open(MASTER_PATH).convert("RGBA")
    if master.size != (1024, 1024):
        print(f"error: master must be 1024x1024, got {master.size}", file=sys.stderr)
        return 1
    outputs = build_outputs(master)
    stale = []
    for rel, data in sorted(outputs.items()):
        path = ROOT / rel
        if check:
            if not path.exists() or path.read_bytes() != data:
                stale.append(rel)
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
            print(f"wrote {rel} ({len(data)} bytes)")
    if check:
        if stale:
            print("stale/missing icons (rerun without --check):")
            for rel in stale:
                print(f"  {rel}")
            return 1
        print(f"ok: {len(outputs)} generated icons match {MASTER_PATH.name}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
