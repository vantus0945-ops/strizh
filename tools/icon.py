"""Draws assets/icon.icns: a swift in the evening sky."""
import subprocess, tempfile, pathlib
from PIL import Image, ImageDraw

S = 2048
def bezier(*p, n=60):
    out = []
    for i in range(n + 1):
        q = [tuple(map(float, x)) for x in p]
        t = i / n
        while len(q) > 1:
            q = [(a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t) for a, b in zip(q, q[1:])]
        out.append(q[0])
    return out

sky = Image.new("RGB", (1, S))
for y in range(S):
    t = y / S
    sky.putpixel((0, y), tuple(int(a + (b - a) * t) for a, b in zip((38, 58, 96), (94, 134, 196))))
sky = sky.resize((S, S)).convert("RGBA")
mask = Image.new("L", (S, S), 0)
ImageDraw.Draw(mask).rounded_rectangle((200, 200, 1848, 1848), 370, fill=255)
icon = Image.new("RGBA", (S, S), (0, 0, 0, 0))
icon.paste(sky, (0, 0), mask)

# Half of the bird, nose up: long sickle wings, short forked tail. The other half is its mirror.
half = (bezier((0, -430), (55, -425), (75, -340), (85, -250))
        + bezier((85, -250), (330, -330), (620, -190), (760, 210))
        + bezier((760, 210), (560, -40), (330, -90), (110, -30))
        + bezier((110, -30), (95, 130), (95, 250), (150, 470))
        + bezier((150, 470), (70, 390), (30, 330), (0, 300)))
bird = Image.new("RGBA", (S, S), (0, 0, 0, 0))
points = half + [(-x, y) for x, y in reversed(half)]
ImageDraw.Draw(bird).polygon([(S / 2 + x * .92, S / 2 + 10 + y * .92) for x, y in points], fill=(236, 242, 250, 255))
icon.alpha_composite(bird.rotate(-28, Image.BICUBIC))

root = pathlib.Path(__file__).resolve().parent.parent / "assets"
icon.resize((512, 512), Image.LANCZOS).save(root / "icon.png")
with tempfile.TemporaryDirectory() as d:
    d = pathlib.Path(d) / "icon.iconset"
    d.mkdir()
    for n in (16, 32, 128, 256, 512):
        icon.resize((n, n), Image.LANCZOS).save(d / f"icon_{n}x{n}.png")
        icon.resize((n * 2, n * 2), Image.LANCZOS).save(d / f"icon_{n}x{n}@2x.png")
    subprocess.run(["iconutil", "-c", "icns", d, "-o", root / "icon.icns"], check=True)
