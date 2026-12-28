"""Run against a disposable HOME only. Optional ENOSPC requires a tiny scratch mount."""

import json
import os
import select
import signal
import socket
import subprocess
import sys
import tempfile
from contextlib import contextmanager
from pathlib import Path

from disk_fixture import disposable_mount, full_disk
from history_fixture import seed_interrupted_edits

core = Path(sys.argv[1]).resolve()
mount = disposable_mount(sys.argv[2]) if len(sys.argv) > 2 else None


def line(value):
    return json.dumps(value, ensure_ascii=False).encode() + b"\n"


def request(client, op, **params):
    client.write(line(dict(op=op, **params)))
    client.flush()
    return json.loads(client.readline())


@contextmanager
def service(desktop_only=False):
    with subprocess.Popen(
        [core, "--managed"],
        env=env,
        cwd=home,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    ) as p:
        try:
            assert select.select([p.stdout], [], [], 12)[0]
            ready = p.stdout.readline()
            assert ready, p.stderr.read()
            ticket = json.loads(
                (data / "config/desktop.ticket").read_text()
            )
            assert ticket["pid"] == p.pid
            if desktop_only:
                yield None
                return
            with socket.socket(socket.AF_UNIX) as s:
                s.settimeout(10)
                s.connect(ticket["socket"])
                with s.makefile("rwb") as client:
                    client.write(
                        bytes(ticket["token"])
                        + line(
                            {
                                "version": 1,
                                "generation": ticket["generation"],
                                "workspace": str(workspace),
                            }
                        )
                    )
                    client.flush()
                    assert json.loads(client.readline())["ok"]
                    yield client
        finally:
            if p.poll() is None:
                p.send_signal(signal.SIGTERM)
                try:
                    p.wait(timeout=12)
                except subprocess.TimeoutExpired:
                    p.kill()
                    raise
        assert p.returncode == 0, p.stderr.read()


def refusal():
    p = subprocess.Popen(
        [core, "--managed"],
        env=env,
        cwd=home,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    try:
        assert select.select([p.stdout], [], [], 8)[0]
        assert not p.stdout.readline(), "unexpected ready"
        assert p.wait(timeout=5) != 0
        assert not list(data.glob("config/*.ticket"))
        return p.stderr.read().decode()
    finally:
        if p.poll() is None:
            p.kill()
            p.wait()


@contextmanager
def window_connection():
    ticket = json.loads((data / "config/desktop.ticket").read_text())
    with socket.socket(socket.AF_UNIX) as s:
        s.settimeout(10)
        s.connect(ticket["socket"])
        with s.makefile("rwb") as client:
            client.write(bytes(ticket["token"]) + line(
                dict(version=1, generation=ticket["generation"], window=True)
            ))
            client.flush()
            assert json.loads(client.readline())["ok"]
            yield client


def desktop_join(expected_partition=None, **opts):
    with window_connection() as client:
        response = request(client, "join", **opts)
        if expected_partition is not None:
            with window_connection() as rpc:
                overview = request(rpc, "call", window=response["result"]["window"],
                                   request={"op": "memory_overview"})["result"]
                assert overview["page_workspace"] == expected_partition
        return response


def seed_office_memory(office):
    # Seed the original partition in a separate disposable home. Its journal
    # key is the same xxh3 digest as the original memory partition id.
    global home, data, env, workspace
    saved = home, data, env, workspace
    try:
        with tempfile.TemporaryDirectory() as temp:
            home = Path(temp).resolve()
            data = home / ".husk"
            env = dict(env, HOME=str(home), CFFIXED_USER_HOME=str(home),
                       XDG_DATA_HOME=str(home / "data"), XDG_CONFIG_HOME=str(home / "config"))
            workspace = office
            with service() as client:
                assert "result" in request(client, "create")
            row, = (data / "data/conversations").glob("????????????????/workspace.json")
            (office.parent / "memory.db").write_bytes((data / "data/memory.db").read_bytes())
            return str(int(row.parent.name, 16))
    finally:
        home, data, env, workspace = saved


if not mount:
    for fixture in ("office", "skills/editor/SKILL.md", "settings.toml", "config.json",
                    "AGENTS.md", "sessions/sample/prefs.json"):
        with tempfile.TemporaryDirectory() as temp:
            home = Path(temp).resolve()
            env = dict(os.environ, HOME=str(home), CFFIXED_USER_HOME=str(home),
                       XDG_DATA_HOME=str(home / "data"), XDG_CONFIG_HOME=str(home / "config"))
            env.pop("AGENT_SESSION_DB", None)
            workspace = home / "workspace"
            workspace.mkdir()
            data = home / ".husk"
            legacy_data = home / ("Library/Application Support" if sys.platform == "darwin" else "data")
            profile = data
            # All managed builds accept every historical product namespace.
            previous = {"office": "husk-dev", "config.json": "agent-rs"}
            old = legacy_data / previous.get(fixture, "husk")
            cfg = (legacy_data if sys.platform == "darwin" else home / "config") / old.name
            if fixture == "office":
                office = old / "office"
                office.mkdir(parents=True)
                (office / "example.txt").write_text("work")
                partition = seed_office_memory(office)
                # The named namespace survives profile moves. Repair its root
                # in place without reusing any previously allocated number.
                record = old / "conversations/office/workspace.json"
                record.parent.mkdir(parents=True)
                record.write_text(json.dumps(dict(root=str(office), next_id=50)))
                recent = old / "conversations/globals/recent_workspaces.json"
                recent.parent.mkdir(parents=True)
                recent.write_text(json.dumps([
                    dict(path=str(home / "missing"), name="Missing", last_opened=5),
                    dict(path=str(office), name="Office", last_opened=4),
                    dict(path=str(old), name="Legacy", last_opened=3),
                    dict(path=str(workspace), name="Project", last_opened=1),
                ]))
            else:
                part = "data" if fixture.startswith("sessions/") else (
                    "native" if fixture == "settings.toml" else "config")
                item = (old if part == "data" else cfg) / fixture
                item.parent.mkdir(parents=True)
                item.write_text("# user" if fixture.endswith(".toml") else "{}")
            assert "--migrate-legacy" in refusal(), fixture
            subprocess.run([core, "--migrate-legacy"], env=env, cwd=home, check=True, timeout=30)
            if fixture == "office":
                current = profile / "data" / record.relative_to(old)
                moved = str(profile / "data/office")
                last_allocated = 50
                for launch in range(2):
                    if launch:
                        # Simulate an old named row restored beside the
                        # separate project journal created on first launch.
                        row = json.loads(current.read_text())
                        row["root"] = str(office)
                        current.write_text(json.dumps(row))
                    with service(desktop_only=True):
                        row = json.loads(current.read_text())
                        assert row["root"] == moved, row
                        assert row["next_id"] >= last_allocated, row
                        if launch:
                            # Reopening the former folder was the last action.
                            # Restart must not silently rewrite it to Office.
                            assert desktop_join()["result"]["selection"]["root"] == str(office)
                        opts = {"root": moved} if launch else {}
                        result = desktop_join(expected_partition=partition, **opts)
                        assert result["result"]["selection"]["root"] == moved, result
                        last_allocated = result["result"]["selection"]["active"]
                        assert last_allocated > 50
                        for directory in (old, office):
                            project = desktop_join(root=str(directory))
                            assert "result" in project, (directory, project)
                            assert project["result"]["selection"]["root"] == str(directory), project
                assert (profile / "data/office/example.txt").read_text() == "work"
                assert json.loads(record.read_text()) == dict(root=str(office), next_id=50)
                assert str(office) in recent.read_text()
            elif fixture == "config.json":
                shared = data / fixture
                assert shared.read_bytes() == item.read_bytes()
                with service() as client:
                    assert request(client, "info")["result"]["config"] == str(shared)
                assert not (data / "config.toml").exists()
            else:
                assert (profile / part / fixture).read_text() == item.read_text()


with tempfile.TemporaryDirectory(dir=mount) as temp:
    home = Path(temp).resolve()
    env = dict(
        os.environ,
        HOME=str(home),
        CFFIXED_USER_HOME=str(home),
        XDG_DATA_HOME=str(home / "data"),
        XDG_CONFIG_HOME=str(home / "config"),
    )
    env.pop("AGENT_SESSION_DB", None)
    workspace = home / "workspace"
    workspace.mkdir()
    data = home / ".husk"
    with service() as client:
        db = data / "data/memory.db"
        assert "result" in request(client, "remember", text="Prefer tea")
        sid = request(client, "create")["result"]["id"]
        assert "result" in request(client, "edit", action="rename", value="preserve")
        busy = subprocess.run(
            [core, "--snapshot-legacy", db.parent, home / "busy"],
            env=env,
            check=False,
            capture_output=True,
            timeout=8,
        )
        assert busy.returncode and not (home / "busy").exists(), busy.stderr
        for entries in [["a"] * 65, ["界" * 10241], ['"' * 16000]]:
            failure = request(client, "queue", expected=[], items=entries, revision=0)
            assert "队列已满" in failure.get("error", "")
            after = request(client, "inspect", id=sid)["result"]
            assert not after["queue"] and after["queue_revision"] == 0
        if mount:
            with full_disk(mount):
                reply = request(
                    client, "queue", expected=[], items=["x" * 20000], revision=0
                )
                assert "os error 28" in reply.get("error", ""), reply.keys()
                print("Full disk:", reply["error"][:160])
                # A failed durable admission must not hand the prompt to an
                # actor or reserve a receipt, even after a partial journal write.
                for op in ("prompt", "enqueue"):
                    failure = request(client, op, request_id=f"full-{op}", text="x" * 20000)
                    assert "os error 28" in failure.get("error", ""), (op, failure.keys())
            state = request(client, "inspect", id=sid)["result"]
            assert not state["queue"] and state["queue_revision"] == 0
            assert not state["status"]["running"] and not state["history"]
            for op in ("prompt", "enqueue"):
                failure = request(client, "receipt", id=sid, request_id=f"full-{op}")
                assert failure.get("error") == "Unknown request", failure.keys()
            # Reclaim any uncommitted suffix and sync a real write to the same session.
            assert "result" in request(client, "edit", action="rename", value="preserved-after-enospc")
    # Exercise the legacy copy-only route without reading a real profile.
    snapshot = home / "legacy-copy"
    subprocess.run(
        [core, "--snapshot-legacy", db.parent, snapshot],
        env=env,
        check=True,
        timeout=10,
    )
    assert (snapshot / "memory.db").read_bytes() == db.read_bytes()
    assert list((snapshot / "conversations").rglob("*.jsonl"))
    header=db.parent.parent/"format.json"
    version=header.read_bytes()
    header.write_text('{"format":999}')
    assert "format" in refusal().lower()
    assert header.read_text()=='{"format":999}'
    header.write_bytes(version)
    alias=home / "redirected-format"
    os.link(header,alias)
    assert "link" in refusal().lower()
    alias.unlink()
    original = db.read_bytes()
    assert original[:4] == b"redb"
    for label, version in [("new", 255), ("old", 2), ("corrupt", 0)]:
        damaged = bytearray(original)
        if version:
            damaged[64] = damaged[192] = version
        else:
            damaged[:4] = b"oops"
        db.write_bytes(damaged)
        error = refusal()
        print(label, error.strip())
        assert {"new": "过新", "old": "升级", "corrupt": "损坏"}[label] in error
        assert db.read_bytes() == damaged
    db.write_bytes(original)
    db.chmod(0o400)
    try:
        assert "权限" in refusal()
    finally:
        db.chmod(0o600)
    with service() as client:
        assert "tea" in str(request(client, "memory"))
        assert "preserve" in str(request(client, "list"))
        state = request(client, "inspect", id=sid)["result"]
        assert state["queue"] == []
        if mount:
            assert "preserved-after-enospc" in str(request(client, "list"))
            assert not state["history"] and not state["interrupted_requests"]
            for op in ("prompt", "enqueue"):
                failure = request(client, "receipt", id=sid, request_id=f"full-{op}")
                assert failure.get("error") == "Unknown request", failure.keys()
            print("Full disk rejected both admissions and recovered without phantom receipts")
    print("Recovered original memory and session")

    # Simulate an upgrade from a previous installation on the same workspace.
    if not mount:
        import shutil
        profile = db.parent.parent
        legacy_data = home / ("Library/Application Support" if sys.platform == "darwin" else "data")
        legacy = legacy_data / "husk"
        old_config = (legacy_data if sys.platform == "darwin" else home / "config") / legacy.name
        shutil.copytree(db.parent,legacy)
        old_config.mkdir(parents=True,exist_ok=True)
        (old_config / "config.toml").write_text("# preserved user config")
        (old_config / "browser.json").write_text("{}")
        (old_config / "editor.ticket").write_text("obsolete")
        (legacy / "device-observations" / "husk-observation-unused.png").write_text("stale")
        old_bytes=(legacy/"memory.db").read_bytes()
        # Backups must preserve the private directories used for workspace
        # grants. Re-opening them with the normal umask must remain safe.
        grant = profile / "config/connector-grants"
        grant.mkdir(mode=0o700)
        (grant / "empty.json").write_text("{}")
        snapshot_v2 = home / "backup-v2"
        subprocess.run([core, "--backup", snapshot_v2], env=env, check=True)
        profile.rename(home / "prior-reference")
        subprocess.run([core, "--restore", snapshot_v2], env=env, check=True)
        assert (grant / "empty.json").read_text() == "{}"
        for directory in [grant, snapshot_v2 / "config/connector-grants"]:
            assert directory.stat().st_mode & 0o077 == 0, directory
        with service() as client:
            assert "preserve" in str(request(client,"list"))
        profile.rename(home / "restored-v2")
        assert "--migrate-legacy" in refusal()
        assert not (profile/"data").exists()
        # Simulate a crash between creating the legacy snapshot and beginning
        # the restore. Changes in the legacy tree require a new snapshot.
        saved = profile / "legacy-snapshot"
        subprocess.run([core, "--snapshot-legacy", legacy, old_config, saved], env=env, check=True)
        (old_config / "config.toml").write_text("# edited after snapshot")
        changed = subprocess.run([core, "--migrate-legacy"], env=env, capture_output=True)
        assert changed.returncode and b"changed" in changed.stderr, changed
        assert not (profile / "data").exists()
        assert (old_config / "config.toml").read_text() == "# edited after snapshot"
        # Preserve the previous backup in a different location, then import.
        saved.rename(home / "outdated-snapshot")
        (old_config / "config.toml").write_text("# preserved user config")
        subprocess.run([core,"--migrate-legacy"],cwd=home,env=env,timeout=30,check=True)
        assert (saved/"snapshot.json").is_file()
        assert (profile/"native/browser.json").read_text()=="{}"
        assert (data / "config.toml").read_text() == "# preserved user config"
        assert (old_config / "config.toml").read_text() == "# preserved user config"
        assert not (profile/"config/editor.ticket").exists()
        assert not (saved/"data/device-observations").exists()
        assert (legacy/"memory.db").read_bytes()==old_bytes
        assert subprocess.run([core,"--migrate-legacy"],cwd=home,env=env,capture_output=True).returncode!=0
        with service() as client:
            assert "tea" in str(request(client,"memory"))
            assert "preserve" in str(request(client,"list"))
        assert (legacy/"memory.db").read_bytes()==old_bytes
        # The imported profile is offline. Compare a cold index rebuild and a
        # second startup with the cache against the same independent model.
        source, = (profile / "data/conversations").rglob(f"{sid}.jsonl")
        expected = seed_interrupted_edits(source)
        for phase in ("cold", "cached"):
            for session, (_, _, committed) in expected.items():
                cache = source.with_name(f"{session}.index.json")
                if phase == "cold":
                    assert not cache.exists()
                else:
                    index = json.loads(cache.read_bytes())
                    assert index["bytes"] == committed and index["history_generation"] == 13
            with service() as client:
                titles = {r["id"]: r["title"] for r in request(client, "list")["result"]}
                for session, (title, history, _) in expected.items():
                    assert titles.get(session) == title, (phase, session)
                    view = request(client, "inspect", id=session)["result"]
                    assert [m["content"] for m in view["history"]] == history, (phase, session)
                    for turn in (1, 7, 13):
                        row = request(client, "receipt", id=session, request_id=f"key-{turn}")["result"]
                        assert row["state"] == "completed" and row["turn"] == f"{session:016x}{turn:016x}"
            print(f"Verified {len(expected)} torn journals and {3 * len(expected)} receipts ({phase})")
        profile.rename(home/"verified-import")
        # A fresh installation may already have a manually supplied model file.
        profile.mkdir(mode=0o700)
        (profile / "config.toml").write_text("# preexisting model file")
        (profile / "config.toml").chmod(0o600)
        subprocess.run([core,"--init-empty"],env=env,check=True)
        assert (data / "config.toml").read_text() == "# preexisting model file"
        with service() as client:
            assert "tea" not in str(request(client,"memory"))
            assert "preserve" not in str(request(client,"list"))
        print("Private restore, snapshot drift, explicit legacy migration, re-entry protection and fresh start OK")
