#!/usr/bin/env python3
"""`make benchmark`: decode time and memory for every format at 24 MP.

Makes one 6000x4000 picture per format in .bench/24mp (once; they're kept), the JPEG
exactly as the brief says (`magick -size 6000x4000 plasma:fractal -quality 92`) and the
rest converted from it, HEIC with heif-enc. Then runs `alias-view --headless-decode` on
each at the size a window on a 1920x1080 screen uses, at full size, and as a 256 px
thumbnail, three times each, and reports the median time and the worst memory. Peak
memory counts a decoding helper process too, for HEIC and AVIF.

Prints a table, writes target/benchmark.json, and fails if the JPEG or HEIC rows miss
the brief's budgets.
"""
import json
import os
import shutil
import statistics
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BIN = os.path.join(ROOT, "target/release/alias-view")
DIR = os.path.join(ROOT, ".bench/24mp")
RUNS = 3

# Budgets from the brief, for the decode alone at window size.
BUDGETS = {"JPEG": {"ms": 50, "rss_mb": 60}, "HEIC": {"ms": 400, "rss_mb": 80}}

SVG = """<svg xmlns="http://www.w3.org/2000/svg" width="6000" height="4000" viewBox="0 0 6000 4000">
<defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#1e3a8a"/><stop offset="1" stop-color="#f59e0b"/></linearGradient></defs>
<rect width="6000" height="4000" fill="url(#g)"/>
""" + "\n".join(f'<circle cx="{(i * 397) % 6000}" cy="{(i * 251) % 4000}" r="{60 + i % 200}" fill="#{(i * 2654435761) % 0xffffff:06x}" fill-opacity="0.6"/>' for i in range(400)) + "\n</svg>\n"


def run(cmd):
    subprocess.run(cmd, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def make_pictures():
    os.makedirs(DIR, exist_ok=True)
    jpg = os.path.join(DIR, "photo.jpg")
    if not os.path.exists(jpg):
        if not shutil.which("magick"):
            sys.exit("benchmark: needs ImageMagick's `magick` to make the pictures")
        print("making the 24 MP pictures (once)...", flush=True)
        run(["magick", "-size", "6000x4000", "plasma:fractal", "-quality", "92", jpg])
    files = {"JPEG": jpg}
    for fmt, name, cmd in [
        ("PNG", "photo.png", ["magick", jpg, "{out}"]),
        ("WebP", "photo.webp", ["magick", jpg, "-quality", "90", "{out}"]),
        ("GIF", "photo.gif", ["magick", jpg, "{out}"]),
        ("BMP", "photo.bmp", ["magick", jpg, "{out}"]),
        ("TIFF", "photo.tiff", ["magick", jpg, "{out}"]),
        ("AVIF", "photo.avif", ["magick", jpg, "-quality", "80", "{out}"]),
        ("HEIC", "photo.heic", ["heif-enc", "-o", "{out}", jpg]),
        ("JPEG XL", "photo.jxl", ["magick", jpg, "-quality", "90", "{out}"]),
        # ICO tops out at 256x256, so this is the biggest one there can be.
        ("ICO", "icon.ico", ["magick", jpg, "-resize", "256x256", "{out}"]),
    ]:
        out = os.path.join(DIR, name)
        if not os.path.exists(out):
            if not shutil.which(cmd[0]):
                print(f"skipping {fmt}: no {cmd[0]}")
                continue
            print(f"making {name}...", flush=True)
            run([c.replace("{out}", out) for c in cmd])
        files[fmt] = out
    svg = os.path.join(DIR, "drawing.svg")
    with open(svg, "w") as f:
        f.write(SVG)
    files["SVG"] = svg
    return files


def decode(path, args):
    out = subprocess.run([BIN, "--headless-decode", path, *args], capture_output=True, text=True)
    if out.returncode != 0:
        raise SystemExit(f"benchmark: {path} failed: {out.stderr.strip()}")
    fields = dict(f.split("=", 1) for f in out.stdout.split())
    return {"size": fields["decoded"], "ms": float(fields["ms"]), "rss_kb": int(fields["rss_kb"]), "peak_kb": int(fields["peak_kb"])}


def main():
    if not os.path.exists(BIN):
        sys.exit("benchmark: build first (make)")
    files = make_pictures()
    modes = [("window", ["--size", "1920x1080"]), ("full", ["--size", "full"]), ("thumb", ["--thumbnail", "256"])]
    results = []
    for fmt, path in files.items():
        row = {"format": fmt, "file": os.path.basename(path), "bytes": os.path.getsize(path)}
        for mode, args in modes:
            runs = [decode(path, args) for _ in range(RUNS)]
            row[mode] = {
                "size": runs[0]["size"],
                "ms": statistics.median(r["ms"] for r in runs),
                "rss_mb": max(r["rss_kb"] for r in runs) / 1024,
                "peak_mb": max(r["peak_kb"] for r in runs) / 1024,
            }
        results.append(row)
    head = f"{'format':<8} {'file MB':>7} | {'1920x1080 screen':^28} | {'full size':^28} | {'256 px thumbnail':^28}"
    sub = f"{'':<8} {'':>7} | " + " | ".join(f"{'ms':>7} {'RSS MB':>8} {'peak MB':>9}  " for _ in modes)
    print(head)
    print(sub)
    for r in results:
        cells = " | ".join(f"{r[m]['ms']:>7.1f} {r[m]['rss_mb']:>8.1f} {r[m]['peak_mb']:>9.1f}  " for m, _ in modes)
        print(f"{r['format']:<8} {r['bytes'] / 1e6:>7.1f} | {cells}")
    os.makedirs(os.path.join(ROOT, "target"), exist_ok=True)
    with open(os.path.join(ROOT, "target/benchmark.json"), "w") as f:
        json.dump({"runs": RUNS, "results": results}, f, indent=1)
    print("wrote target/benchmark.json")
    failed = []
    for r in results:
        b = BUDGETS.get(r["format"])
        if not b:
            continue
        w = r["window"]
        if w["ms"] > b["ms"] or w["rss_mb"] > b["rss_mb"]:
            failed.append(f"{r['format']}: {w['ms']:.1f} ms, {w['rss_mb']:.1f} MB against {b['ms']} ms, {b['rss_mb']} MB")
    if failed:
        print("over budget:\n  " + "\n  ".join(failed))
        sys.exit(1)
    print("JPEG and HEIC are within the brief's budgets")


main()
