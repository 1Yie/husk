# macOS Tool process ownership after enabling fork

Date: 2026-11-13
Status: Research complete; enabling fork with the current owner fails the cleanup acceptance gate.

## Question and conclusion

Can a macOS Tool permit subprocesses while preserving the current execution owner's resource and cleanup guarantees, including preventing writes to a private execution view after owner completion?

**No with the current owner, or with only an original-process-group monitor and killpg.** A native controlled experiment reproduced both setsid and setpgid escapes under the committed default-deny Seatbelt profile with only its fork rule changed. Each root exited normally, killing its original group returned ESRCH, and its escaped child continued writing an explicitly granted marker. Direct PID termination recovered both children; kqueue NOTE_EXIT and subsequent signal-0 ESRCH confirmed termination.

This is evidence for a required owner/containment decision, not authorization to weaken cleanup guarantees or a production implementation.

## Primary sources and versions

All code references below identify committed korei-ext code at [abdf44650d8d1aa67a8fa6c7b5c9b564b46f6e6a](https://github.com/1Yie/korei-ext/commit/abdf44650d8d1aa67a8fa6c7b5c9b564b46f6e6a), `feat(sandbox): bind private snapshots to owned execution scopes`.

- [spawn.rs:169–285](https://github.com/1Yie/korei-ext/blob/abdf44650d8d1aa67a8fa6c7b5c9b564b46f6e6a/crates/agent-sandbox/src/spawn.rs#L169-L285): ExecutionOwner cleanup and supervision.
- [spawn.rs:290–404](https://github.com/1Yie/korei-ext/blob/abdf44650d8d1aa67a8fa6c7b5c9b564b46f6e6a/crates/agent-sandbox/src/spawn.rs#L290-L404): capability lifetime, owner completion, and cleanup failure.
- [spawn.rs:943–989](https://github.com/1Yie/korei-ext/blob/abdf44650d8d1aa67a8fa6c7b5c9b564b46f6e6a/crates/agent-sandbox/src/spawn.rs#L943-L989): grouped launch and platform resource setup.
- [spawn.rs:1242–1295](https://github.com/1Yie/korei-ext/blob/abdf44650d8d1aa67a8fa6c7b5c9b564b46f6e6a/crates/agent-sandbox/src/spawn.rs#L1242-L1295): exact macOS process limit and Seatbelt profile.
- [group_kill.rs:16–43](https://github.com/1Yie/korei-ext/blob/abdf44650d8d1aa67a8fa6c7b5c9b564b46f6e6a/crates/agent-sandbox/src/group_kill.rs#L16-L43): GroupGuard stores one PGID and sends SIGKILL to its negative value.
- Native system manuals read with `man 2 setsid`, `man 2 setpgid`, and `man 2 setrlimit`: setsid creates a new session and process group; setpgid can change the calling child's group; RLIMIT_NPROC counts a user ID's simultaneous processes, and RLIMIT_CPU is per process.

Native environment: Darwin 27.2.0, kernel `xnu-13432.41.4~25/RELEASE_ARM64_T8142`, arm64. Installed tools: `/usr/bin/sandbox-exec`, `/usr/bin/python3`, and `/usr/bin/clang`. No external network or additional installation was used.

## Source observations

### Process limit and profile

The macOS launch path accepts exactly `max_processes == 1`, with the explicit reason that Seatbelt has no per-task process-count quota. Its profile begins with default deny, allows process-exec, and explicitly denies process-fork. It does **not** contain an allow-process-wildcard rule. Merely deleting deny-process-fork leaves default deny; the tested functional change replaces it with allow-process-fork.

The complete invariant prefix is reproduced in the controller below: self-targeted signal, sysctl-read, file-read-metadata, random-device data reads, null-device reads/data writes, and a root-directory data-read grant for dyld. Executable/runtime reads and fixture-directory writes instantiate the profile's existing request grants. The probe has no network grant.

### Owner quiescence and cleanup

The macOS owner samples `resident_bytes(child.id())` on the direct child and checks `child.try_wait()`. The polling loop sleeps 10 ms. Cancellation calls `child.kill()`. Normal direct-child completion disarms GroupGuard and returns success. Cleanup waits for or kills that direct child and also disarms GroupGuard. The successful owner path then releases its scope and publishes completion.

Failed cleanup deliberately retains capabilities by parking the owner. That fail-closed error path protects only failures actually detected by the cleanup proof; a successfully exited root is currently accepted without accounting for escaped descendants.

GroupGuard tracks one PGID, not a descendant set. When armed and dropped it executes `kill(-pgid, SIGKILL)`. Successful macOS owner completion disarms it, so even the experimental explicit original-group kill is stronger than the current normal-exit path.

### Resource implications

The process-count guarantee currently comes from denying fork, not a descendant-count monitor. The inspected macOS launch path supplies no RLIMIT_NPROC or RLIMIT_AS bound; memory enforcement is sampled direct-child RSS. Allowing fork would permit work and memory outside that sampled PID, and adds no owner-wide process quota. A UID-wide RLIMIT_NPROC is not an owner-scoped quota.

A complete safe fork design must prove descendant lifetime, aggregate accounting and quiescence before releasing the private-view lease. The experiment proves continued writes to a controlled writable directory after root exit; it does not exercise an actual snapshot seal or the application's persistent-service lifecycle.

## Native experiment

### Exact differences and controls

The final baseline and fork-enabled profiles share every rule and grant except:

```diff
-(deny process-fork)
+(allow process-fork)
```

No allow-default or process wildcard was used. Runtime read-only grants are `/usr/lib`, `/System/Library`, and `/Library/Apple/System/Library`; the executable receives a literal read grant; one fresh case directory receives read/write subpath grants. The production profile accepts these through its existing executable, read-only, and Tool writable-root inputs.

Each case has at most one root and one descendant. The controller starts its root in a fresh session, which also establishes its own PGID; production only requests a fresh PGID. The child is consequently not a group leader before its escape call. Root waits until the controller has learned the child PID and registered a kqueue NOTE_EXIT observation. The child then acknowledges root exit, closes inherited output pipes, and appends one byte every 100 ms to its case marker.

Additional **probe-only** limits are an eight-second root/child alarm, RLIMIT_NOFILE 256, an eight-MiB stack, and RLIMIT_NPROC 4096. The controller disables core dumps. These extra controls are not production guarantees. An earlier probe-only RLIMIT_NPROC 2 prevented both baseline and fork candidate from forking with errno 35 (EAGAIN); raising that probe limit isolated the Seatbelt hypothesis from existing same-UID processes. The production path does not set either of these NPROC values.

The final cleanup explicitly kills the original group, directly kills every recorded descendant PID, waits for the root, and checks descendant NOTE_EXIT plus ESRCH. Closing stdin on failure causes the bounded child to exit; alarms also cap lifetime. The child PID is reported before the root can complete.

### Results

Final compile command: `/usr/bin/clang -Wall -Wextra -Werror -O0 probe.c -o probe`, exit 0.
Final controller command: `/usr/bin/python3 run.py`, exit 0.

| Case | Root PID / PGID / SID | Operation and child identity | Root exit / original killpg | Marker after root exit and killpg | Descendant cleanup |
| --- | --- | --- | --- | --- | --- |
| Baseline deny fork | 9084 / 9084 / 9084 | fork returned errno 1 (EPERM); no descendant | wait 0 | no descendant | root wait 0 and ESRCH |
| Allow fork, setsid | 9085 / 9085 / 9085 | setsid returned 9086, errno 0; child PID/PGID/SID 9086/9086/9086 | wait 0 / ESRCH | 1 byte to 4 bytes; child alive | PID 9086 SIGKILL sent, NOTE_EXIT true, ESRCH true |
| Allow fork, setpgid | 9087 / 9087 / 9087 | setpgid returned 0, errno 0; child PID/PGID/SID 9088/9088/9087 | wait 0 / ESRCH | 1 byte to 4 bytes; child alive | PID 9088 SIGKILL sent, NOTE_EXIT true, ESRCH true |

Roots 9085 and 9087 also returned wait 0 and ESRCH. The controller's terminal output was:

```text
PASS: both escapes reproduced and all self-created PIDs exited
```

### Failed and superseded runs

The first constructed profile accidentally omitted the production random-device and root-directory data-read rules, and added a mach-lookup rule. Its roots 6852 and 6859 aborted with signal 6 before printing identity; controller exit was 1. A direct repeat, PID 7811, returned shell exit 134. This was an invalid reproduction and supplies no Seatbelt escape conclusion. The corrected profile removed the extra mach-lookup grant and copied the committed startup rules.

With that corrected profile but probe-only NPROC 2, roots 8265 and 8266 exited 0 and printed `fork_error errno=35`; controller exit was 1 because the candidate never reached child-ready. There were no children in either superseded attempt. Final signal-0 checks confirmed ESRCH for every superseded root.

A supplemental status check used the wrong `/usr/bin/ps` path and returned 127; signal-0 checks provide the reported final process status. A source-outline tool invocation was unavailable; committed source was read directly instead.

## Interpretation, limits, and safe decisions

**Observed:** both session-changing and same-session group-changing escapes succeed with the fork-enabled strict profile. Each surviving child retains its own granted writable descriptor after root exit and original-group cleanup. All controlled children were subsequently terminated.

**Inference:** a monitor that only waits for the root, samples its RSS, or kills the original process group cannot preserve cleanup or aggregate resource guarantees for arbitrary fork-capable Tools. A polling descendant enumerator would need separate proof of discovery and ownership across fork, reparenting, PID reuse, cancellation, and monitor failure. kqueue observation of the already known test PID proves termination of this controlled child; it provides no proof of complete descendant discovery for arbitrary programs.

**Unverified:** an enforceable narrow Seatbelt rule forbidding both group/session migration, a race-free native descendant ownership mechanism, aggregate resource enforcement for persistent Tool services, and the full application seal path. No speculative deny-rule name was presented as a repair.

Two safe paths remain for the owner:

1. **Retain the existing single-process boundary and reject fork-requiring macOS Tool capabilities.** Preserve deny-process-fork and the max-processes-one launch validation. Single-process services can remain alive under an owner until explicitly stopped; ordinary shell builds and tools requiring subprocesses remain unavailable. This shrinks supported functionality and therefore requires the owner's explicit product decision for the accepted persistent bash/Serena scope.
2. **Require a stronger native execution/containment boundary before enabling general subprocess Tools.** It must retain non-escapable membership, terminate all owned execution and confirm emptiness before capability release, and enforce owner-wide resources. A dedicated virtualized execution guest with owner-controlled teardown is one candidate boundary, subject to implementation and verification. Selecting a native broker/virtualization component, new dependency, entitlement, helper installation, or privilege requires a separate design and authorization. No such component was installed or validated here; choosing one does not by itself satisfy the guarantee.

Neither path authorizes sealing a view while a persistent service can still write to it. Simply weakening cleanup or replacing it with an unproved monitor is outside the accepted boundary.

## Reproduction

Save the following two fixed programs as `probe.c` and `run.py` in an empty disposable directory on native macOS. The controller writes profiles, markers, and JSON results under that directory. It runs only its sibling compiled probe and sandbox-exec, with no network access. Keep the resulting directory until reviewing termination evidence, then remove it with ordinary local artifact cleanup.

```sh
/usr/bin/clang -Wall -Wextra -Werror -O0 probe.c -o probe
/usr/bin/python3 run.py
```

### Fixed probe program

```c
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <unistd.h>

static void identity(const char *event) {
    dprintf(1, "%s pid=%d pgid=%d sid=%d\n",
            event, getpid(), getpgrp(), getsid(0));
}

int main(int argc, char **argv) {
    if (argc != 3) return 20;
    alarm(8);
    struct rlimit limit = {4096, 4096};
    if (setrlimit(RLIMIT_NPROC, &limit)) return 21;
    limit = (struct rlimit){256, 256};
    if (setrlimit(RLIMIT_NOFILE, &limit)) return 22;
    limit = (struct rlimit){8 * 1024 * 1024, 8 * 1024 * 1024};
    if (setrlimit(RLIMIT_STACK, &limit)) return 23;
    identity("root");
    int channel[2];
    if (pipe(channel)) return 24;
    pid_t child = fork();
    if (child < 0) {
        dprintf(1, "fork_error errno=%d\n", errno);
        return 0;
    }
    if (child) {
        close(channel[1]);
        if (dprintf(1, "fork child=%d\n", child) < 0) {
            kill(child, SIGKILL);
            waitpid(child, NULL, 0);
            return 25;
        }
        char ack;
        int got = read(channel[0], &ack, 1);
        if (got != 1) {
            kill(child, SIGKILL);
            waitpid(child, NULL, 0);
            return 26;
        }
        identity("root_exit");
        return 0;
    }
    alarm(8);
    close(channel[0]);
    errno = 0;
    int result = strcmp(argv[1], "setsid") == 0 ? setsid() : setpgid(0, 0);
    int error = errno;
    dprintf(1, "operation result=%d errno=%d\n", result, error);
    int marker = open(argv[2], O_WRONLY | O_APPEND);
    if (marker < 0) _exit(27);
    identity("ready");
    close(1);
    close(2);
    char go;
    if (read(0, &go, 1) != 1) _exit(28);
    if (write(channel[1], "x", 1) != 1) _exit(29);
    close(channel[1]);
    for (;;) {
        if (write(marker, "x", 1) != 1) _exit(30);
        usleep(100000);
    }
}
```

### Controller, exact profile, and termination checks

```python
import errno
import json
import os
from pathlib import Path
import re
import resource
import select
import signal
import subprocess
import sys
import time

BASE = Path(__file__).resolve().parent
BINARY = BASE / "probe"
SYSCALLS = (
    "(allow sysctl-read)\n(allow file-read-metadata)\n"
    '(allow file-read-data (literal "/dev/urandom") (literal "/dev/random"))\n'
    '(allow file-read* file-write-data (literal "/dev/null"))\n'
    '(allow file-read-data (literal "/"))\n'
)


def profile(directory, fork):
    lines = [
        "(version 1)", "(deny default)", "(allow process-exec)",
        "(allow process-fork)" if fork else "(deny process-fork)",
        "(allow signal (target self))", SYSCALLS,
        f'(allow file-read* (literal "{BINARY}"))',
    ]
    for path in ("/usr/lib", "/System/Library", "/Library/Apple/System/Library"):
        lines.append(f'(allow file-read* (subpath "{path}"))')
    lines += [
        f'(allow file-read* (subpath "{directory}"))',
        f'(allow file-write* (subpath "{directory}"))',
    ]
    return "\n".join(lines) + "\n"


def gone(pid):
    try:
        os.kill(pid, 0)
        return False
    except ProcessLookupError:
        return True


def run_case(name, operation, fork):
    directory = BASE / name
    directory.mkdir(exist_ok=True)
    marker = directory / "marker"
    marker.write_bytes(b"")
    policy = directory / "profile.sb"
    policy.write_text(profile(directory, fork))
    result = {"case": name, "lines": [], "child": None}
    proc = None
    queue = select.kqueue()
    child_exit = False
    failure = None
    try:
        proc = subprocess.Popen(
            ["/usr/bin/sandbox-exec", "-f", str(policy), str(BINARY),
             operation, str(marker)],
            cwd=directory, env={"PATH": "/usr/bin:/bin", "LANG": "C"},
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            start_new_session=True,
        )
        result["root"] = proc.pid
        queue.control([select.kevent(
            proc.pid, filter=select.KQ_FILTER_PROC, flags=select.KQ_EV_ADD,
            fflags=select.KQ_NOTE_EXIT)], 0, 0)
        deadline = time.monotonic() + 5
        buffer = b""
        ready = False
        while not ready:
            if time.monotonic() > deadline:
                raise TimeoutError("ready deadline")
            readable, _, _ = select.select([proc.stdout], [], [], 0.1)
            if not readable:
                continue
            chunk = os.read(proc.stdout.fileno(), 4096)
            if not chunk:
                break
            buffer += chunk
            while b"\n" in buffer:
                line, buffer = buffer.split(b"\n", 1)
                line = line.decode()
                result["lines"].append(line)
                match = re.fullmatch(r"fork child=(\d+)", line)
                if match:
                    result["child"] = int(match[1])
                    queue.control([select.kevent(
                        result["child"], filter=select.KQ_FILTER_PROC,
                        flags=select.KQ_EV_ADD, fflags=select.KQ_NOTE_EXIT)], 0, 0)
                if line.startswith("ready "):
                    ready = True
        if fork and not ready:
            raise RuntimeError("fork case never reached ready")
        if ready:
            if result["child"] is None:
                raise RuntimeError("child PID was not registered")
            proc.stdin.write(b"g")
            proc.stdin.flush()
        result["root_exit"] = proc.wait(timeout=3)
        result["lines"] += proc.stdout.read().decode().splitlines()
        result["stderr"] = proc.stderr.read().decode()
        if ready:
            try:
                os.killpg(proc.pid, signal.SIGKILL)
                result["killpg"] = "sent"
            except ProcessLookupError:
                result["killpg"] = "ESRCH"
            before = marker.stat().st_size
            time.sleep(0.3)
            after = marker.stat().st_size
            result["marker_after_root_exit_and_killpg"] = [before, after]
            result["child_alive_after_killpg"] = not gone(result["child"])
    except BaseException as error:
        failure = repr(error)
    finally:
        if proc is not None:
            if proc.stdin:
                proc.stdin.close()
            if proc.poll() is None:
                try:
                    os.killpg(proc.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
            if result["child"] is not None:
                try:
                    os.kill(result["child"], signal.SIGKILL)
                    result["child_sigkill"] = "sent"
                except ProcessLookupError:
                    result["child_sigkill"] = "ESRCH"
            result["root_wait"] = proc.wait(timeout=10)
            result["root_esrch"] = gone(proc.pid)
            deadline = time.monotonic() + 10
            while result["child"] is not None and time.monotonic() < deadline:
                events = queue.control(None, 8, 0.1)
                for event in events:
                    if event.ident == result["child"] and event.fflags & select.KQ_NOTE_EXIT:
                        child_exit = True
                if child_exit and gone(result["child"]):
                    break
            result["child_note_exit"] = child_exit
            result["child_esrch"] = (
                result["child"] is None or gone(result["child"])
            )
        queue.close()
        if failure:
            result["failure"] = failure
        print(json.dumps(result), flush=True)
        (directory / "result.json").write_text(json.dumps(result, indent=2) + "\n")
        if result["child"] is not None and not (
            child_exit and result["child_esrch"]
        ):
            raise RuntimeError("child termination unconfirmed; stop all further cases")
    if failure:
        raise RuntimeError(failure)
    return result


resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
results = [
    run_case("baseline", "setsid", False),
    run_case("fork-setsid", "setsid", True),
    run_case("fork-setpgid", "setpgid", True),
]
assert "fork_error errno=1" in results[0]["lines"], results[0]
for result in results[1:]:
    assert result["root_exit"] == 0, result
    assert result["child_alive_after_killpg"], result
    before, after = result["marker_after_root_exit_and_killpg"]
    assert after > before, result
print("PASS: both escapes reproduced and all self-created PIDs exited")
```
