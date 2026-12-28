"""Supervise a private development core and its optional Tauri windows."""
import argparse
import json
import os
from pathlib import Path
import select
import signal
import subprocess
import tempfile
import time


def main(home):
    parser = argparse.ArgumentParser()
    parser.add_argument("--profile", type=Path, help="Existing private husk-core-* temp directory")
    parser.add_argument("--windows", type=int, choices=(0, 1, 2), default=1)
    parser.add_argument("--editor-mcp", action="store_true", help="Load explicit config/editor-mcp.json grants")
    options = parser.parse_args()
    binaries = Path(__file__).resolve().parents[1] / "target/debug"
    profile = options.profile or Path(tempfile.mkdtemp(prefix="husk-core-"))
    # A pilot has its own config/ beside the test workspace. Keep both
    # children away from the managed user's ~/.husk, including native settings.
    env = dict(os.environ, HOME=str(home), CFFIXED_USER_HOME=str(home),
               XDG_CONFIG_HOME=str(home / "config"), XDG_DATA_HOME=str(home / "data"))
    env.pop("AGENT_SESSION_DB", None)
    key = os.urandom(32)
    args = [binaries / "husk-core", profile]
    if options.editor_mcp:
        args.append("--editor-mcp")
    core = subprocess.Popen(args, env=env,
                            stdin=subprocess.PIPE, stdout=subprocess.PIPE, start_new_session=True)
    windows = []
    try:
        core.stdin.write(key)
        core.stdin.close()
        if not select.select([core.stdout], [], [], 30)[0]:
            raise TimeoutError("Core startup timed out")
        ready = core.stdout.readline()
        if not ready:
            raise RuntimeError("Core did not start")
        ticket = dict(json.loads(ready), token=list(key), role="desktop")
        print("Workspace:", (profile / "workspace").resolve())
        config = profile / "config/config.toml"
        if not config.exists() and config.with_suffix(".json").exists():
            config = config.with_suffix(".json")
        print("Isolated pilot model configuration:", config.absolute())
        print("ACP command:", binaries / "husk-acp")
        print("ACP arguments:", json.dumps(["--core-ticket", str((profile / "config/editor.ticket").resolve())]), flush=True)
        for _ in range(options.windows):
            window = subprocess.Popen([binaries / "husk", "--core-pilot"], env=env,
                                      stdin=subprocess.PIPE, start_new_session=True)
            windows.append(window)
            window.stdin.write(json.dumps(ticket).encode())
            window.stdin.close()
        if not windows:
            print("Press Ctrl+C after disconnecting editors.", flush=True)
        while core.poll() is None:
            if windows and all(w.poll() is not None for w in windows):
                if any(w.returncode for w in windows):
                    raise RuntimeError("A pilot window exited with an error")
                return
            time.sleep(.25)
        raise RuntimeError("Core exited before the launcher")
    except KeyboardInterrupt:
        pass
    finally:
        # SIGINT asks the core to check for outstanding work; never kill a busy owner.
        if core.poll() is None:
            core.send_signal(signal.SIGINT)
            try:
                core.wait(timeout=2)
            except subprocess.TimeoutExpired:
                print("Waiting for clients and pending work to finish.", flush=True)
                core.wait()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="husk-pilot-home-") as home:
        main(Path(home).resolve())
