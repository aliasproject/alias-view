#!/bin/bash
# The container's side of bench/sway.sh.
set -euo pipefail
if [ "$(id -u)" = 0 ]; then
    pacman -Sy --noconfirm --needed --cachedir /w/pkg sway grim wtype libheif python $PACKAGES >/tmp/pacman.log 2>&1 || { tail -20 /tmp/pacman.log; exit 1; }
    if getcap /usr/bin/sway | grep -q cap_; then setcap -r /usr/bin/sway; fi
    id r >/dev/null 2>&1 || useradd -m r
    chmod -R a+rwX /w
    exec runuser -u r -- bash "$0"
fi
export XDG_RUNTIME_DIR=/tmp/xdg
mkdir -p -m 700 $XDG_RUNTIME_DIR
export WLR_BACKENDS=headless WLR_HEADLESS_OUTPUTS=1 WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman
cat > /tmp/sway.conf <<CONF
output HEADLESS-1 resolution $SIZE scale $SCALE
default_border none
default_floating_border none
CONF
sway -c /tmp/sway.conf >/tmp/sway.log 2>&1 &
for _ in $(seq 200); do
    ls $XDG_RUNTIME_DIR/wayland-[0-9] >/dev/null 2>&1 && ls $XDG_RUNTIME_DIR/sway-ipc.* >/dev/null 2>&1 && break
    sleep 0.05
done
export WAYLAND_DISPLAY=$(basename "$(ls $XDG_RUNTIME_DIR/wayland-[0-9] | head -1)")
export SWAYSOCK=$(ls $XDG_RUNTIME_DIR/sway-ipc.* | head -1)
cd /w
eval "$(cat /w/.sway-command)"
