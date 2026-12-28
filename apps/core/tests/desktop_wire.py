"""A temporary socket relay for observing RPCs made by real Husk webviews."""
import json
import queue
import select
import socket
import subprocess
import sys
import tempfile
import threading

from core_wire import write_all


def line(value):
    return json.dumps(value).encode() + b"\n"


def macos_app_copy(source, home, *, debug=False):
    """Keep system preferences, WebKit and notifications off the installed app ID."""
    import filecmp
    import plistlib
    import uuid

    def run(*args):
        subprocess.run(args, check=True, timeout=60)

    bundle = source.parent.parent
    if sys.platform != "darwin" or source != bundle / "Contents/MacOS" or bundle.suffix != ".app":
        raise ValueError("Expected a macOS .app/Contents/MacOS directory")
    run("codesign", "--verify", "--deep", "--strict", bundle)
    copy = home / ("HuskDebug.app" if debug else "HuskRelease.app")
    run("ditto", bundle, copy)
    plist = copy / "Contents/Info.plist"
    if plist.resolve() != plist:
        raise ValueError("Redirected test Info.plist")
    info = plistlib.loads(plist.read_bytes())
    expected = "dev.husk.app" if debug else "husk.ingstar.im"
    if info.get("CFBundleIdentifier") != expected:
        raise ValueError(f"Expected bundle identifier {expected}")
    info["CFBundleIdentifier"] = "dev.husk.verify." + uuid.uuid4().hex
    plist.write_bytes(plistlib.dumps(info))
    # Only sign the disposable app. Leave the original helpers and their
    # hardened runtime signatures intact, including on a read-only DMG.
    run("codesign", "--force", "--sign", "-", "--timestamp=none", "--options", "runtime", copy)
    run("codesign", "--verify", "--deep", "--strict", copy)
    dest = copy / "Contents/MacOS"
    for name in ("husk-core", "husk-acp", "husk-code-mode-worker", "husk-officecli"):
        if not filecmp.cmp(source / name, dest / name, shallow=False):
            raise ValueError(f"Changed helper in test copy: {name}")
    return dest


def dial(ticket):
    with socket.socket(socket.AF_UNIX) as sock:
        sock.settimeout(25)
        sock.connect(ticket["socket"])
        return sock.makefile("rwb", buffering=0)


def forward(peer, ticket, hold, events):
    with peer, peer.makefile("rwb") as client, dial(ticket) as core:
        peer.settimeout(25)
        header = client.read(32)
        assert header == bytes(ticket["token"])
        hello = client.readline()
        assert json.loads(hello)["window"]
        write_all(core, header + hello)
        peer.sendall(core.readline())
        msg = client.readline()
        if not msg:
            return
        write_all(core, msg)
        reply = core.readline()
        if not reply:  # An in-flight request can race the disposable owner's exit.
            return
        peer.sendall(reply)
        op = json.loads(msg)
        opened = op["op"] == "join"
        observed = json.loads(reply)
        # Multiple bundles now share one endpoint. Keep the window identifier
        # only in the observation queue, without changing the wire response.
        if not opened:
            observed["observed_window"] = op["window"]
        events.put((ticket["generation"], "join" if opened else op["request"]["op"], observed))
        if opened:
            while True:
                readable, _, _ = select.select([peer, core], [], [], 25)
                if peer in readable or not readable:
                    return
                frame = core.readline()
                if not frame:
                    hold.wait(15)
                    return
                peer.sendall(frame)


class WindowRelay:
    """Only a disposable profile's desktop ticket points at this listener."""

    def __init__(self, stack, path, ticket):
        self.path = path
        self.events = queue.Queue()
        self.listener = stack.enter_context(socket.socket(socket.AF_UNIX))
        self.endpoint = stack.enter_context(tempfile.TemporaryDirectory(dir="/tmp")) + "/socket"
        self.listener.bind(self.endpoint)
        self.listener.listen(64)
        self.owner = None
        self.publish(ticket)
        threading.Thread(target=self.accept, daemon=True).start()

    def publish(self, ticket):
        if self.path.is_symlink() or json.loads(self.path.read_text()) != ticket:
            raise RuntimeError("The disposable Core ticket changed before the test connected")
        old = self.owner
        self.owner = (ticket, threading.Event())
        self.path.write_bytes(line(dict(ticket, socket=self.endpoint)))
        if old:
            # Only release the old subscription's EOF once discovery is ready.
            old[1].set()

    def accept(self):
        while True:
            try:
                peer, _ = self.listener.accept()
            except OSError:
                return
            threading.Thread(target=self.relay, args=(peer, *self.owner), daemon=True).start()

    def relay(self, peer, ticket, hold):
        try:
            forward(peer, ticket, hold, self.events)
        except (BrokenPipeError, ConnectionResetError, ConnectionRefusedError, FileNotFoundError):
            # In-flight calls can race the exit of a GUI or a Core. The test
            # still requires every expected reply with the right generation.
            pass
        except Exception as error:
            self.events.put((ticket["generation"], "relay_error", str(error)))
