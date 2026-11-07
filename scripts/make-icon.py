"""Regenerates assets/icon.ico from the design in assets/icon.svg (orange rounded square, white "G").

PIL has no SVG renderer, so the design is redrawn here; keep it in sync with icon.svg.
    python scripts/make-icon.py
"""
import sys
from pathlib import Path
from PIL import Image, ImageDraw, ImageFont

SIZE = 512
FONTS = [r"C:\Windows\Fonts\segoeuib.ttf", r"C:\Windows\Fonts\arialbd.ttf",
         "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf", "/System/Library/Fonts/Helvetica.ttc"]

def font():
    for f in FONTS:
        if Path(f).exists():
            return ImageFont.truetype(f, int(SIZE * 0.62))
    sys.exit("no bold font found")

img = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
d = ImageDraw.Draw(img)
d.rounded_rectangle((0, 0, SIZE - 1, SIZE - 1), radius=int(SIZE * 14 / 64), fill=(0xEA, 0x58, 0x0C, 255))
d.text((SIZE / 2, SIZE / 2), "G", font=font(), fill=(255, 255, 255, 255), anchor="mm")
out = Path(__file__).resolve().parent.parent / "assets" / "icon.ico"
img.save(out, sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)])
print("wrote", out)
