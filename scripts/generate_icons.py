#!/usr/bin/env python3
"""Generate crisp, high-DPI Windows (.ico) and macOS (.icns) app icons for cage-s2t."""

from io import BytesIO
import math
import os
import struct
from pathlib import Path
from PIL import Image, ImageDraw, ImageFilter, ImageFont


ROOT = Path(__file__).resolve().parent.parent
ASSETS_DIR = ROOT / "assets"


def find_bold_tc_font(size: int) -> ImageFont.FreeTypeFont:
    candidates = [
        r"C:\Windows\Fonts\msjhbd.ttc",  # Microsoft JhengHei Bold (Taiwan Traditional)
        r"C:\Windows\Fonts\msyhbd.ttc",  # Microsoft YaHei Bold
        r"C:\Windows\Fonts\simhei.ttf",
        "/System/Library/Fonts/PingFang.ttc",
        "/System/Library/Fonts/STHeiti Medium.ttc",
    ]
    for path in candidates:
        if os.path.exists(path):
            return ImageFont.truetype(path, size=size)
    return ImageFont.load_default()


def find_latin_bold_font(size: int) -> ImageFont.FreeTypeFont:
    candidates = [
        r"C:\Windows\Fonts\segoeuib.ttf",
        r"C:\Windows\Fonts\arialbd.ttf",
        r"C:\Windows\Fonts\msjhbd.ttc",
        "/System/Library/Fonts/SFNS.ttf",
    ]
    for path in candidates:
        if os.path.exists(path):
            return ImageFont.truetype(path, size=size)
    return find_bold_tc_font(size)


def create_gradient_card(size: int, pad: int, radius: int) -> Image.Image:
    """Create a deep royal-blue to cyan-teal diagonal gradient rounded card with soft gloss."""
    img = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    inner_w = size - 2 * pad
    if inner_w <= 0:
        return img

    # Build smooth diagonal gradient tile
    grad = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    px = grad.load()
    # Top-left: #1E40AF (30, 64, 175) -> Mid: #2563EB (37, 99, 235) -> Bottom-right: #0D9488 (13, 148, 136)
    c0 = (28, 63, 184)
    c1 = (37, 108, 235)
    c2 = (14, 159, 150)

    denom = max(1, (size - 2 * pad) * 2)
    for y in range(pad, size - pad):
        for x in range(pad, size - pad):
            t = ((x - pad) + (y - pad)) / denom
            t = max(0.0, min(1.0, t))
            if t < 0.52:
                k = t / 0.52
                r = int(c0[0] + (c1[0] - c0[0]) * k)
                g = int(c0[1] + (c1[1] - c0[1]) * k)
                b = int(c0[2] + (c1[2] - c0[2]) * k)
            else:
                k = (t - 0.52) / 0.48
                r = int(c1[0] + (c2[0] - c1[0]) * k)
                g = int(c1[1] + (c2[1] - c1[1]) * k)
                b = int(c1[2] + (c2[2] - c1[2]) * k)
            # Subtle top-left specular glow
            dx = (x - (pad + inner_w * 0.25)) / (inner_w * 0.72)
            dy = (y - (pad + inner_w * 0.18)) / (inner_w * 0.72)
            dist2 = dx * dx + dy * dy
            glow = max(0.0, 1.0 - dist2) ** 2 * 34.0
            r = min(255, int(r + glow))
            g = min(255, int(g + glow * 1.05))
            b = min(255, int(b + glow * 1.15))
            px[x, y] = (r, g, b, 255)

    # Anti-aliased rounded square mask (4x supersampled)
    mask_scale = 4
    ms = size * mask_scale
    mp = pad * mask_scale
    mr = radius * mask_scale
    mask_hi = Image.new("L", (ms, ms), 0)
    mdraw = ImageDraw.Draw(mask_hi)
    mdraw.rounded_rectangle([mp, mp, ms - mp - 1, ms - mp - 1], radius=mr, fill=255)
    mask = mask_hi.resize((size, size), Image.Resampling.LANCZOS)

    # Soft outer drop shadow (for macOS-padded icons)
    if pad >= size * 0.05:
        shadow = Image.new("RGBA", (size, size), (0, 0, 0, 0))
        s_alpha = mask.point(lambda a: int(a * 0.34))
        shadow.paste((8, 16, 36, 255), (0, int(size * 0.018)), s_alpha)
        shadow = shadow.filter(ImageFilter.GaussianBlur(radius=max(2, int(size * 0.022))))
        img = Image.alpha_composite(img, shadow)

    card = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    card.paste(grad, (0, 0), mask)

    # Crisp subtle inner glass border
    border_hi = Image.new("RGBA", (ms, ms), (0, 0, 0, 0))
    bdraw = ImageDraw.Draw(border_hi)
    bw = max(4, int(size * 0.012) * mask_scale)
    bdraw.rounded_rectangle(
        [mp + bw // 2, mp + bw // 2, ms - mp - bw // 2 - 1, ms - mp - bw // 2 - 1],
        radius=max(4, mr - bw // 2),
        outline=(255, 255, 255, 64),
        width=bw,
    )
    border = border_hi.resize((size, size), Image.Resampling.LANCZOS)
    card = Image.alpha_composite(card, border)

    return Image.alpha_composite(img, card)


def render_icon(target_size: int, style: str) -> Image.Image:
    """
    style:
      - 'macos': macOS HIG safe padding (~9.5% margin) + rich glyph + sleek emerald badge
      - 'win_large': Windows desktop/explorer full-bleed (~3.5% margin) + rich glyph + badge
      - 'win_small': 16-32px ultra-legible bold '繁' without tiny badge clutter
    """
    work_size = 512 if target_size <= 256 else 1024
    if style == "macos":
        pad = int(work_size * 0.095)
        radius = int((work_size - 2 * pad) * 0.225)
    elif style == "win_large":
        pad = int(work_size * 0.035)
        radius = int((work_size - 2 * pad) * 0.21)
    else:
        pad = int(work_size * 0.03)
        radius = int((work_size - 2 * pad) * 0.22)

    img = create_gradient_card(work_size, pad, radius)
    inner = work_size - 2 * pad

    # Render main '繁' glyph centered optically
    glyph_ratio = 0.68 if style == "win_small" else 0.59
    font_size = int(inner * glyph_ratio)
    font = find_bold_tc_font(font_size)

    tmp = Image.new("RGBA", (work_size, work_size), (0, 0, 0, 0))
    tdraw = ImageDraw.Draw(tmp)
    bbox = tdraw.textbbox((0, 0), "繁", font=font)
    tw = bbox[2] - bbox[0]
    th = bbox[3] - bbox[1]

    cx = work_size / 2.0
    cy = work_size / 2.0 - (inner * 0.03 if style != "win_small" else 0.0)
    gx = int(round(cx - tw / 2.0 - bbox[0]))
    gy = int(round(cy - th / 2.0 - bbox[1]))

    # Soft glyph drop shadow
    shadow_layer = Image.new("RGBA", (work_size, work_size), (0, 0, 0, 0))
    sdraw = ImageDraw.Draw(shadow_layer)
    sdraw.text((gx, gy + int(inner * 0.028)), "繁", font=font, fill=(10, 22, 54, 130))
    shadow_layer = shadow_layer.filter(ImageFilter.GaussianBlur(radius=max(2, int(inner * 0.028))))
    img = Image.alpha_composite(img, shadow_layer)

    # Crisp white '繁' glyph
    gdraw = ImageDraw.Draw(img)
    gdraw.text((gx, gy), "繁", font=font, fill=(255, 255, 255, 255))

    # Add sleek emerald 'TW' accent badge in bottom-right corner on >= 48px icons
    if style != "win_small":
        badge_w = int(inner * 0.34)
        badge_h = int(inner * 0.175)
        bx1 = work_size - pad - int(inner * 0.07)
        by1 = work_size - pad - int(inner * 0.07)
        bx0 = bx1 - badge_w
        by0 = by1 - badge_h
        br = badge_h // 2

        badge_layer = Image.new("RGBA", (work_size, work_size), (0, 0, 0, 0))
        bdraw = ImageDraw.Draw(badge_layer)
        # Badge drop shadow
        bdraw.rounded_rectangle(
            [bx0, by0 + int(inner * 0.012), bx1, by1 + int(inner * 0.012)],
            radius=br,
            fill=(6, 40, 32, 135),
        )
        badge_layer = badge_layer.filter(ImageFilter.GaussianBlur(radius=max(2, int(inner * 0.014))))
        img = Image.alpha_composite(img, badge_layer)

        # Solid emerald pill with crisp white rim
        pdraw = ImageDraw.Draw(img)
        pdraw.rounded_rectangle(
            [bx0, by0, bx1, by1],
            radius=br,
            fill=(16, 185, 129, 255),
            outline=(255, 255, 255, 220),
            width=max(2, int(inner * 0.014)),
        )
        bfont = find_latin_bold_font(int(badge_h * 0.62))
        bb = pdraw.textbbox((0, 0), "TW", font=bfont)
        btw = bb[2] - bb[0]
        bth = bb[3] - bb[1]
        btx = int(round((bx0 + bx1) / 2.0 - btw / 2.0 - bb[0]))
        bty = int(round((by0 + by1) / 2.0 - bth / 2.0 - bb[1]))
        pdraw.text((btx, bty), "TW", font=bfont, fill=(255, 255, 255, 255))

    if target_size != work_size:
        return img.resize((target_size, target_size), Image.Resampling.LANCZOS)
    return img


def encode_png(im: Image.Image) -> bytes:
    buf = BytesIO()
    im.save(buf, format="PNG", optimize=True)
    return buf.getvalue()


def write_windows_ico(path: Path) -> None:
    """Write a crisp multi-resolution Windows ICO with PNG-compressed images (16..256px)."""
    sizes = [16, 24, 32, 48, 64, 128, 256]
    entries = []
    for sz in sizes:
        style = "win_small" if sz <= 32 else "win_large"
        im = render_icon(sz, style)
        entries.append((sz, encode_png(im)))

    # Standard ICO header (6 bytes) + N * 16-byte directory entries + PNG payloads
    header = struct.pack("<HHH", 0, 1, len(entries))
    offset = 6 + 16 * len(entries)
    dir_bytes = bytearray()
    payload = bytearray()
    for sz, data in entries:
        dim = 0 if sz >= 256 else sz
        dir_bytes += struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(data), offset)
        payload += data
        offset += len(data)

    path.write_bytes(header + bytes(dir_bytes) + bytes(payload))


def write_macos_icns(path: Path, master_1024: Image.Image) -> None:
    """Write a standard Apple ICNS file containing all modern standard & Retina PNG chunks."""
    chunk_specs = [
        (b"icp4", 16),
        (b"icp5", 32),
        (b"icp6", 64),
        (b"ic07", 128),
        (b"ic08", 256),
        (b"ic09", 512),
        (b"ic10", 1024),
        (b"ic11", 32),   # 16x16@2x
        (b"ic12", 64),   # 32x32@2x
        (b"ic13", 256),  # 128x128@2x
        (b"ic14", 512),  # 256x256@2x
    ]

    cache = {}
    body = bytearray()
    for ostype, sz in chunk_specs:
        if sz not in cache:
            if sz == 1024:
                im = master_1024
            elif sz <= 32:
                im = render_icon(sz, "win_small")
            else:
                im = master_1024.resize((sz, sz), Image.Resampling.LANCZOS)
            cache[sz] = encode_png(im)
        png_bytes = cache[sz]
        body += ostype + struct.pack(">I", 8 + len(png_bytes)) + png_bytes

    header = b"icns" + struct.pack(">I", 8 + len(body))
    path.write_bytes(header + bytes(body))


def main() -> None:
    ASSETS_DIR.mkdir(parents=True, exist_ok=True)

    mac_master = render_icon(1024, "macos")
    mac_png_path = ASSETS_DIR / "icon-1024.png"
    mac_master.save(mac_png_path, format="PNG", optimize=True)

    win_preview = render_icon(256, "win_large")
    win_png_path = ASSETS_DIR / "icon-win-256.png"
    win_preview.save(win_png_path, format="PNG", optimize=True)

    ico_path = ASSETS_DIR / "app.ico"
    write_windows_ico(ico_path)

    icns_path = ASSETS_DIR / "AppIcon.icns"
    write_macos_icns(icns_path, mac_master)

    print(f"Generated: {mac_png_path} ({mac_png_path.stat().st_size} B)")
    print(f"Generated: {win_png_path} ({win_png_path.stat().st_size} B)")
    print(f"Generated: {ico_path} ({ico_path.stat().st_size} B)")
    print(f"Generated: {icns_path} ({icns_path.stat().st_size} B)")


if __name__ == "__main__":
    main()
