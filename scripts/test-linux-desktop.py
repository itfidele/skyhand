#!/usr/bin/env python3
"""Drive a real GTK window through Skyhand's MCP interface on a private display.

Needs Xvfb, openbox, xdotool, dbus, at-spi2-core and GTK 3 for Python.
Usage: scripts/test-linux-desktop.py path/to/skyhand [screenshot.png]
"""
import base64
import json
import os
import pathlib
import signal
import subprocess
import sys
import tempfile
import time

APP = """
import sys, gi, signal
gi.require_version("Gtk", "3.0")
from gi.repository import GLib, Gtk
log = lambda *a: print(*a, file=open(sys.argv[1], "a"), flush=True)
win = Gtk.Window(title=sys.argv[2], default_width=640, default_height=480)
box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6)
entry = Gtk.Entry()
entry.get_accessible().set_name("Name")
entry.connect("changed", lambda e: log("text", e.get_text()))
entry.connect("activate", lambda e: log("submitted"))
box.add(entry)

# Paint a progress bar inside the field without changing its name or bounds.
def show_progress():
    entry.set_progress_fraction(0.5)
    log("progress")
    return GLib.SOURCE_REMOVE

GLib.unix_signal_add(GLib.PRIORITY_DEFAULT, signal.SIGUSR1, show_progress)
for name in ("Search", "Send"):
    button = Gtk.Button(label=name)
    button.connect("clicked", lambda b: log("clicked", b.get_label()))
    box.add(button)
if sys.argv[2] == "Login":
    box.add(Gtk.Entry(visibility=False))
# A focusable row without an accessible action needs a real pointer click.
row = Gtk.EventBox(can_focus=True)
row.add(Gtk.Label(label="row"))
row.get_accessible().set_name("Desktop")
row.connect("button-press-event", lambda *a: log("pointer", a[1].button))
box.add(row)
scroll = Gtk.ScrolledWindow(vexpand=True)
scroll.add(Gtk.Label(label="\\n".join(map(str, range(200)))))
scroll.get_vadjustment().connect("value-changed", lambda a: log("scrolled", int(a.get_value()) > 0))
box.add(scroll)
win.add(box)
win.connect("destroy", Gtk.main_quit)
win.show_all()
Gtk.main()
"""


def wait(what, check, seconds=10):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if value := check():
            return value
        time.sleep(0.05)
    raise AssertionError(f"Timed out waiting for {what}")


class Skyhand:
    def __init__(self, binary, home):
        self.process = subprocess.Popen(
            [binary, "mcp", "--act"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            text=True, env={**os.environ, "SKYHAND_HOME": str(home)})
        self.id = 0
        self.rpc("initialize", protocolVersion="2025-06-18", capabilities={},
                 clientInfo={"name": "test", "version": "1"})

    def rpc(self, method, **params):
        self.id += 1
        request = {"jsonrpc": "2.0", "id": self.id, "method": method, "params": params}
        print(json.dumps(request), file=self.process.stdin, flush=True)
        line = self.process.stdout.readline()
        assert line, "Skyhand exited"
        return json.loads(line)

    def call(self, name, **arguments):
        reply = self.rpc("tools/call", name=name, arguments=arguments)
        result = reply.get("result", {})
        failed = "error" in reply or result.get("isError")
        return not failed, result.get("content") or reply

    def tree(self):
        ok, content = self.call("ui_tree")
        assert ok, content
        return json.loads(content[0]["text"])


def find(tree, label):
    found = [e["id"] for e in tree["elements"] if e["label"] == label]
    assert len(found) == 1, (label, tree["elements"])
    return found[0]


def main(binary, screenshot=None):
    work = pathlib.Path(tempfile.mkdtemp(prefix="skyhand-test-"))
    log = work / "events"
    log.touch()
    children = [subprocess.Popen(["openbox"], stderr=subprocess.DEVNULL)]

    def app(title):
        child = subprocess.Popen([sys.executable, "-c", APP, str(log), title])
        children.append(child)
        wait(title, lambda: subprocess.run(
            ["xdotool", "search", "--sync", "--name", f"^{title}$", "windowactivate", "--sync"],
            capture_output=True).returncode == 0)
        time.sleep(1)  # AT-SPI registers the new window shortly after it maps.
        return child

    def logged(line):
        wait(line, lambda: line in log.read_text().splitlines())

    def session(name):
        child = Skyhand(binary, work / name)
        children.append(child.process)
        time.sleep(0.8)  # Let the setup input age past the quiet period.
        return child

    try:
        window = app("Form")
        point = subprocess.run(
            [binary, "run", "Find Search"], stdin=subprocess.DEVNULL, capture_output=True,
            text=True, timeout=15, env={**os.environ, "SKYHAND_HOME": str(work / "point")})
        assert point.returncode == 0 and point.stdout.strip() == "Search", point
        assert "clicked Search" not in log.read_text()
        print("ok  finds a control without an account, model or click")

        s = session("actions")
        tree = s.tree()
        assert tree["title"] == "Form", tree

        ok, content = s.call("screenshot")
        assert ok and content[1]["mimeType"] == "image/png", content
        png = base64.b64decode(content[1]["data"])
        assert png.startswith(b"\x89PNG") and len(png) > 2000
        if screenshot:
            pathlib.Path(screenshot).write_bytes(png)
        print("ok  observes and captures only the focused window")

        ok, detail = s.call("click", id=find(tree, "Name"))
        assert ok, detail
        ok, detail = s.call("type_text", text="Zoë ✓")
        assert ok, detail
        logged("text Zoë ✓")
        ok, detail = s.call("type_text", text="Ab!")
        assert ok, detail
        wait("typed text", lambda: "Ab!" in log.read_text())
        assert "submitted" not in log.read_text()
        print("ok  fills an empty field, then types into it with keys")

        ok, detail = s.call("click", id=find(s.tree(), "Search"))
        assert ok, detail
        logged("clicked Search")
        print("ok  invokes a button through accessibility")

        ok, detail = s.call("click", id=find(s.tree(), "Desktop"))
        assert ok, detail
        logged("pointer 1")
        print("ok  clicks a control that has no accessible action")

        subprocess.run(["xdotool", "mousemove", "5", "5"], check=True)
        # Moving the mouse takes control away from the previous session.
        s = session("scroll")
        s.tree()
        ok, detail = s.call("scroll", dy=360)
        assert ok, detail
        logged("scrolled True")
        print("ok  scrolls the focused window, not what is under the pointer")

        tree = s.tree()
        subprocess.run(["xdotool", "mousemove_relative", "7", "7"], check=True)
        time.sleep(0.2)
        ok, detail = s.call("click", id=find(tree, "Search"))
        assert not ok and log.read_text().count("clicked Search") == 1, detail
        print("ok  yields to someone else's mouse")

        # The pointer must not change the screenshot, but a real repaint
        # must still invalidate a click even when the AT-SPI tree is unchanged.
        s = session("repaint")
        ok, content = s.call("screenshot")
        assert ok, content
        before = json.loads(content[0]["text"])
        window.send_signal(signal.SIGUSR1)
        logged("progress")
        ok, detail = s.call("click", id=find(before, "Search"))
        assert not ok and "target changed while Skyhand was pointing" in json.dumps(detail), detail
        assert log.read_text().count("clicked Search") == 1
        assert s.tree()["elements"] == before["elements"]
        print("ok  refuses a stale screenshot after a pixel-only change")

        s = session("approval")
        ok, detail = s.call("run_task", task="Click Send")
        assert not ok and "pproval" in json.dumps(detail), detail
        assert "clicked Send" not in log.read_text()
        print("ok  holds a risky click for approval")

        s = session("stop")
        tree = s.tree()
        subprocess.run(["xdotool", "key", "alt+Escape"], check=True)
        time.sleep(0.3)
        ok, detail = s.call("ui_tree")
        assert not ok and "Emergency stop" in json.dumps(detail), detail
        again = subprocess.run(
            [binary, "run", "Open Files", "--control", "--brain", "commands"],
            stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=15,
            env={**os.environ, "SKYHAND_HOME": str(work / "stop")})
        assert again.returncode != 0 and "Emergency stop" in again.stderr, again
        print("ok  stops on Alt+Escape and stays stopped")
        window.terminate()

        app("Login")
        s = session("password")
        ok, detail = s.call("ui_tree")
        assert not ok and "rotected" in json.dumps(detail), detail
        print("ok  refuses a window with a password field")
    finally:
        for child in reversed(children):
            child.kill()


if __name__ == "__main__":
    if "SKYHAND_TEST_SESSION" not in os.environ:
        # A private display and D-Bus session, so nothing reaches a real desktop.
        env = {k: v for k, v in os.environ.items() if k not in ("WAYLAND_DISPLAY", "XDG_SESSION_TYPE")}
        env.update(SKYHAND_TEST_SESSION="1", GTK_MODULES="gail:atk-bridge", NO_AT_BRIDGE="0")
        sys.exit(subprocess.call(
            ["xvfb-run", "-a", "-s", "-screen 0 1280x800x24", "dbus-run-session", "--",
             sys.executable, *sys.argv], env=env))
    main(*sys.argv[1:])
