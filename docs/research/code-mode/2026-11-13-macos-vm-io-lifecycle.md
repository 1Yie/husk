# macOS VM Shared-I/O Lifecycle Probe

Date: 2026-11-13

## Question

Which public lifecycle postconditions and local observations can a macOS VM
backend use before publishing a private workspace?

## Conclusion

The three running-VM cases completed `stop`, reached `stopped`, released the
local VM object, and exited their helpers successfully. Their journals stayed
unchanged during approximately 3.2 seconds inside each helper and ten further
200 ms samples after helper exit. A zero-CPU configuration failed validation
before a VM was created.

Complete Host shared-I/O drain and durable persistence remain **unverified**.
The reviewed public contracts specify VM state and shared-directory access;
they state no Host-I/O drain or durability postcondition for stop completion
or local object release. These bounded observations support further design
work; production seal/publication still needs an established completion
contract for every writer.

## Sources and Public Contract

Reviewed against macOS 27.2.1 (26B131), SDK 27.2, Apple Swift 6.4.2 on arm64:

- [Apple stop documentation](<https://developer.apple.com/documentation/virtualization/vzvirtualmachine/stop(completionhandler:)>).
- [Apple requestStop documentation](<https://developer.apple.com/documentation/virtualization/vzvirtualmachine/requeststop()>).
- [Apple VM error delegate documentation](<https://developer.apple.com/documentation/virtualization/vzvirtualmachinedelegate/virtualmachine(_:didstopwitherror:)>).
- [Apple filesystem device configuration](https://developer.apple.com/documentation/virtualization/vzvirtiofilesystemdeviceconfiguration).
- [Apple filesystem device](https://developer.apple.com/documentation/virtualization/vzvirtiofilesystemdevice).
- [Apple shared directory](https://developer.apple.com/documentation/virtualization/vzshareddirectory).
- The installed SDK's Virtualization headers: `VZVirtualMachine.h`,
  `VZVirtualMachineDelegate.h`, `VZSharedDirectory.h`,
  `VZDirectoryShare.h`, `VZSingleDirectoryShare.h`,
  `VZVirtioFileSystemDeviceConfiguration.h`, `VZVirtioFileSystemDevice.h`,
  and `VZDirectorySharingDevice.h`.

`VZVirtualMachine.h:249–251` says completion runs after successful stop or
on error, and describes stop as destructive: the guest gets no opportunity
to stop cleanly. Lines 239–248 describe state races and internal errors;
callers must inspect state and delegate information. Lines 335–342 define
`requestStop` success as successfully making a request; guest completion
is a separate delegate event. Initialization and callbacks use the VM's
serial queue, which defaults to the main queue (lines 81–112).

The filesystem device documentation describes access using the effective
user's UID and enforcing that user's permissions. In the sources listed above,
no postcondition was found that acknowledges completion of all Host filesystem
operations, persistence to storage, or a public binding from a VM object to
its service PID. This finding is limited to those sources and this version.

## Bounded Method and Material Ledger

The [first prototype](./2026-11-13-macos-vm-prototype.md) owns the official
Alpine source, checksum, kernel extraction and guest preparation procedure.
This probe reused that verified material without another guest download.

- One VM at a time, 2 vCPU, 512 MiB; zero network and storage devices.
- One newly created fixture directory per case, mounted with virtiofs.
- The guest appends at most 200 records of 49 bytes, calling `sync` after
  each append. The guest write limit is 9,800 bytes per case.
- An application stop follows three observed changes. Cancellation is a
  `SIGUSR1` delivered only to the helper after three complete records.
  Timeout calls the same stop path two seconds after writer readiness.
- VM operations, timers and cancellation delivery use the main queue.
  The helper has a 15-second cleanup deadline and a 20-second final deadline;
  the observer bounds its wait and can terminate only its own helper.
- CPU count zero exercises configuration rejection without starting a VM.
- Total guest download remains 433,013,104 bytes, including the checksum.
  The archive SHA-256 was rechecked as
  `9d10f909d41b8393a80a645e9e2af761fcb1f29b986799edeedfa269c359745e`.
- At measurement, 421 regular material files totaled 577,755,147 bytes;
  144,742,043 bytes were derived material, below the 2 GiB allowance.
- Swift compilation, ad-hoc signing with the existing virtualization
  entitlement, and `codesign --verify --verbose=2` exited 0.

## Results

Times below are relative to each helper's monotonic start. State 0 is
`stopped` in the reviewed SDK.

| Case | Stop completion | Local weak VM became nil | Stable helper window | Records / bytes | Helper / newly observed service PID |
| --- | ---: | ---: | ---: | ---: | --- |
| Active stop | 0.814 s | 1.014 s | 3.201 s, 16 samples | 6 / 294 | 5906 / 5922 |
| Application cancellation | 0.432 s | 0.605 s | 3.174 s, 16 samples | 3 / 147 | 8022 / 8024 |
| Application timeout | 2.607 s | 2.805 s | 3.199 s, 16 samples | 23 / 1127 | 8106 / 8108 |
| Invalid configuration | validation error at 0.006 s | VM never created | no writer | 0 / 0 | 8225 / none |

All four helpers exited 0. Each running case observed real guest output
`FIXED_COMMAND_OK`, `aarch64`, `6.18.60-0-virt` and `SHARE_MOUNT_OK`.
The final journals contained complete sequential records. Ten post-exit
samples at 200 ms intervals matched each case's length and SHA-256.

| Case | Final journal SHA-256 |
| --- | --- |
| Active stop | `be04480aa6544b308172369f173e24ad0bf0c2d4a073342fe055a3029004ed91` |
| Application cancellation | `840bf957e850ffa1b14298a58572e5a0d125309d9774887d684b321d9acded53` |
| Application timeout | `d3a628e750058911dca142c43596bb48127f35086aea3264144802239775ec4d` |

### Observer Failure and Attribution Limit

The initial active-stop observer exited 1 because it asserted that the newly
observed service's parent PID equaled the helper PID. The actual parent was
1. The helper itself exited 0 and its journal passed the stability checks.
The source and result from that failed observer attempt were preserved.

The observer was corrected to record the service PIDs and parent PIDs,
requiring an empty service baseline and no newly observed service remaining
at the end. The active-stop result was retained; cancellation, timeout and
invalid configuration then ran once each. The three observed services all
had parent PID 1. Their association with the helpers is temporal evidence;
a public ownership binding was not independently established.

The final process check found no `io-lifecycle`, `vm-probe`, or
`com.apple.Virtualization.VirtualMachine` process. No unrelated process
was signalled. Production code, earlier research records, system settings
and installed software remained unchanged.

### Raw Helper Logs

#### Active Stop

```text
t=0.004 CONFIG_VALID cpu=2 memoryBytes=536870912 network=0 storage=0 shares=1
t=0.117 START_COMPLETE state=1
t=0.412 WRITER_READY bytes=98
t=0.812 STOP_BEGIN reason=active-stop state=1
t=0.814 STOP_COMPLETE state=0 bytes=294 liveChanges=3 console=true
t=1.014 VM_RELEASE weakVMNil=true
t=1.814 POST_STOP_SAMPLE index=5 bytes=294
t=2.815 POST_STOP_SAMPLE index=10 bytes=294
t=3.813 POST_STOP_SAMPLE index=15 bytes=294
t=4.015 POST_STOP_WINDOW seconds=3.201305875001708 samples=16
t=4.015 HELPER_EXIT code=0 weakVMNil=true
```

#### Application Cancellation

```text
t=0.000 CONFIG_VALID cpu=2 memoryBytes=536870912 network=0 storage=0 shares=1
t=0.081 START_COMPLETE state=1
t=0.404 WRITER_READY bytes=98
t=0.430 STOP_BEGIN reason=application-cancel state=1
t=0.432 STOP_COMPLETE state=0 bytes=147 liveChanges=1 console=true
t=0.605 VM_RELEASE weakVMNil=true
t=1.405 POST_STOP_SAMPLE index=5 bytes=147
t=2.405 POST_STOP_SAMPLE index=10 bytes=147
t=3.406 POST_STOP_SAMPLE index=15 bytes=147
t=3.606 POST_STOP_WINDOW seconds=3.1743409166811034 samples=16
t=3.606 HELPER_EXIT code=0 weakVMNil=true
```

#### Application Timeout

```text
t=0.000 CONFIG_VALID cpu=2 memoryBytes=536870912 network=0 storage=0 shares=1
t=0.078 START_COMPLETE state=1
t=0.405 WRITER_READY bytes=98
t=2.605 STOP_BEGIN reason=application-timeout state=1
t=2.607 STOP_COMPLETE state=0 bytes=1127 liveChanges=12 console=true
t=2.805 VM_RELEASE weakVMNil=true
t=3.606 POST_STOP_SAMPLE index=5 bytes=1127
t=4.605 POST_STOP_SAMPLE index=10 bytes=1127
t=5.605 POST_STOP_SAMPLE index=15 bytes=1127
t=5.806 POST_STOP_WINDOW seconds=3.1987967916647904 samples=16
t=5.806 HELPER_EXIT code=0 weakVMNil=true
```

#### Invalid Configuration

```text
t=0.006 CONFIG_ERROR domain=VZErrorDomain code=2 description=Invalid virtual machine configuration. “CPUCount” is less than “minimumAllowedCPUCount”.
t=0.007 HELPER_EXIT code=0 vmCreated=false
```

## Reproduction

Follow the first prototype's official material preparation, retaining its
`boot/Image`, `initrd` and `entitlements.plist`. Set `OLD` to that
material directory. Create a fresh `RUN` directory and save the three
sources below in it. Build and run with:

```sh
set -euo pipefail
mkdir "$RUN/initrd"
cp -R "$OLD/initrd/." "$RUN/initrd/"
cp "$RUN/probe-init" "$RUN/initrd/probe-init"
chmod 755 "$RUN/initrd/probe-init"
(cd "$RUN/initrd" && find . -print0 | cpio -0 -o -H newc | gzip -c > "$RUN/probe-initramfs.gz")
nice -n 10 swiftc -target arm64-apple-macos13.0 "$RUN/lifecycle.swift" \
  -o "$RUN/io-lifecycle" -framework Virtualization
codesign --force --sign - --entitlements "$OLD/entitlements.plist" "$RUN/io-lifecycle"
codesign --verify --verbose=2 "$RUN/io-lifecycle"
python3 "$RUN/observe.py" "$OLD" "$RUN"
```

The Swift deployment target is a build setting; runtime measurements here
cover only the host version above. Use fresh case directories. The final
observer records temporal service attribution explicitly.

### probe-init

```sh
#!/bin/sh
export PATH=/usr/sbin:/usr/bin:/sbin:/bin
/bin/busybox --install -s
mount -t devtmpfs devtmpfs /dev
mount -t proc proc /proc
mount -t sysfs sysfs /sys
exec > /dev/hvc0 2>&1
set -eu
printf 'FIXED_COMMAND_OK\n'
uname -m
uname -r
modprobe virtio_pci
modprobe virtiofs
mkdir -p /fixture
mount -t virtiofs fixture /fixture
printf 'SHARE_MOUNT_OK\n'
i=0
while [ "$i" -lt 200 ]; do
    i=$((i + 1))
    printf 'SEQ=%06d DATA=0123456789abcdef0123456789abcdef\n' "$i" >> /fixture/journal
    sync
    sleep 0.1
done
printf 'WRITER_BOUND_REACHED\n'
while :; do sleep 1; done
```

### lifecycle.swift

```swift
import Foundation
import Virtualization
import Darwin

guard CommandLine.arguments.count == 4 else { exit(64) }
let old = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
let run = URL(fileURLWithPath: CommandLine.arguments[2], isDirectory: true)
let mode = CommandLine.arguments[3]
guard ["active-stop", "cancel", "timeout", "invalid-config"].contains(mode) else { exit(64) }
let trial = run.appendingPathComponent(mode, isDirectory: true)
let fixture = trial.appendingPathComponent("fixture", isDirectory: true)
let journal = fixture.appendingPathComponent("journal")
let began = ProcessInfo.processInfo.systemUptime
func elapsed() -> Double { ProcessInfo.processInfo.systemUptime - began }
func log(_ message: String) {
    print(String(format: "t=%.3f ", elapsed()) + message)
    fflush(stdout)
}
guard FileManager.default.fileExists(atPath: fixture.path),
      VZVirtualMachine.isSupported else { exit(65) }
let config = VZVirtualMachineConfiguration()
config.cpuCount = mode == "invalid-config" ? 0 : 2
config.memorySize = 512 * 1024 * 1024
config.platform = VZGenericPlatformConfiguration()
let loader = VZLinuxBootLoader(kernelURL: old.appendingPathComponent("boot/Image"))
loader.initialRamdiskURL = run.appendingPathComponent("probe-initramfs.gz")
loader.commandLine = "console=hvc0 rdinit=/probe-init panic=0 quiet"
config.bootLoader = loader
config.networkDevices = []
config.storageDevices = []
config.entropyDevices = [VZVirtioEntropyDeviceConfiguration()]
let consoleURL = trial.appendingPathComponent("console.log")
guard FileManager.default.createFile(atPath: consoleURL.path, contents: nil) else { exit(66) }
let console = try FileHandle(forWritingTo: consoleURL)
let serial = VZVirtioConsoleDeviceSerialPortConfiguration()
serial.attachment = VZFileHandleSerialPortAttachment(fileHandleForReading: nil, fileHandleForWriting: console)
config.serialPorts = [serial]
let share = VZVirtioFileSystemDeviceConfiguration(tag: "fixture")
share.share = VZSingleDirectoryShare(directory: VZSharedDirectory(url: fixture, readOnly: false))
config.directorySharingDevices = [share]
do {
    try config.validate()
    guard mode != "invalid-config" else { log("UNEXPECTED_VALID_CONFIG"); exit(67) }
    log("CONFIG_VALID cpu=2 memoryBytes=\(config.memorySize) network=0 storage=0 shares=1")
} catch {
    let error = error as NSError
    log("CONFIG_ERROR domain=\(error.domain) code=\(error.code) description=\(error.localizedDescription)")
    try console.close()
    log("HELPER_EXIT code=\(mode == "invalid-config" ? 0 : 68) vmCreated=false")
    exit(mode == "invalid-config" ? 0 : 68)
}

final class Observer: NSObject, VZVirtualMachineDelegate {
    func guestDidStop(_ machine: VZVirtualMachine) {
        log("DELEGATE_GUEST_STOP state=\(machine.state.rawValue)")
    }
    func virtualMachine(_ machine: VZVirtualMachine, didStopWithError error: Error) {
        log("DELEGATE_ERROR state=\(machine.state.rawValue) error=\(error)")
    }
}
let observer = Observer()
var vm: VZVirtualMachine? = VZVirtualMachine(configuration: config)
weak var weakVM = vm
vm!.delegate = observer
var timer: Timer?
var signalSource: DispatchSourceSignal?
var readyAt: Double?
var stopAt: Double?
var stoppedAt: Double?
var previous: Data?
var liveChanges = 0
var samples = 0
var released = false
var failed = false

func finish(_ code: Int32) -> Never {
    timer?.invalidate()
    signalSource?.cancel()
    do { try console.close() } catch { log("CONSOLE_CLOSE_ERROR \(error)"); exit(69) }
    log("HELPER_EXIT code=\(code) weakVMNil=\(weakVM == nil)")
    exit(code)
}

func stopVM(_ reason: String) {
    guard stopAt == nil, let machine = vm else { return }
    guard machine.canStop else {
        log("CANNOT_STOP reason=\(reason) state=\(machine.state.rawValue)")
        failed = true
        return
    }
    stopAt = elapsed()
    log("STOP_BEGIN reason=\(reason) state=\(machine.state.rawValue)")
    machine.stop { error in
        if let error {
            log("STOP_ERROR \(error) state=\(machine.state.rawValue)")
            finish(70)
        }
        guard machine.state == .stopped else { finish(71) }
        let output = (try? String(contentsOf: consoleURL, encoding: .utf8)) ?? ""
        let valid = output.contains("FIXED_COMMAND_OK") && output.contains("SHARE_MOUNT_OK")
        failed = failed || !valid || liveChanges == 0
        previous = try? Data(contentsOf: journal)
        stoppedAt = elapsed()
        log("STOP_COMPLETE state=\(machine.state.rawValue) bytes=\(previous?.count ?? 0) liveChanges=\(liveChanges) console=\(valid)")
        vm = nil
    }
}

signal(SIGUSR1, SIG_IGN)
signalSource = DispatchSource.makeSignalSource(signal: SIGUSR1, queue: .main)
signalSource!.setEventHandler { stopVM("application-cancel") }
signalSource!.resume()
timer = Timer.scheduledTimer(withTimeInterval: 0.2, repeats: true) { _ in
    let now = elapsed()
    let bytes = try? Data(contentsOf: journal)
    if let stoppedAt {
        if bytes != previous {
            failed = true
            log("POST_STOP_CHANGED bytes=\(bytes?.count ?? 0)")
        }
        if !released && weakVM == nil {
            released = true
            log("VM_RELEASE weakVMNil=true")
        }
        samples += 1
        if samples % 5 == 0 {
            log("POST_STOP_SAMPLE index=\(samples) bytes=\(bytes?.count ?? 0)")
        }
        if now - stoppedAt >= 3 {
            log("POST_STOP_WINDOW seconds=\(now - stoppedAt) samples=\(samples)")
            finish(!failed && released ? 0 : 72)
        }
    } else {
        if let bytes, !bytes.isEmpty, bytes != previous {
            previous = bytes
            liveChanges += 1
            if readyAt == nil {
                readyAt = now
                log("WRITER_READY bytes=\(bytes.count)")
            }
        }
        if mode == "active-stop" && liveChanges >= 3 { stopVM("active-stop") }
        if mode == "timeout", let readyAt, now - readyAt >= 2 { stopVM("application-timeout") }
        if now >= 15 {
            failed = true
            stopVM("safety-deadline")
        }
    }
    if now >= 20 { log("LIFECYCLE_DEADLINE"); finish(73) }
}
vm!.start { result in
    switch result {
    case .success:
        log("START_COMPLETE state=\(vm!.state.rawValue)")
    case .failure(let error):
        log("START_ERROR \(error)")
        vm = nil
        finish(74)
    }
}
RunLoop.main.run()
```

### observe.py

```python
import hashlib
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import time

old, run = map(lambda p: Path(p).resolve(), sys.argv[1:3])
service_name = "com.apple.Virtualization.VirtualMachine"


def services():
    output = subprocess.check_output(["ps", "-axo", "pid=,ppid=,comm="], text=True)
    rows = {}
    for row in output.splitlines():
        fields = row.split(None, 2)
        if len(fields) == 3 and Path(fields[2]).name == service_name:
            rows[int(fields[0])] = int(fields[1])
    return rows


def digest(path):
    data = path.read_bytes() if path.exists() else b""
    return len(data), hashlib.sha256(data).hexdigest()


result_file = run / "results.json"
results = json.loads(result_file.read_text()) if result_file.exists() else []
for mode in sys.argv[3:] or ("active-stop", "cancel", "timeout", "invalid-config"):
    trial = run / mode
    (trial / "fixture").mkdir(parents=True, exist_ok=False)
    journal = trial / "fixture/journal"
    before = services()
    assert not before, f"another Virtualization service is active: {before}"
    observed = {}
    sent = False
    began = time.monotonic()
    with (trial / "lifecycle.log").open("w") as output:
        process = subprocess.Popen(
            [str(run / "io-lifecycle"), str(old), str(run), mode],
            stdout=output, stderr=subprocess.STDOUT,
        )
        try:
            while process.poll() is None:
                observed.update({pid: ppid for pid, ppid in services().items() if pid not in before})
                if mode == "cancel" and not sent and journal.exists():
                    if journal.read_bytes().count(b"\n") >= 3:
                        process.send_signal(signal.SIGUSR1)
                        sent = True
                if time.monotonic() - began > 25:
                    raise TimeoutError(f"helper deadline pid={process.pid}")
                time.sleep(0.1)
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(timeout=3)
    after_exit = digest(journal)
    samples = []
    for _ in range(10):
        time.sleep(0.2)
        samples.append(digest(journal))
    remaining = {pid: ppid for pid, ppid in services().items() if pid not in before}
    log = (trial / "lifecycle.log").read_text()
    data = journal.read_bytes() if journal.exists() else b""
    lines = data.splitlines(keepends=True)
    valid_records = all(
        re.fullmatch(rb"SEQ=" + f"{i:06}".encode() + rb" DATA=0123456789abcdef0123456789abcdef\n", line)
        for i, line in enumerate(lines, 1)
    )
    result = {
        "mode": mode, "helper_pid": process.pid, "exit": process.returncode,
        "cancel_sent": sent, "seconds": round(time.monotonic() - began, 3),
        "new_service_pids_and_parents": observed, "remaining_new_services": remaining,
        "service_attribution": "temporal observation; no public helper ownership proof",
        "bytes": after_exit[0], "sha256": after_exit[1], "records": len(lines),
        "valid_records": valid_records, "post_exit_samples": len(samples),
        "post_exit_stable": all(value == after_exit for value in samples),
    }
    print(json.dumps(result, sort_keys=True), flush=True)
    results.append(result)
    (run / "results.json").write_text(json.dumps(results, indent=2) + "\n")
    assert process.returncode == 0 and not remaining and result["post_exit_stable"], result
    if mode == "invalid-config":
        assert "vmCreated=false" in log and not observed and not lines, result
    else:
        assert observed, result
        assert valid_records and lines and "VM_RELEASE weakVMNil=true" in log, result
        assert "STOP_COMPLETE state=0" in log and "safety-deadline" not in log, result
        assert mode != "cancel" or sent, result
```

Source SHA-256 values at execution:

- `probe-init`: `d978e2a7c2b540e36906e59f01fca50103dfc892bc2023c60aef74ea453540fe`.
- `lifecycle.swift`: `8006bf1d468e82db543f85d992e1e74157abcbffcaccc3eeab8262c7da054f37`.
- Final `observe.py`: `7cadd8cdce4e650b2e20ebea606a99f5b9314e6d7f36f628465846738736405e`.

## Remaining Design Gate

A production backend still needs a defined owner and completion condition
for every Host write before snapshot seal and publication. Neither a
finite unchanged-file window nor the observed service exits supplies that
public contract. The probe covered a bounded configuration error; internal
VM errors and stop-completion errors remain unexercised. Formal backend
design and implementation require the owner's separate decision.

