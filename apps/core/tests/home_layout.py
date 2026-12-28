"""Exercise a previous managed install using only disposable Unix homes."""

import fcntl
import json
import os
from pathlib import Path
import select
import shutil
import socket
import subprocess
import sys
import tempfile
from contextlib import contextmanager

from core_wire import write_all

binary = Path(sys.argv[1]).resolve()


def environment(home):
    env = dict(os.environ, HOME=str(home), XDG_DATA_HOME=str(home / "xdg-data"),
               XDG_CONFIG_HOME=str(home / "xdg-config"))
    if sys.platform == "darwin":
        env["CFFIXED_USER_HOME"] = str(home)
    env.pop("AGENT_SESSION_DB", None)
    return env


def cli(home, *args, success=True):
    result = subprocess.run([binary, *args], cwd=home, env=environment(home),
                            stdin=subprocess.DEVNULL, capture_output=True, timeout=15)
    assert (result.returncode == 0) == success, (args, result.stderr)
    return result


@contextmanager
def managed(home):
    with subprocess.Popen([binary, "--managed"], cwd=home, env=environment(home),
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE) as proc:
        try:
            assert select.select([proc.stdout], [], [], 12)[0]
            startup = proc.stdout.readline()
            assert startup, proc.stderr.read()
            current = home / ".husk"
            ticket = json.loads((current / "config/desktop.ticket").read_bytes())
            assert ticket["pid"] == proc.pid and ticket["profile"] == "husk-core"
            for nested in ("dev", "husk-core", "husk-core-dev"):
                assert not (current / nested).exists()
            project = home / "project"
            project.mkdir(exist_ok=True)
            with socket.socket(socket.AF_UNIX) as sock:
                sock.settimeout(5)
                sock.connect(ticket["socket"])
                with sock.makefile("rwb", buffering=0) as stream:
                    hello = dict(version=1, generation=ticket["generation"], workspace=str(project))
                    write_all(stream, bytes(ticket["token"]) + json.dumps(hello).encode() + b"\n")
                    assert json.loads(stream.readline())["ok"]
                    write_all(stream, b'{"op":"info"}\n')
                    info = json.loads(stream.readline())["result"]
                    assert Path(info["database"]) == current / "data/memory.db"
                    yield Path(info["config"])
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    assert proc.wait(timeout=8) == 0, proc.stderr.read()
                except subprocess.TimeoutExpired:
                    proc.kill()
                    raise


with tempfile.TemporaryDirectory() as tmp:
    base = Path(tmp).resolve()
    home = base / "original"
    home.mkdir()
    old_base = (home / "Library/Application Support" if sys.platform == "darwin"
                else home / "xdg-data")
    old = old_base / "husk-core-dev"
    old.mkdir(parents=True, mode=0o700)
    for part in ("data", "config", "native"):
        (old / part).mkdir(mode=0o700)
    (old / "format.json").write_text('{"format":1}')
    (old / "config/config.toml").write_text("# original\n")
    (old / "config/editor.ticket").write_text("obsolete")
    (old / "config/AGENTS.md").write_text("private rules")
    (old / "native/settings.toml").write_text("cpu_raster = true\n")
    (old / "data/user-note").write_text("copied once")
    shared = home / ".husk"
    shared.mkdir(mode=0o755)
    (shared / "attachments").mkdir()
    (shared / "attachments/keep").write_text("keep")
    writer = os.open(old, os.O_RDONLY)
    try:
        fcntl.flock(writer, fcntl.LOCK_EX)
        cli(home, "--managed", success=False)
        assert not (shared / "format.json").exists()
    finally:
        os.close(writer)
    with managed(home) as config:
        assert config == shared / "config.toml" and config.read_text() == "# original\n"
        assert (shared / "config/AGENTS.md").read_text() == "private rules"
        assert (shared / "native/settings.toml").read_text() == "cpu_raster = true\n"
        assert (shared / "data/user-note").read_text() == "copied once"
        assert (shared / "attachments/keep").read_text() == "keep"
        assert not (shared.stat().st_mode & 0o077)
        assert not (config.stat().st_mode & 0o077)
    assert (old / "config/editor.ticket").read_text() == "obsolete"
    assert (old / "config/config.toml").read_text() == "# original\n"
    config.write_text("# changed\n")
    with managed(home) as reopened:
        assert reopened.read_text() == "# changed\n"
    snapshot = base / "snapshot"
    cli(home, "--backup", snapshot)
    assert (snapshot / "config/config.toml").read_text() == "# changed\n"
    assert not (snapshot / "config/editor.ticket").exists()
    for existing in (False, True):
        restore = base / f"restore-{existing}"
        target = restore / ".husk/config.toml"
        target.parent.mkdir(parents=True, mode=0o700)
        if existing:
            target.write_text("# already present\n")
        cli(restore, "--restore", snapshot)
        expected = "# already present\n" if existing else "# changed\n"
        assert target.read_text() == expected
        with managed(restore) as path:
            assert path == target and path.read_text() == expected
    redirected = base / "redirected"
    redirected.mkdir()
    (redirected / ".husk").symlink_to(shared, target_is_directory=True)
    cli(redirected, "--managed", success=False)
    assert config.read_text() == "# changed\n"
    print("Unified home, busy-owner barrier, model backup and safe restore OK")

    # Source precedence is independent of which build the user starts.
    both = base / "previous-builds"
    previous_base = (both / "Library/Application Support" if sys.platform == "darwin"
                     else both / "xdg-data")
    for name in ("husk-core-dev", "husk-core"):
        prior = previous_base / name
        prior.mkdir(mode=0o700, parents=True)
        (prior / "config").mkdir(mode=0o700)
        (prior / "config/config.toml").write_text(f"# {name}\n")
        (prior / "format.json").write_text('{"format":1}')
    with managed(both) as path:
        assert path == both / ".husk/config.toml"
        assert path.read_text() == "# husk-core\n"
    for name in ("husk-core-dev", "husk-core"):
        assert (previous_base / name / "config/config.toml").read_text() == f"# {name}\n"
    print("Both old managed sources retained, release settings take precedence")

    incomplete = base / "incomplete"
    previous_base = (incomplete / "Library/Application Support" if sys.platform == "darwin"
                     else incomplete / "xdg-data")
    for name in ("husk-core", "husk-core-dev"):
        (previous_base / name).mkdir(mode=0o700, parents=True)
    log = previous_base / "husk-core/native/logs/husk.log"
    log.parent.mkdir(parents=True)
    log.write_text("ignore")
    note = previous_base / "husk-core-dev/data/keep"
    note.parent.mkdir()
    note.write_text("only copy")
    cli(incomplete, "--migrate-home")
    assert (incomplete / ".husk/data/keep").read_bytes() == note.read_bytes()
    print("A log-only directory cannot hide another old installation")

    # A stopped embedded client could leave redb with a good last commit but
    # without allocator metadata. Never repair its only copy in place.
    crashed = base / "crashed"
    crashed.mkdir()
    with subprocess.Popen([binary, "--managed"], cwd=crashed,
                          env=environment(crashed), stdout=subprocess.PIPE) as child:
        try:
            assert select.select([child.stdout], [], [], 12)[0]
            assert json.loads(child.stdout.readline())["pid"] == child.pid
        finally:
            child.kill()
            child.wait()
    dead = crashed / ".husk"
    previous = dead / "data/memory.db"
    raw = previous.read_bytes()
    exact = base / "recoverable"
    cli(crashed, "--snapshot-legacy", dead / "data", dead / "config", exact)
    assert (exact / "data/memory.db").read_bytes() == previous.read_bytes() == raw
    reopened = base / "recovered"
    reopened.mkdir()
    cli(reopened, "--restore", exact)
    with managed(reopened):
        pass
    assert (exact / "data/memory.db").read_bytes() == previous.read_bytes() == raw
    previous.write_bytes(b"invalid database" + raw[16:])
    cli(crashed, "--snapshot-legacy", dead / "data", dead / "config",
        base / "corrupt", success=False)
    assert not (base / "corrupt").exists()
    print("Unclean redb recovered on a copy, corrupt data rejected")

    # A committed move can finish even after the previous install disappears.
    resumed = base / "resume"
    dst = resumed / ".husk"
    dst.mkdir(mode=0o700, parents=True)
    shutil.copytree(snapshot, dst / "home-snapshot")
    shutil.copyfile(snapshot / "snapshot.json", dst / "restore.pending")
    shutil.copytree(snapshot / "config", dst / "config")
    cli(resumed, "--migrate-home")
    assert (dst / "config.toml").read_bytes() == config.read_bytes()
    assert not (dst / "config/config.toml").exists()
    assert not (dst / "restore.pending").exists()
    assert (dst / "data/user-note").read_text() == "copied once"
    print("Interrupted home migration resumed from the verified inventory")

    for blank in (False, True):
        fresh = base / f"empty-{blank}"
        previous_base = (fresh / "Library/Application Support" if sys.platform == "darwin"
                         else fresh / "xdg-data")
        empty = previous_base / "husk-core"
        empty.mkdir(parents=True, mode=0o700)
        (empty / "native/logs").mkdir(parents=True)
        (empty / "native/logs/husk.log").write_text("ignore")
        (empty / "config").mkdir()
        (empty / "config/editor.ticket").write_text("obsolete")
        (empty / "data/empty").mkdir(parents=True)
        embedded = previous_base / "husk"
        (embedded / "office").mkdir(parents=True)
        (embedded / "office/keep").write_text("keep")
        if blank:
            (empty / "format.json").write_text('{"format":1}')
        cli(fresh, "--migrate-home")
        dest = fresh / ".husk"
        assert (dest / "format.json").exists() == blank
        if not blank:
            cli(fresh, "--migrate-legacy")
            assert (dest / "data/office/keep").read_text() == "keep"
        with managed(fresh):
            assert not (dest / "native/logs/husk.log").exists()
            assert (dest / "data/office/keep").exists() == (not blank)
    print("Empty initialization preserved, logs do not obscure older data")

for previous in (False, True):
    with tempfile.TemporaryDirectory() as tmp:
        clean = Path(tmp).resolve()
        if previous:
            source = clean / ("Library/Application Support" if sys.platform == "darwin" else "xdg-data") / "husk-core"
            source.mkdir(parents=True, mode=0o700)
            for part in ("data", "config", "native"):
                (source / part).mkdir(mode=0o700)
            (source / "format.json").write_text('{"format":1}')
            (source / "data/note").write_text("old")
            (source / "config/config.toml").write_text("# old")
        cli(clean, "--init-empty")
        cli(clean, "--migrate-home")
        dest = clean / ".husk"
        assert (dest / "format.json").exists()
        assert not any((dest / name).exists() for name in ("home-snapshot", "data/note", "config.toml"))
        if previous:
            assert (source / "data/note").read_text() == "old"
