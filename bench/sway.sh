#!/bin/bash
# Runs a command inside a throwaway container with its own headless sway: pixman
# rendering, no GPU, no input devices, nothing shared with the session you're in.
# Usage: bench/sway.sh WORKDIR COMMAND...   (WORKDIR is mounted at /w; the command
# runs as an unprivileged user with WAYLAND_DISPLAY and SWAYSOCK set)
# Extra packages to install: PACKAGES="imv mpv" bench/sway.sh ...
set -euo pipefail
IMAGE=ghcr.io/aliasproject/aliasos-ci@sha256:8bddca934b91cfc2130b7abb1507bcd6c60d7f60d822015908580a531812e1c9
WORK=$(realpath "$1")
shift
mkdir -p "$WORK/pkg"
cp "$(dirname "$0")/sway-inner.sh" "$WORK/.sway-inner.sh"
printf '%q ' "$@" > "$WORK/.sway-command"
exec docker run --rm -e PACKAGES="${PACKAGES:-}" -e SIZE="${SIZE:-1920x1080}" -e SCALE="${SCALE:-1}" -v "$WORK:/w" "$IMAGE" bash /w/.sway-inner.sh
