"""Opt-in macOS GUI tests with loopback fixtures and disposable test windows."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[1]
CASES = {
    "macos_menu": (
        {"HUSK_TEST_MACOS_MENU": "1"},
        "AppKit menu bar and Dock each delivered one new session action to main",
    ),
    "native_browser": (
        {"HUSK_TEST_NATIVE_BROWSER": "1"},
        "Tauri native shared-tab and managed browser regression passed",
    ),
    "native_desktop": (
        {"HUSK_TEST_NATIVE_DESKTOP": "1", "HUSK_TEST_MANAGED_WAIT": "1"},
        "Managed wait stopped and later device calls rejected",
    ),
}


def build():
    command = ["nice", "-n", "10", "cargo", "test", "--locked", "-p", "husk-desktop"]
    for name in CASES:
        command.extend(["--test", name])
    command.extend(["--no-run", "--message-format=json-render-diagnostics"])
    # Embed the real cursor overlay so the WebView can acknowledge moves
    # without a running Vite server or a prebuilt frontend.
    config = {"build": {"devUrl": None, "frontendDist": "./frontend/public"}}
    return artifacts(command, "test", CASES, env={**os.environ, "TAURI_CONFIG": json.dumps(config)})


def artifacts(command, kind, names, *, env=None):
    # Test harnesses and ordinary binaries can live in unrelated Cargo directories.
    output = subprocess.check_output(command, cwd=ROOT, text=True, env=env)
    binaries = {}
    for line in output.splitlines():
        event = json.loads(line)
        if event.get("reason") != "compiler-artifact" or not event.get("executable"):
            continue
        target = event["target"]
        name = target["name"]
        if kind in target["kind"] and name in names:
            if name in binaries:
                raise RuntimeError(f"Ambiguous Cargo artifact for {name}")
            binaries[name] = Path(event["executable"]).resolve(strict=True)
    if binaries.keys() != set(names):
        raise RuntimeError(f"Missing Cargo binaries: {set(names) - binaries.keys()}")
    return binaries


def exercise(binary, flags, marker):
    # These harnesses do not use libtest. They can exit successfully without
    # running if a flag is omitted. Require the last assertion's marker.
    with tempfile.TemporaryDirectory(prefix="husk-native-") as temp:
        home = str(Path(temp).resolve())
        # No fixture may persist model choices into the user's configuration.
        shared = Path(home) / ".husk/config.toml"
        shared.parent.mkdir(mode=0o700)
        shared.write_text("# native device fixture\n")
        shared.chmod(0o600)
        original = shared.read_bytes()
        env = {
            "HOME": home,
            "CFFIXED_USER_HOME": home,
            "TMPDIR": home + "/",
            "PATH": "/usr/bin:/bin:/usr/sbin:/sbin",
            "RUST_TEST_THREADS": "1",
            **flags,
        }
        print(f"Running {binary.name}", flush=True)
        result = subprocess.run(
            ["nice", "-n", "10", binary],
            env=env,
            cwd=home,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            timeout=45,
        )
        print(result.stdout, end="", flush=True)
        result.check_returncode()
        if shared.read_bytes() != original:
            raise RuntimeError(f"{binary.name} changed shared model settings")
        if marker not in result.stdout.splitlines():
            raise RuntimeError(f"Missing success marker for {binary.name}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--native-click",
        action="store_true",
        help="Also run Husk screenshot and pointer delivery on the test window. "
             "Requires existing macOS Accessibility and Screen Recording grants.",
    )
    options = parser.parse_args()
    if sys.platform != "darwin":
        sys.exit("Run on macOS with a graphical login session.")
    executables = build()
    for case, (variables, success) in CASES.items():
        exercise(executables[case], variables, success)
    desktop = executables["native_desktop"]
    exercise(
        desktop,
        {"HUSK_TEST_NATIVE_DESKTOP": "1", "HUSK_TEST_MANAGED_WAIT": "1",
         "HUSK_TEST_CLICK_ORDER": "1"},
        "Chat stayed above external target throughout click without changing focus",
    )
    for mode in (["local", "native"] if options.native_click else ["local"]):
        exercise(
            desktop,
            {"HUSK_TEST_NATIVE_DESKTOP": "1", "HUSK_TEST_CLICK_FIXTURE": mode},
            f"Verified {mode} clicks on moving WKWebView target and stale rejection",
        )
    # The standalone stop test bypasses the Core device channel. Exercise
    # that channel with a real minimized Tauri window and no renderer timers.
    core = artifacts(
        ["nice", "-n", "10", "cargo", "build", "--locked", "-p", "husk-core",
         "--bin", "husk-core", "--message-format=json-render-diagnostics"],
        "bin", {"husk-core"},
    )["husk-core"]
    subprocess.run(["nice", "-n", "10", sys.executable, "-B", "apps/core/tests/windows_ui.py",
                    core, "--native-wait", desktop], cwd=ROOT, check=True)
