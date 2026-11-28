#!/bin/bash
# `make startup`: the brief's startup test, Alias View against imv and mpv, in a
# throwaway headless sway (bench/sway.sh). Uses the 24 MP pictures from `make benchmark`.
# Writes .bench/startup/startup.json, screenshots and the idle check.
set -euo pipefail
cd "$(dirname "$0")/.."
W=.bench/startup
[ -f .bench/24mp/photo.jpg ] && [ -f .bench/24mp/photo.heic ] || { echo "run make benchmark first, to make the pictures"; exit 1; }
mkdir -p $W/jpeg $W/heic $W/folder
cp target/release/alias-view bench/startup.py bench/idle.py $W/
mkdir -p $W/folder-run
cp .bench/24mp/photo.jpg $W/jpeg/
cp .bench/24mp/photo.heic $W/heic/
# The same photo three times, so the one opened has neighbours to preload.
for n in 1 2 3; do cp .bench/24mp/photo.jpg $W/folder/photo-$n.jpg; done
cat > $W/run.sh <<'INNER'
set -e
[ "${SKIP_STARTUP:-}" ] || python3 /w/startup.py ${RUNS:-3} /w file:jpeg=/w/jpeg/photo.jpg file:heic=/w/heic/photo.heic \
    "alias-view=/w/alias-view {}" "imv=imv {}" "mpv=mpv --no-config --image-display-duration=inf {}"
# With neighbours: Alias View preloads the pictures either side once the first is shown.
[ "${SKIP_STARTUP:-}" ] || python3 /w/startup.py ${RUNS:-3} /w/folder-run file:jpeg-3=/w/folder/photo-2.jpg "alias-view=/w/alias-view {}"
for k in jpeg heic; do
    f=/w/$k/photo.jpg; [ $k = heic ] && f=/w/heic/photo.heic
    rm -f /w/alias-view-$k.png
    /w/alias-view $f 2>/w/alias-view-$k.err & P=$!
    sleep 1; grim /w/alias-view-$k.png || echo "screenshot failed" >> /w/alias-view-$k.err
    kill $P 2>/dev/null || echo "alias-view had already exited" >> /w/alias-view-$k.err
    wait $P 2>/dev/null || true
done
python3 /w/idle.py /w/jpeg/photo.jpg 5
# Again with a session bus, as on a desktop, so the accessibility adapter is running.
dbus-run-session -- python3 /w/idle.py /w/jpeg/photo.jpg 5
# On aliasOS the theme folder is watched: idle with one in place, then check that a
# theme swap recolours a small picture's window (its background shows around it).
T=$HOME/.local/state/aliasos/current
mkdir -p $T/theme
printf 'background = "#0B111A"\nforeground = "#C5CED6"\naccent = "#5E92C6"\n' > $T/theme/colors.toml
echo "with an aliasOS theme:"
python3 /w/idle.py /w/jpeg/photo.jpg 5
python3 -c 'import zlib,struct,sys
c=lambda t,d: struct.pack(">I",len(d))+t+d+struct.pack(">I",zlib.crc32(t+d))
raw=b"".join(b"\0"+b"\xff\x80\x00"*40 for _ in range(40))
sys.stdout.buffer.write(b"\x89PNG\r\n\x1a\n"+c(b"IHDR",struct.pack(">IIBBBBB",40,40,8,2,0,0,0))+c(b"IDAT",zlib.compress(raw))+c(b"IEND",b""))' > /w/small.png
rm -f /w/theme-before.png /w/theme-after.png
/w/alias-view /w/small.png 2>/dev/null & P=$!
sleep 1; grim /w/theme-before.png || true
mkdir -p $T/next-theme
printf 'background = "#F4F1EA"\nforeground = "#1F2328"\naccent = "#2F6FEB"\nmode = "light"\n' > $T/next-theme/colors.toml
rm -rf $T/theme && mv $T/next-theme $T/theme
sleep 0.5; grim /w/theme-after.png || true
kill $P 2>/dev/null || echo "alias-view had already exited before the theme swap"
wait $P 2>/dev/null || true
if [ ! -s /w/theme-before.png ] || [ ! -s /w/theme-after.png ]; then echo "theme swap: no screenshots, not checked"
elif cmp -s /w/theme-before.png /w/theme-after.png; then echo "theme swap: NOT recoloured"
else echo "theme swap: recoloured"; fi
INNER
PACKAGES="imv mpv" bench/sway.sh $W bash /w/run.sh
echo "screenshots: $W/alias-view-jpeg.png $W/alias-view-heic.png"
