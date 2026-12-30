"""Opt-in macOS Screen Recording tests against a disposable background window.

By default the fixture calls its own button handler. Add --input to also test
real Husk app-scoped clicks and scrolling with an existing Accessibility grant.
Use --render-loading for offscreen AppKit frames without Screen Recording.
"""

import argparse
import json
import os
from pathlib import Path
import platform
import plistlib
import subprocess
import sys
import tempfile
import time


ROOT = Path(__file__).resolve().parents[1]
APP = "HuskTileFixture"
DELAY_MS = 1000
CASES = ("same", "panel", "animation", "transient", "dim")
OBSERVER = "appkit::observe::tests::live_delayed_surface"
LOADING = "appkit::observe::tests::live_tab_loading"
RENDERED = "appkit::observe::output::tests::rendered_tab_loading"
BACKGROUND = "appkit::background::tests::live_background_target"
POPUP = "ui::native::targeting_tests::session_88_live_popup_returns_a_fresh_image"
ATTACHMENT = "panel_png_reaches_computer_result"
VISUAL = "window_image_needs_no_tree"
UPDATE = "request_refresh_uses_the_parked_window"
SCROLL = "visual_scroll_in_a_background_window"
SCROLL_SERIES = "ui::native::targeting_tests::session_89_continuous_scroll_feedback"
INPUT = "delayed_panel_after_one_click"
BENCHMARK = "visual_feedback_metrics"
TRANSFER = "device::transfer::measure_observation_transfer"
SCREEN_BENCHMARK = "appkit::observe::benchmark::visual_feedback_metrics"


def observer_source():
    # Resolve Husk's actual dependency, including path patches and a cached
    # Cargo git checkout on machines without a sibling korei-ext workspace.
    version = subprocess.check_output(["rustc", "-vV"], cwd=ROOT, text=True)
    host = next(line.removeprefix("host: ") for line in version.splitlines()
                if line.startswith("host: "))
    metadata = json.loads(subprocess.check_output(
        ["nice", "-n", "10", "cargo", "metadata", "--offline", "--locked",
         "--format-version=1", "--filter-platform", host], cwd=ROOT, text=True,
    ))
    packages = {package["id"]: package for package in metadata["packages"]}
    manifests = {
        Path(packages[dep]["manifest_path"])
        for node in metadata["resolve"]["nodes"]
        if packages[node["id"]]["name"] == "husk-device"
        for dep in node["dependencies"]
        if packages[dep]["name"] == "agent-computer"
    }
    if len(manifests) != 1:
        raise RuntimeError(f"Expected one agent-computer dependency, got {manifests}")
    return manifests.pop().resolve(strict=True).parent


def build(cwd, package, target, *args):
    output = subprocess.check_output(
        ["nice", "-n", "10", "cargo", "test", "--locked", "--offline", "--jobs=4",
         "-p", package, *args, "--no-run", "--message-format=json-render-diagnostics"],
        cwd=cwd, text=True,
    )
    matches = []
    for line in output.splitlines():
        event = json.loads(line)
        if (event["reason"] == "compiler-artifact" and event["profile"]["test"]
                and event["target"]["name"] == target and event["executable"]):
            matches.append(Path(event["executable"]).resolve(strict=True))
    if len(matches) != 1:
        raise RuntimeError(f"Expected one test executable for {target}, got {matches}")
    return matches[0]


def build_fixture(root, *, observer_only=False):
    app = root / f"{APP}.app"
    contents = app / "Contents"
    exe = contents / "MacOS" / APP
    exe.parent.mkdir(parents=True)
    (contents / "Info.plist").write_bytes(plistlib.dumps({
        "CFBundleExecutable": APP, "CFBundleName": APP, "CFBundlePackageType": "APPL",
        "CFBundleIdentifier": "dev.husk.WindowObserverFixture", "NSHighResolutionCapable": True,
        # A passive fixture should never enter the user's app switcher.
        # Looking up a target by name requires a regular application.
        "LSUIElement": observer_only,
    }))
    subprocess.run(
        ["clang", "-fobjc-arc", "-O2", "-framework", "Cocoa", "-framework", "QuartzCore",
         ROOT / "scripts/fixtures/window-observer.m", "-o", exe],
        check=True,
    )
    return app


def render_loading(root, observer):
    # No LaunchServices, OS input or screen capture. The same button handler
    # draws into a hidden NSWindow while Rust drives the observation clock.
    fixture = build_fixture(root, observer_only=True) / "Contents" / "MacOS" / APP
    env = {
        "HOME": str(root), "CFFIXED_USER_HOME": str(root), "TMPDIR": str(root) + "/",
        "PATH": "/usr/bin:/bin:/usr/sbin:/sbin", "RUST_TEST_THREADS": "1",
        "HUSK_TEST_RENDER_DIR": str(root),
    }
    subprocess.run([fixture, "--render-loading", root], cwd=root, env=env,
                   timeout=15, check=True)
    result = subprocess.run(
        ["nice", "-n", "10", observer, "--ignored", "--nocapture", "--exact", RENDERED],
        cwd=root, env=env, timeout=30, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
    )
    print(result.stdout, end="", flush=True)
    result.check_returncode()
    if "test result: ok. 1 passed;" not in result.stdout:
        raise RuntimeError(f"Test did not run: {RENDERED}")


def measure_transfer(transfer, command, work, env):
    # An anonymous pipe goes directly from the isolated observer to the
    # normal Husk chunk encoder and Core's private temporary image cache.
    with subprocess.Popen(
        ["nice", "-n", "10", transfer, "--ignored", "--nocapture", "--exact",
         TRANSFER], cwd=work, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT, text=True,
    ) as receiver:
        fd = receiver.stdin.fileno()
        try:
            result = subprocess.run(command, cwd=work, env={**env, "HUSK_TEST_PNG_FD": str(fd)},
                                    pass_fds=(fd,), timeout=90, text=True,
                                    stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        finally:
            receiver.stdin.close()
        receiver.wait(timeout=15)
        report = receiver.stdout.read()
        print(report, end="", flush=True)
        if not result.returncode and (receiver.returncode or "test result: ok. 1 passed;" not in report):
            raise RuntimeError("Failed to measure the transferred PNGs")
        return result


def exercise(app, binary, test, case, *, transfer=None, label="current", loading_delay=750,
             indicator_delay=120):
    if test in (SCREEN_BENCHMARK, BENCHMARK) and transfer is None:
        transfer = build(ROOT, "husk-host", "husk_host", "--lib", "--release")
    if test == LOADING:
        label = f"{label}-{loading_delay}ms"
    work = app.parent / f"{label}-{test}-{case}"
    work.mkdir()
    ready, log, lease = (work / name for name in ("ready", "log", "lease"))
    for path in (ready, log, lease):
        path.touch()
    duration = 85 if case in ("transient", "popup") else 0
    delay = 30 if case == "popup" or test == SCROLL_SERIES else DELAY_MS
    if test == LOADING:
        delay = loading_delay
    if case == "scroll_indicator":
        delay = indicator_delay
    print(f"Running {test} / {case} ({delay}ms)", flush=True)
    # LaunchServices background launch avoids activating the test application.
    child = subprocess.Popen([
        "/usr/bin/open", "-g", "-n", "-W", "--stdout", ready, "--stderr", log, app,
        "--args", "loading" if test == LOADING else case, str(delay), str(duration), work, str(os.getpid()),
        "input" if test in (INPUT, SCROLL, BENCHMARK) else "internal",
    ])
    try:
        deadline = time.monotonic() + 8
        while not ready.read_text().endswith("\n"):
            if child.poll() is not None or time.monotonic() > deadline:
                raise RuntimeError("Background fixture did not start")
            time.sleep(0.02)
        pid, parent, panel, x, y, active = ready.read_text().split()
        if (active != "0" or min(int(pid), int(parent), int(panel)) <= 0
                or (parent != panel) != (case in ("panel", "popup"))):
            raise RuntimeError(f"Unexpected fixture state: {ready.read_text()}")
        env = {
            "HOME": str(work), "CFFIXED_USER_HOME": str(work), "TMPDIR": str(work) + "/",
            "PATH": "/usr/bin:/bin:/usr/sbin:/sbin", "RUST_TEST_THREADS": "1",
            "HUSK_TEST_PANEL_APP": APP, "HUSK_TEST_PID": pid,
            "HUSK_TEST_PARENT_ID": parent, "HUSK_TEST_PANEL_ID": panel,
            "HUSK_TEST_DELAY_MS": str(delay), "HUSK_TEST_DURATION_MS": str(duration),
            "HUSK_TEST_CLICK_X": x, "HUSK_TEST_CLICK_Y": y,
        }
        if test in (OBSERVER, LOADING, UPDATE, SCREEN_BENCHMARK, POPUP, SCROLL_SERIES):
            env["HUSK_TEST_TRIGGER"] = str(work / "trigger")
            if test == LOADING:
                env["HUSK_TEST_OBSERVE"] = case
            if case == "idle":
                env["HUSK_TEST_IDLE"] = "1"
                if int(platform.mac_ver()[0].split(".")[0]) >= 14:
                    env["HUSK_TEST_IDLE_PROBE"] = "1"
            if case == "dynamic":
                env["HUSK_TEST_DYNAMIC"] = "1"
        if case == "scroll_indicator":
            env["HUSK_TEST_SCROLL_INDICATOR"] = "1"
        if test == ATTACHMENT:
            # The fixture opens its own panel. Check that Husk attaches the
            # right image both for a reported success and an interrupted step.
            (work / "trigger").touch()
            while "presented" not in log.read_text().splitlines():
                if child.poll() is not None or time.monotonic() > deadline:
                    raise RuntimeError("The test panel did not appear")
                time.sleep(0.02)
        command = ["nice", "-n", "10", binary, "--ignored", "--nocapture", "--exact", test]
        if test in (SCREEN_BENCHMARK, BENCHMARK):
            env["HUSK_TEST_PNG_COUNT"] = "21" if test == BENCHMARK else "20"
            result = measure_transfer(transfer, command, work, env)
        else:
            result = subprocess.run(command, cwd=work, env=env, timeout=30, text=True,
                                    stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        print(result.stdout, end="", flush=True)
        result.check_returncode()
        if "test result: ok. 1 passed;" not in result.stdout:
            raise RuntimeError(f"Test did not run: {test}")
    finally:
        lease.unlink(missing_ok=True)
        try:
            child.wait(timeout=3)
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait()
            raise RuntimeError("Fixture did not exit") from None
        events = log.read_text()
        print(events, end="", file=sys.stderr)
    expected = 0 if test in (BACKGROUND, VISUAL, SCROLL) else (20 if case == "benchmark" else 1)
    if test == SCROLL_SERIES:
        expected = 3
        if case == "scroll_indicator":
            sequence = ["pressed", "indicator", "presented"]
            if [line for line in events.splitlines() if line in sequence] != sequence * expected:
                raise RuntimeError("Expected three status changes followed by three viewport updates")
    if test in (LOADING, UPDATE):
        sequence = ["pressed", "loading", "presented"]
        expected_events = sequence[:2] if case in ("pending", "cancel") else sequence
        if [line for line in events.splitlines() if line in sequence] != expected_events:
            raise RuntimeError(f"Expected tab events: {expected_events}")
    if child.returncode or "activated" in events or events.splitlines().count("pressed") != expected:
        raise RuntimeError(f"Expected {expected} presses without foreground activation")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input", action="store_true", help="Also click and scroll in the fixture")
    parser.add_argument("--benchmark", action="store_true",
                        help="Measure 20 background search updates. Add --input for full Husk clicks.")
    parser.add_argument("--baseline", type=Path,
                        help="Compatible pre-change korei-ext tree for the passive benchmark.")
    parser.add_argument("--debug", action="store_true",
                        help="Build benchmark observers and the transfer receiver in debug mode.")
    loading = parser.add_mutually_exclusive_group()
    loading.add_argument("--loading-only", action="store_true",
                         help="Check the live loading tab's first returned PNG without OS input.")
    loading.add_argument("--render-loading", action="store_true",
                         help="Use offscreen AppKit views without window capture or OS input.")
    parser.add_argument("--observer-source", type=Path,
                        help="Use a local korei-ext checkout for a loading test.")
    args = parser.parse_args()
    if (args.loading_only or args.render_loading) and (args.input or args.benchmark):
        parser.error("Loading tests are standalone passive checks")
    if args.observer_source and not (args.loading_only or args.render_loading):
        parser.error("--observer-source requires --loading-only or --render-loading")
    if args.baseline and (not args.benchmark or args.input):
        parser.error("--baseline requires --benchmark without --input")
    if args.debug and not args.benchmark:
        parser.error("--debug is for --benchmark only")
    if sys.platform != "darwin":
        sys.exit("Run on macOS with a graphical login session.")
    if args.benchmark:
        profile = [] if args.debug else ["--release"]
        transfer = build(ROOT, "husk-host", "husk_host", "--lib", *profile)
        runs = []
        if args.input:
            test = BENCHMARK
            runs.append(("current", build(ROOT, "husk-device", "panel_observation", "--test",
                                          "panel_observation", "--features", "observation-metrics",
                                          *profile)))
        else:
            test = SCREEN_BENCHMARK
            trees = [("current", observer_source())]
            if args.baseline:
                trees.insert(0, ("baseline", args.baseline.resolve(strict=True)))
            for label, tree in trees:
                binary = build(tree, "agent-computer", "agent_computer", "--lib",
                               "--features", "metrics", *profile)
                if any(binary == other for _, other in runs):
                    sys.exit("Baseline and current compiled to the same executable.")
                runs.append((label, binary))
        with tempfile.TemporaryDirectory(prefix="husk-visual-") as temp:
            fixture = build_fixture(Path(temp).resolve(), observer_only=not args.input)
            for label, binary in runs:
                print(f"{label} profile={'debug' if args.debug else 'release'}", flush=True)
                exercise(fixture, binary, test, "benchmark", transfer=transfer, label=label)
        sys.exit(0)
    observer = build(args.observer_source or observer_source(), "agent-computer", "agent_computer", "--lib")
    if args.render_loading:
        with tempfile.TemporaryDirectory(prefix="husk-render-") as temp:
            render_loading(Path(temp).resolve(), observer)
        sys.exit(0)
    if args.loading_only:
        with tempfile.TemporaryDirectory(prefix="husk-loading-") as temp:
            fixture = build_fixture(Path(temp).resolve(), observer_only=True)
            for delay in (750, 2100, 3000):
                for mode in ("screenshot", "auto"):
                    exercise(fixture, observer, LOADING, mode, loading_delay=delay)
            exercise(fixture, observer, LOADING, "batch", loading_delay=3000)
            for mode in ("late", "late_delta"):
                exercise(fixture, observer, LOADING, mode, loading_delay=4700)
            for mode in ("pending", "cancel"):
                exercise(fixture, observer, LOADING, mode, loading_delay=30_000)
        sys.exit(0)
    device = build(ROOT, "husk-device", "panel_observation", "--test", "panel_observation",
                   "--features", "observation-metrics")
    tests = [(BACKGROUND, observer, ("same",)), (OBSERVER, observer, (*CASES, "scroll", "dynamic", "idle")),
             (LOADING, observer, ("screenshot", "auto")),
             (POPUP, observer, ("popup",)), (SCROLL_SERIES, observer, ("scroll_series", "scroll_indicator")),
             (VISUAL, device, ("same",)), (UPDATE, device, ("loading",)), (ATTACHMENT, device, ("panel",))]
    if args.input:
        tests.append((SCROLL, device, ("scroll",)))
        tests.append((INPUT, device, CASES))
    with tempfile.TemporaryDirectory(prefix="husk-window-observer-") as temp:
        root = Path(temp).resolve()
        passive = build_fixture(root / "observer", observer_only=True)
        regular = build_fixture(root / "app")
        for name, harness, cases in tests:
            fixture = passive if name in (BACKGROUND, OBSERVER, LOADING) else regular
            for mode in cases:
                exercise(fixture, harness, name, mode)
