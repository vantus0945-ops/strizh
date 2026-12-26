#!/bin/bash
# Draws pictures, a video and a voice message for the invented chat "Аня Светлова". Needs ffmpeg and Pillow.
set -euo pipefail
dir="${TMPDIR:-/tmp}/strizh-demo/media"
mkdir -p "$dir"
cd "$dir"
ff() { ffmpeg -y -v error "$@"; }
ff -f lavfi -i "gradients=s=800x600:c0=0x263a60:c1=0xd98f5f:x0=0:y0=0:x1=0:y1=600:d=1" -frames:v 1 1.jpg
ff -f lavfi -i "gradients=s=600x800:c0=0x5e86c4:c1=0x2a2140:x0=0:y0=0:x1=600:y1=800:d=1" -frames:v 1 2.jpg
ff -f lavfi -i "gradients=s=700x700:c0=0x6fbfb4:c1=0x1b2330:x0=0:y0=0:x1=700:y1=0:d=1" -frames:v 1 3.jpg
ff -f lavfi -i "gradients=s=640x360:n=4:d=6:speed=0.05:r=30" -f lavfi -i "sine=330:d=6,volume=0.03" -pix_fmt yuv420p -c:a aac 11.mp4
ff -f lavfi -i "gradients=s=384x384:n=5:d=6:speed=0.08:r=30:type=circular" -f lavfi -i "sine=220:d=6,volume=0.03" -pix_fmt yuv420p -c:a aac 12.mp4
ff -f lavfi -i "life=s=160x120:mold=10:r=20:ratio=0.2:death_color=0x2f4d78:life_color=0x8fb8ff" -t 4 -vf scale=320:240:flags=neighbor -pix_fmt yuv420p 13.mp4
ff -f lavfi -i "sine=262:d=8,volume=0.05" -ar 48000 -ac 1 -c:a libopus 14.ogg
python3 -c 'from PIL import Image, ImageDraw
i = Image.new("RGBA", (512, 512)); d = ImageDraw.Draw(i)
d.ellipse((40, 40, 472, 472), fill=(143, 184, 255, 255)); d.ellipse((150, 170, 200, 240), fill=(27, 35, 48, 255)); d.ellipse((312, 170, 362, 240), fill=(27, 35, 48, 255))
d.arc((150, 200, 362, 380), 20, 160, fill=(27, 35, 48, 255), width=16); i.save("15.webp")'
echo "strizh" > 16.pdf
for n in 11 12 13; do ff -i $n.mp4 -frames:v 1 -f mjpeg t$n.img; done
