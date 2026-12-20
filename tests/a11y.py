#!/usr/bin/env python3
"""Uses the real viewer as a screen reader or an agent would: the release build in a headless
compositor, found and pressed by role and name through the real AT-SPI registry and libatspi.

  cargo build --release
  python3 -B tests/a11y.py [--keep]

Nothing here reaches the desktop: tests/harness/isolate.py puts the run in bubblewrap (or, in
CI, checks it's in the job's container), and the compositor, the two D-Bus buses, HOME, every
XDG folder and the pictures are the run's own, in /tmp/av-a11y-*. The viewer runs as a test
session (src/clock.rs), so Delete can only reach the scratch Trash and the time stands still
until the test moves it. The scratch folder goes after a clean run, and stays after a failure
or with --keep. The tree at each step is written as JSON to its `trees` folder, or to the
folder A11Y_TREES names.

The compositor is sway, or weston where sway isn't installed. Copying and a theme change are
checked only with sway, wtype, wl-clipboard and grim; CI must have them.
"""
import base64
import json
import os
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
import time
import warnings
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tests/harness"))
from isolate import CONTAINER, MARK, isolate  # noqa: E402

APP = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "release/alias-view"
CI = os.environ.get("CI") == "true"
FAKE_NOW, TRASHED_AT = "2026-12-08T09:00:00-07:00", "2026-12-08T09:00:00"
# Two 8x8 frames, 0.1 s each, round and round.
GIF = base64.b64decode(
    "R0lGODlhCAAIAPAAAP8AAAAAACH/C05FVFNDQVBFMi4wAwEAAAAh+QQACgAAACwAAAAACAAIAAACB4SPqcvtXQAAIfkEAAoAAAAsAAAAAAgACACAAAD/AAAAAgeEj6nL7V0AADs="
)
# What has to have a name: a person is told of these, or can press them.
NAMED = {"frame", "image", "video", "button", "push button", "toggle button", "slider", "spin button", "list box", "list item", "dialog", "panel", "grouping"}
PROCS = []  # All that was started, so even a session that failed to start is stopped.
SCRATCH = Path()  # Set in main(), short: a socket's path has to fit in 108 bytes.


def png(path, w, h, rgb):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    rows = (b"\0" + bytes(rgb) * w) * h
    path.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))


def wait(what, get, timeout=15):
    """Until `get` gives something true. What it last gave, or raised, is in the failure."""
    deadline = time.monotonic() + timeout
    while True:
        try:
            got = get()
            if got:
                return got
        except (LookupError, GLib.Error) as e:
            got = e
        assert time.monotonic() < deadline, f"{what}: {got!r}"
        time.sleep(0.05)


class Session:
    """The compositor, the buses, the registry and the scratch folders."""

    def __init__(self):
        self.run = SCRATCH / "run"
        for d in ("run", "home", "data", "state", "config", "cache", "pictures"):
            (SCRATCH / d).mkdir(mode=0o700)
        self.env = {
            "PATH": "/usr/bin:/bin", "LANG": "C.UTF-8", "HOME": str(SCRATCH / "home"), "XDG_RUNTIME_DIR": str(self.run),
            **{f"XDG_{k.upper()}_HOME": str(SCRATCH / k) for k in ("data", "state", "config", "cache")},
            "DBUS_SESSION_BUS_ADDRESS": "unix:path=/nonexistent", "DBUS_SYSTEM_BUS_ADDRESS": "unix:path=/nonexistent",
        }
        self.compositor = self.start_compositor()
        # The accessibility bus, then a session bus that says where it is.
        a11y = self.bus("a11y", {})
        launcher = f"[D-BUS Service]\nName=org.a11y.Bus\nExec=/usr/bin/python3 -B {ROOT / 'tests/harness/a11y_bus.py'} {a11y}\n"
        self.env["DBUS_SESSION_BUS_ADDRESS"] = self.bus("session", {"org.a11y.Bus.service": launcher})
        self.env["AT_SPI_BUS_ADDRESS"] = a11y
        registry = next(p for p in (Path("/usr/lib/at-spi2-registryd"), Path("/usr/libexec/at-spi2-registryd")) if p.exists())
        self.spawn("registry", [registry])
        os.environ.update({k: self.env[k] for k in ("XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS", "AT_SPI_BUS_ADDRESS", "HOME")})
        self.keyboard = None
        if self.compositor == "sway" and shutil.which("wtype"):
            # Held open and silent, so the seat has a keyboard and the window its focus.
            self.keyboard = self.spawn("wtype", ["wtype", "-s", "86400000"])

    def spawn(self, name, argv, **more):
        p = subprocess.Popen([str(a) for a in argv], env=self.env, stdin=subprocess.DEVNULL, stderr=open(SCRATCH / f"{name}.log", "a"),
                             **{"stdout": subprocess.DEVNULL, **more})
        PROCS.append(p)
        return p

    def start_compositor(self):
        assert shutil.which("sway") or not CI, "CI must have sway"
        if shutil.which("sway"):
            name = "sway"
            (SCRATCH / "sway.conf").write_text("output HEADLESS-1 resolution 1280x800 scale 1\ndefault_border none\n")
            argv = ["sway", "-c", SCRATCH / "sway.conf"]
            self.env.update(WLR_BACKENDS="headless", WLR_RENDERER="pixman", WLR_LIBINPUT_NO_DEVICES="1", LIBSEAT_BACKEND="noop")
        else:
            assert shutil.which("weston"), "needs sway or weston"
            name = "weston"
            argv = ["weston", "--backend=headless", "--renderer=pixman", "--width=1280", "--height=800", "--no-config", "--socket=wayland-1"]
        if os.environ[MARK] != CONTAINER:
            # No devices at all, so no graphics card and no input.
            argv = ["bwrap", "--die-with-parent", "--ro-bind", "/", "/", "--dev", "/dev", "--bind", SCRATCH, SCRATCH, *argv]
        p = self.spawn(name, argv)

        def socket():
            assert p.poll() is None, f"{name} exited: {(SCRATCH / f'{name}.log').read_text()[-2000:]}"
            return [s for s in self.run.glob("wayland-*") if s.suffix != ".lock"]

        self.env["WAYLAND_DISPLAY"] = wait(f"{name} starting", socket)[0].name
        return name

    def bus(self, name, services):
        """A D-Bus bus of our own that starts only `services`: no portals, no desktop's."""
        conf, sdir = SCRATCH / f"{name}.conf", SCRATCH / f"{name}-services"
        sdir.mkdir()
        for file, text in services.items():
            (sdir / file).write_text(text)
        conf.write_text(f"""<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>unix:path={SCRATCH / name}.sock</listen><auth>EXTERNAL</auth><servicedir>{sdir}</servicedir>
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>
""")
        p = self.spawn(name, ["dbus-daemon", "--nofork", "--print-address=1", f"--config-file={conf}"], stdout=subprocess.PIPE)
        address = p.stdout.readline().decode().strip()
        assert address, f"no {name} bus"
        return address.split(",guid=")[0]


class Viewer:
    """The running viewer, as the registry has it."""

    steps = 0

    def __init__(self, session, *files):
        self.session = session
        session.env.update(ALIAS_VIEW_TEST_SESSION="1", ALIAS_FAKE_NOW=FAKE_NOW)
        self.proc = session.spawn("viewer", [APP, *files])
        wait("the viewer in the registry", self.root)

    def root(self):
        assert self.proc.poll() is None, f"the viewer exited with {self.proc.returncode}: {(SCRATCH / 'viewer.log').read_text()[-2000:]}"
        # libatspi keeps what it read; its updates come through the main loop.
        while GLib.MainContext.default().iteration(False):
            pass
        desktop = Atspi.get_desktop(0)
        desktop.clear_cache()
        for i in range(desktop.get_child_count()):
            app = desktop.get_child_at_index(i)
            if app is not None and app.get_process_id() == self.proc.pid and app.get_child_count():
                return app
        raise LookupError("not there")

    def nodes(self):
        """Every part, depth first: (what it is, its depth)."""
        out = []

        def walk(o, depth):
            out.append((o, depth))
            for i in range(o.get_child_count()):
                c = o.get_child_at_index(i)
                if c is not None:
                    walk(c, depth + 1)

        walk(self.root(), 0)
        return out

    def find(self, name, role=None):
        for o, _ in self.nodes():
            if o.get_name() == name and (role is None or o.get_role_name() == role):
                return o
        raise LookupError(f"no {role or 'part'} named {name!r} in {[(o.get_role_name(), o.get_name()) for o, _ in self.nodes()]}")

    def has(self, name, role=None):
        try:
            return self.find(name, role)
        except LookupError:
            return None

    def picture(self):
        """The picture's name and description."""
        for o, _ in self.nodes():
            if o.get_role_name() in ("image", "video"):
                return o.get_name(), o.get_description()
        raise LookupError("no picture")

    def shows(self, name):
        wait(f"{name} showing", lambda: self.picture()[0] == name or (_ for _ in ()).throw(LookupError(self.picture())))

    def press(self, name):
        """Does the part's one action, once it's there and can be pressed."""

        # A panel has the same name as the button that opens it.
        def able():
            return next((o for o, _ in self.nodes() if o.get_name() == name and o.get_action_iface() is not None and on(o, "SENSITIVE")), None)

        o = wait(f"{name!r} able to be pressed", able)
        assert o.get_action_iface().do_action(0), f"{name}: the press was refused"

    def says(self, words):
        """The toast, in the status node."""
        wait(f"{words!r} said", lambda: any(words in (o.get_name() or "") for o, _ in self.nodes() if o.get_role_name() in ("status bar", "statusbar")))

    def check(self, step):
        """Writes the tree down, and fails on anything a person would meet without a name."""
        tree = [describe(o, depth) for o, depth in self.nodes()]
        Viewer.steps += 1
        out = Path(os.environ.get("A11Y_TREES") or SCRATCH / "trees")
        out.mkdir(parents=True, exist_ok=True)
        (out / f"{Viewer.steps:02}-{step}.json").write_text(json.dumps(tree, indent=1))
        bare = [n for n in tree if not n["name"].strip() and (n["role"] in NAMED or "actions" in n or "focusable" in n["states"])]
        assert not bare, f"{step}: no name on {bare}"
        print(f"ok: {step} ({len(tree)} parts, every control named)")


def on(o, state):
    return o.get_state_set().contains(getattr(Atspi.StateType, state))


def describe(o, depth):
    states = o.get_state_set()
    d = {"depth": depth, "role": o.get_role_name(), "name": o.get_name() or "", "description": o.get_description() or "",
         "states": sorted(s.value_nick for s in (Atspi.StateType(v) for v in range(Atspi.StateType.LAST_DEFINED)) if states.contains(s))}
    action, value = o.get_action_iface(), o.get_value_iface()
    if action is not None and action.get_n_actions():
        d["actions"] = [Atspi.Action.get_action_name(action, i) for i in range(action.get_n_actions())]
    if value is not None:
        d["value"] = Atspi.Value.get_current_value(value)
    return d


def pictures():
    d = SCRATCH / "pictures"
    png(d / "a.png", 2000, 1500, (200, 60, 40))
    png(d / "b.png", 300, 200, (40, 160, 60))
    (d / "c.gif").write_bytes(GIF)
    (d / "d.mp4").write_bytes(b"not a video")
    return d


def look_around(v):
    """Steps, zoom, panels and the grid."""
    v.shows("a.png, 1 of 4")
    assert v.picture()[1].endswith("fitted to the window"), v.picture()
    assert not on(v.find("Play animation"), "PRESSED"), "a still picture isn't playing"
    v.check("picture")
    v.press("Next picture")
    v.shows("b.png, 2 of 4")
    v.press("Previous picture")
    v.shows("a.png, 1 of 4")
    assert not on(v.find("Move right"), "SENSITIVE"), "nothing to move around yet"
    v.press("Actual size")
    wait("the zoom said", lambda: v.picture()[1] == "Zoom 100%, zoomed in")
    for way in ("right", "down", "left", "up"):
        v.press(f"Move {way}")
    v.check("zoomed")
    v.press("Fit to the window")
    wait("fitted again", lambda: v.picture()[1].endswith("fitted to the window"))

    v.press("Picture info")
    wait("the info panel", lambda: v.has("Size: 2000 \u00d7 1500 pixels"))
    v.check("info")
    v.press("Back out")
    wait("the info panel gone", lambda: not v.has("Size: 2000 \u00d7 1500 pixels"))
    v.press("Keys")
    wait("the key list", lambda: v.has("Keys", "dialog"))
    v.check("keys")
    v.press("Keys")
    wait("the key list gone", lambda: not v.has("Keys", "dialog"))

    v.press("Folder grid")
    wait("the grid, on the picture showing", lambda: on(v.find("a.png, 1 of 4", "list item"), "SELECTED"))
    v.check("grid")
    v.press("c.gif, 3 of 4")
    v.shows("c.gif, 3 of 4")
    wait("the grid gone", lambda: not v.has("Pictures in this folder"))
    wait("the animation playing", lambda: on(v.find("Play animation"), "PRESSED"))
    v.press("Play animation")
    v.says("Paused")
    assert not on(v.find("Play animation"), "PRESSED")
    v.check("animation")


def trash_and_undo(v, folder):
    """Into the scratch Trash and back, and the toast's time without waiting for it."""
    v.press("First picture")
    v.shows("a.png, 1 of 4")
    v.press("Next picture")
    v.shows("b.png, 2 of 4")
    v.press("Move to the Trash")
    v.shows("c.gif, 2 of 3")
    v.says("Moved b.png to the Trash")
    trash = SCRATCH / "data/Trash"
    assert not (folder / "b.png").exists() and (trash / "files/b.png").exists()
    info = (trash / "info/b.png.trashinfo").read_text()
    assert f"DeletionDate={TRASHED_AT}\n" in info, info
    v.check("trashed")
    # The toast's 4 s don't pass until the clock is moved, however slow the machine is.
    clock = v.find("Test clock").get_value_iface()
    Atspi.Value.set_current_value(clock, 3.9)
    wait("the clock moved", lambda: Atspi.Value.get_current_value(v.find("Test clock").get_value_iface()) == 3.9)
    v.says("Moved b.png to the Trash")
    Atspi.Value.set_current_value(v.find("Test clock").get_value_iface(), 4.0)
    wait("the toast gone", lambda: not any("Moved b.png" in (o.get_name() or "") for o, _ in v.nodes()))
    v.press("Put back from the Trash")
    v.shows("b.png, 2 of 4")
    assert (folder / "b.png").exists() and not list((trash / "files").iterdir()) and not list((trash / "info").iterdir())


def copy(v, session):
    tools = session.keyboard and shutil.which("wl-paste")
    assert tools or not CI, "CI must have sway, wtype and wl-clipboard"
    if not tools:
        print("skipped: copy (needs sway, wtype and wl-clipboard)")
        return
    v.press("Copy")
    v.says("Copied b.png")
    got = subprocess.run(["wl-paste", "--type", "image/png"], env=session.env, capture_output=True, timeout=20)
    assert got.returncode == 0 and got.stdout.startswith(b"\x89PNG"), got
    print("ok: copy (pasted as a PNG)")


def theme(session):
    """A theme written after the viewer opened, into a state folder that was empty."""
    tools = session.compositor == "sway" and shutil.which("grim")
    assert tools or not CI, "CI must have sway and grim"
    if not tools:
        print("skipped: theme (needs sway and grim)")
        return

    def around():
        """The colour above the picture, which is small and in the middle of the screen."""
        ppm = subprocess.run(["grim", "-t", "ppm", "-g", "640,200 1x1", "-"], env=session.env, capture_output=True, timeout=20, check=True).stdout
        return ppm[-3:].hex()

    wait("the built-in light theme", lambda: around() == "fafafa" or (_ for _ in ()).throw(LookupError(around())))
    new = SCRATCH / "state/aliasos/current/theme"
    new.mkdir(parents=True)
    (new / "colors.toml").write_text('background = "#102030"\nforeground = "#ffffff"\n')
    wait("the new theme", lambda: around() == "102030" or (_ for _ in ()).throw(LookupError(around())))
    print("ok: theme (picked up while open)")


def video(v):
    """The compositor here can't show video, but the controls are still there by name."""
    v.press("Last picture")
    wait("the video's controls", lambda: v.has("Position", "slider") and v.has("Volume", "slider") and v.has("Say the position"))
    v.check("video")
    assert on(v.find("Mute"), "SENSITIVE")


def other_disk(session):
    """A picture on another disk than the scratch Trash stays where it is."""
    there = Path(tempfile.mkdtemp(prefix="alias-view-a11y-", dir="/dev/shm"))
    trash = Path(f"/dev/shm/.Trash-{os.getuid()}")
    had = trash.exists()
    try:
        assert there.stat().st_dev != SCRATCH.stat().st_dev, "/dev/shm isn't another disk here"
        png(there / "far.png", 20, 20, (1, 2, 3))
        v = Viewer(session, there / "far.png")
        v.shows("far.png, 1 of 1")
        v.press("Move to the Trash")
        v.says("another disk")
        assert (there / "far.png").exists() and trash.exists() == had
        v.check("another-disk")
        quit_by(v, "Back out")
    finally:
        shutil.rmtree(there)
        if not had:
            shutil.rmtree(trash, ignore_errors=True)  # Only there if the check above failed.


def quit_by(v, name):
    v.press(name)
    assert v.proc.wait(10) == 0, f"{name}: exit code {v.proc.returncode}"
    print(f"ok: {name} quits")


def main():
    global SCRATCH, Atspi, GLib
    isolate()
    assert APP.exists(), f"no {APP}: run cargo build --release first"
    import gi

    gi.require_version("Atspi", "2.0")
    from gi.repository import Atspi, GLib

    warnings.filterwarnings("ignore", category=DeprecationWarning)
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    SCRATCH = Path(tempfile.mkdtemp(prefix="av-a11y-", dir="/tmp"))
    clean = False
    try:
        session = Session()
        Atspi.init()
        folder = pictures()
        v = Viewer(session, folder)
        look_around(v)
        trash_and_undo(v, folder)
        copy(v, session)
        theme(session)
        video(v)
        quit_by(v, "Quit")
        other_disk(session)
        clean = True
        print(f"all passed, in headless {session.compositor}")
    finally:
        for p in reversed(PROCS):
            p.kill()
            p.wait()
        if clean and "--keep" not in sys.argv:
            shutil.rmtree(SCRATCH)
        else:
            print(f"kept {SCRATCH}: logs and trees", file=sys.stderr)


if __name__ == "__main__":
    main()
