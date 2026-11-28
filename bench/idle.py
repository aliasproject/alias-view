#!/usr/bin/env python3
"""Idle check: once the picture is up and nothing happens, Alias View should not run at
all. Starts it, waits for it to settle, then counts every thread's trips onto a CPU
(the third field of /proc/PID/task/TID/schedstat) and CPU time over the next seconds.

Usage: idle.py PICTURE [SECONDS]
"""
import os
import subprocess
import sys
import time

pic = sys.argv[1]
secs = float(sys.argv[2]) if len(sys.argv) > 2 else 5.0
p = subprocess.Popen(["/w/alias-view", pic], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
time.sleep(2.0)


def sample():
    out = {}
    for tid in os.listdir(f"/proc/{p.pid}/task"):
        try:
            with open(f"/proc/{p.pid}/task/{tid}/comm") as f:
                name = f.read().strip()
            with open(f"/proc/{p.pid}/task/{tid}/schedstat") as f:
                ns, _, slices = f.read().split()
            out[tid] = (name, int(ns), int(slices))
        except FileNotFoundError:
            pass
    return out


a = sample()
time.sleep(secs)
b = sample()
p.kill()
p.wait()
total_ns = 0
total_runs = 0
for tid, (name, ns, slices) in b.items():
    before = a.get(tid, (name, 0, 0))
    d_ns, d_runs = ns - before[1], slices - before[2]
    total_ns += d_ns
    total_runs += d_runs
    print(f"  thread {name:<16} ran {d_runs} times, {d_ns / 1e6:.3f} ms")
print(f"idle for {secs:.0f} s: {total_runs} wakeups, {total_ns / 1e6:.3f} ms CPU, {len(b)} threads")
