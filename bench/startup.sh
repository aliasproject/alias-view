#!/bin/bash
# `make startup`: the brief's startup test, aliasview against imv and mpv, in a
# throwaway headless sway (bench/sway.sh). Uses the 24 MP pictures from `make benchmark`.
# Writes .bench/startup/startup.json, screenshots and the idle check.
set -euo pipefail
cd "$(dirname "$0")/.."
W=.bench/startup
[ -f .bench/24mp/photo.jpg ] && [ -f .bench/24mp/photo.heic ] || { echo "run make benchmark first, to make the pictures"; exit 1; }
mkdir -p $W/jpeg $W/heic $W/folder
cp target/release/aliasview bench/startup.py bench/idle.py $W/
mkdir -p $W/folder-run
cp .bench/24mp/photo.jpg $W/jpeg/
cp .bench/24mp/photo.heic $W/heic/
# The same photo three times, so the one opened has neighbours to preload.
for n in 1 2 3; do cp .bench/24mp/photo.jpg $W/folder/photo-$n.jpg; done
cat > $W/run.sh <<'INNER'
set -e
[ "${SKIP_STARTUP:-}" ] || python3 /w/startup.py ${RUNS:-3} /w file:jpeg=/w/jpeg/photo.jpg file:heic=/w/heic/photo.heic \
    "aliasview=/w/aliasview {}" "imv=imv {}" "mpv=mpv --no-config --image-display-duration=inf {}"
# With neighbours: aliasview preloads the pictures either side once the first is shown.
[ "${SKIP_STARTUP:-}" ] || python3 /w/startup.py ${RUNS:-3} /w/folder-run file:jpeg-3=/w/folder/photo-2.jpg "aliasview=/w/aliasview {}"
for k in jpeg heic; do
    f=/w/$k/photo.jpg; [ $k = heic ] && f=/w/heic/photo.heic
    /w/aliasview $f 2>/w/aliasview-$k.err & P=$!
    sleep 1; grim /w/aliasview-$k.png
    kill $P 2>/dev/null || echo "aliasview had already exited" >> /w/aliasview-$k.err
    wait $P 2>/dev/null || true
done
python3 /w/idle.py /w/jpeg/photo.jpg 5
# Again with a session bus, as on a desktop, so the accessibility adapter is running.
dbus-run-session -- python3 /w/idle.py /w/jpeg/photo.jpg 5
INNER
PACKAGES="imv mpv" bench/sway.sh $W bash /w/run.sh
echo "screenshots: $W/aliasview-jpeg.png $W/aliasview-heic.png"
