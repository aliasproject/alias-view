#!/usr/bin/env python3
"""The startup test: window shown, RSS after 1 s and CPU in the first second.

Runs inside a headless sway (see bench/headless.sh), never on a live session. For each
viewer and picture it starts the viewer, asks sway over its IPC socket, as fast as it
answers, for a window with the viewer's pid, and counts from just before the spawn to
the first answer that has it. Sway adds a window to its tree when the first buffer is
committed, so this is the moment it's shown. At one second it reads VmRSS, kills the
viewer and takes its CPU time (user plus system, every thread, and any helper it ran)
from wait4.

Usage: startup.py RUNS OUTDIR CASE... where CASE is name=command with {} for the file,
and the files are given as file=PATH. Prints a table and writes OUTDIR/startup.json.
"""
import json
import os
import signal
import socket
import struct
import subprocess
import sys
import time

MAGIC = b"i3-ipc"


def ipc(sock, kind, payload=b""):
    sock.sendall(MAGIC + struct.pack("<II", len(payload), kind) + payload)
    head = b""
    while len(head) < 14:
        head += sock.recv(14 - len(head))
    size, _ = struct.unpack("<II", head[6:])
    body = b""
    while len(body) < size:
        body += sock.recv(size - len(body))
    return json.loads(body)


def find(node, pid):
    if node.get("pid") == pid and node.get("visible", True):
        return node
    for key in ("nodes", "floating_nodes"):
        for child in node.get(key, []):
            hit = find(child, pid)
            if hit:
                return hit
    return None


def proc_rss_kb(pid):
    total = 0
    with open(f"/proc/{pid}/status") as f:
        for line in f:
            if line.startswith("VmRSS:"):
                total = int(line.split()[1])
    return total


def one(cmd, sock):
    env = dict(os.environ, ALIAS_VIEW_STAMP="1")
    t0 = time.monotonic()
    p = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, env=env)
    shown = None
    node = None
    while time.monotonic() - t0 < 1.0:
        node = find(ipc(sock, 4), p.pid)
        if node:
            shown = time.monotonic() - t0
            break
    while time.monotonic() - t0 < 1.0:
        time.sleep(0.005)
    rss = proc_rss_kb(p.pid)
    p.send_signal(signal.SIGKILL)
    _, _, ru = os.wait4(p.pid, 0)
    err = p.stderr.read().decode(errors="replace")
    stamp = picture = None
    for line in err.splitlines():
        if "first-frame-monotonic-ns=" in line:
            stamp = int(line.split("first-frame-monotonic-ns=")[1].split()[0]) / 1e9 - t0
        if "picture-monotonic-ns=" in line:
            picture = int(line.split("picture-monotonic-ns=")[1].split()[0]) / 1e9 - t0
    ms = lambda v: None if v is None else v * 1000
    return {"shown_ms": ms(shown), "rss_kb": rss, "cpu_s": ru.ru_utime + ru.ru_stime, "first_frame_ms": ms(stamp), "picture_ms": ms(picture), "rect": node and node.get("rect")}


def main():
    runs = int(sys.argv[1])
    outdir = sys.argv[2]
    files = {}
    cases = []
    for a in sys.argv[3:]:
        k, v = a.split("=", 1)
        if k.startswith("file:"):
            files[k[5:]] = v
        else:
            cases.append((k, v))
    sock = socket.socket(socket.AF_UNIX)
    sock.connect(os.environ["SWAYSOCK"])
    results = []
    for fname, path in files.items():
        for name, template in cases:
            rows = []
            for _ in range(runs):
                rows.append(one(template.replace("{}", path).split(), sock))
                time.sleep(0.3)
            results.append({"viewer": name, "file": fname, "runs": rows})
    print(f"{'viewer':<10} {'picture':<8} {'window shown (ms)':<26} {'RSS after 1 s (MB)':<22} {'CPU first second (s)':<24} picture drawn (ms, Alias View's own stamp)")
    for r in results:
        shown = [x["shown_ms"] for x in r["runs"]]
        rss = [x["rss_kb"] / 1024 for x in r["runs"]]
        cpu = [x["cpu_s"] for x in r["runs"]]
        fmt = lambda v, f: " / ".join("-" if x is None else format(x, f) for x in v)
        drawn = [x["picture_ms"] for x in r["runs"]]
        print(f"{r['viewer']:<10} {r['file']:<8} {fmt(shown, '.0f'):<26} {fmt(rss, '.1f'):<22} {fmt(cpu, '.3f'):<24} {fmt(drawn, '.0f') if any(drawn) else ''}")
    with open(os.path.join(outdir, "startup.json"), "w") as f:
        json.dump(results, f, indent=1)


main()
