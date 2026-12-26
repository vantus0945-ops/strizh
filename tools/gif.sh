#!/bin/bash
# Records media/strizh.gif from the invented chats. Needs ffmpeg.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --features tour
mkdir -p media
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
size=${1:-2160x1442} # the window size in pixels, the program prints it
target/debug/strizh --demo | ffmpeg -y -v error -f rawvideo -pix_fmt rgba -s "$size" -framerate 15 -i - \
  -vf scale=900:-1:flags=lanczos "$tmp/%04d.png"
ffmpeg -y -v error -framerate 15 -i "$tmp/%04d.png" \
  -vf "split[a][b];[a]palettegen=max_colors=128[p];[b][p]paletteuse=dither=none:diff_mode=rectangle" media/strizh.gif
