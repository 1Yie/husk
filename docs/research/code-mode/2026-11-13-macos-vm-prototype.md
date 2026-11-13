# macOS Single-VM Functional Prototype

Date: 2026-11-13

## Question

Can an installed Apple Virtualization.framework boot one small ARM64 Linux guest, capture fixed console output, share a fresh host fixture, and complete a stop while observing that fixture become stable?

## Conclusion

**Stages A, B, and C passed for this functional prototype.** A 2-vCPU, 512-MiB guest booted, printed fixed command output, mounted one writable virtiofs fixture, and changed its marker while running. `VZVirtualMachine.stop` completed successfully with state `.stopped`; six subsequent host observations over 5.998 seconds retained marker `14`. The helper exited with status 0 and the associated VM XPC service disappeared.

**Complete host-side shared-I/O drain remains unverified.** The SDK promises completion after a successful destructive stop; its inspected contract supplies no explicit virtiofs host-operation drain guarantee. A sampled counter file establishes observed stability for this workload. Durable storage ordering, outstanding asynchronous filesystem work, hostile guest behavior, and crash recovery need separate evidence.

This is a VM capability and lifecycle experiment, not a production backend or a validation of Husk's production process/resource policy. No production source or system configuration was changed. The preceding native-process experiment was not rerun.

## Scope and Primary Sources

The host was Darwin arm64, macOS 27.2.1 (26B131), with 24 GiB physical RAM and 10 host CPUs. The installed Command Line Tools supplied Swift 6.4.2 and macOS SDK 27.2. SDK headers for `VZVirtualMachine`, `VZLinuxBootLoader`, `VZSharedDirectory`, `VZVirtioFileSystemDeviceConfiguration`, and `VZFileHandleSerialPortAttachment` were inspected before building.

Official sources, retrieved 2026-11-13:

- [Apple: VZVirtualMachine](https://developer.apple.com/documentation/virtualization/vzvirtualmachine). The SDK's `stopWithCompletionHandler:` states that the callback runs after successful stop or error, and describes stop as destructive, without a clean guest shutdown opportunity. `.stopped` has raw value 0; `.running` has raw value 1.
- [Apple: VZLinuxBootLoader](https://developer.apple.com/documentation/virtualization/vzlinuxbootloader). The installed header requires `VZGenericPlatformConfiguration`.
- [Apple: VZSharedDirectory](https://developer.apple.com/documentation/virtualization/vzshareddirectory).
- [Apple: VZVirtioFileSystemDeviceConfiguration](https://developer.apple.com/documentation/virtualization/vzvirtiofilesystemdeviceconfiguration).
- [Alpine downloads](https://alpinelinux.org/downloads/) linked the aarch64 netboot archive used below.
- [Alpine 3.24 aarch64 release directory](https://dl-cdn.alpinelinux.org/alpine/v3.24/releases/aarch64/).
- [Official archive](https://dl-cdn.alpinelinux.org/alpine/v3.24/releases/aarch64/alpine-netboot-3.24.4-aarch64.tar.gz).
- [Official SHA-256 manifest](https://dl-cdn.alpinelinux.org/alpine/v3.24/releases/aarch64/alpine-netboot-3.24.4-aarch64.tar.gz.sha256).

All four Apple documentation URLs returned HTTP 200. HTTPS verification remained enabled for all requests. The archive checksum was obtained from Alpine's HTTPS endpoint and verified locally; a detached release signature was not checked. This establishes integrity against the publisher's HTTPS manifest, with that endpoint as the trust anchor.

## Stage A: Platform, Configuration, and Material

| Check | Observed result |
| --- | --- |
| `xcrun --find swiftc` | `/Library/Developer/CommandLineTools/usr/bin/swiftc`, exit 0 |
| `xcrun --show-sdk-version` | `27.2`, exit 0 |
| `VZVirtualMachine.isSupported` | `true` |
| Runtime configuration minima | 1 CPU, 4,194,304 memory bytes |
| Configured resources | 2 vCPUs, 536,870,912 guest memory bytes |
| `configuration.validate()` | Success |
| `xcrun swiftc vm.swift -o vm-probe -framework Virtualization` | Exit 0 |
| `codesign --force --sign - --entitlements entitlements.plist vm-probe` | Exit 0, ad-hoc signing |
| `codesign --verify --verbose=2 vm-probe` | Exit 0 |
| Signing entitlement | Only `com.apple.security.virtualization=true` |
| Devices | No network devices, no storage devices, one serial console, one entropy device, one directory share |

Only one VM ran at a time. The directory share was a newly created fixture containing only this experiment's markers. There was no host home/project-data share, user disk attachment, guest external network interface, credential access, runtime installation, privilege escalation, or global configuration change.

### Download and Derivation Ledger

The official directory listing and HTTP headers were checked before downloading. The archive download had `--max-filesize 433013001`; the manifest had `--max-filesize 4096`.

| Download | Actual bytes |
| --- | ---: |
| `alpine-netboot-3.24.4-aarch64.tar.gz` | 433,013,001 |
| Corresponding `.sha256` | 103 |
| **Guest-material total** | **433,013,104** |

The total is below 512 MiB (536,870,912 bytes). Public documentation/listing responses were inspected separately; no other guest material was downloaded.

| Artifact | SHA-256 |
| --- | --- |
| Official archive | `9d10f909d41b8393a80a645e9e2af761fcb1f29b986799edeedfa269c359745e` |
| Original `boot/vmlinuz-virt` | `cd05fed9e617b5df93dc62ece9b78c422fd94e9b432a2f7c092714b139d5eef4` |
| Original `boot/initramfs-virt` | `189402937646965374ef2df5d37f76467135179ae168c88175df2fe3e264a0b0` |
| Derived raw ARM64 `boot/Image` | `a2cecb9b6fdbd83e87bd43c8040de67300d5b8dde1fc50c34714faa272888f17` |
| Final modified initramfs | `b7225515012d8eed3b47856b9b6b650c557e721e1d00aad014d34992b2c735ff` |

`shasum -a 256 -c` returned OK for the official archive. Alpine's selected kernel was `6.18.60-0-virt`. The archive contained an EFI zboot wrapper: `zimg` at offset 4, gzip payload offset 51,832 and length 10,353,483. Decompression produced a 36,306,944-byte ARM64 Image with `ARM\x64` magic at offset 56. The original initramfs already contained virtiofs/fuse modules and BusyBox, so no additional guest package or runtime was needed.

The retained experiment occupied 533,348 KiB at the measured checkpoint, including the 413-MiB archive, selected boot files, extracted initramfs, derived Image/initramfs, helper and logs. This was below the 2-GiB derived-material budget. No writable guest disk was created. Generated initramfs hashes can vary with cpio metadata.

## Stages B and C: Observations

The final measured invocation was `/usr/bin/time -l ./vm-probe "$PWD"`, exit 0. VM startup completion occurred after 0.102 seconds; this measures the SDK running transition, not completion of guest boot. Guest readiness was established by the subsequent console output and live marker.

```text
FIXED_COMMAND_OK
aarch64
6.18.60-0-virt
GUEST_MEM_KIB=477680
SHARE_MOUNT_OK
```

The init script ran fixed `uname` and `/proc/meminfo` commands, then wrote and synchronized a monotonically increasing marker every 0.2 seconds. The host observed `4`, `9`, and `14` at one-second intervals. These console bytes and host file changes establish real guest execution and a functioning writable fixture share.

```text
START_COMPLETE state=1 elapsedSeconds=0.10211098194122314
LIVE_MARKER change=1 value=4
LIVE_MARKER change=2 value=9
LIVE_MARKER change=3 value=14
STOP_BEGIN reason=three-live-changes state=1
STOP_COMPLETE state=0 fixedOutput=true liveChanges=3
POST_STOP_SAMPLE index=1 marker=14
POST_STOP_SAMPLE index=2 marker=14
POST_STOP_SAMPLE index=3 marker=14
POST_STOP_SAMPLE index=4 marker=14
POST_STOP_SAMPLE index=5 marker=14
POST_STOP_SAMPLE index=6 marker=14
POST_STOP_STABLE samples=6 seconds=5.997691988945007
HELPER_EXIT code=0 elapsedSeconds=9.009541988372803
```

The guest's writer allowed 120 iterations, about 24 seconds. The host stopped the VM after about 3 seconds, while the writer was still active. The stop completion handler saw no error and state `.stopped`; the helper then released its VM reference. Stability sampling began after that callback, followed by helper exit and an external `wait` returning 0.

### Configured Resources Versus Host Measurements

Guest allocation was 2 vCPUs / 512 MiB. The guest reported 477,680 KiB `MemTotal`, which excludes kernel-reserved memory.

Host measurements used `ps -o pid,ppid,rss,%cpu,comm` and `/usr/bin/time -l`; RSS below is in KiB:

| Process/metric | Observed value |
| --- | --- |
| VM XPC service, PID 15921, sample 2 | RSS 192,784 KiB; CPU 4.7% |
| Same service, sample 3 | RSS 157,472 KiB; CPU 1.5% |
| Helper, PID 15918 | Sampled RSS 8,672–9,024 KiB |
| Helper maximum RSS from `time -l` | 9,256,960 bytes |
| Helper peak memory footprint from `time -l` | 2,769,472 bytes |
| Helper wall time | 9.01 seconds |

The service's PPID was 1, so helper-child-only sampling missed its memory during the earlier successful run. The final measurement required no preexisting process matching the VM service name, then observed the new service during this sole VM invocation. The service disappeared after the stop and before helper exit. At the end, `pgrep -x com.apple.Virtualization.VirtualMachine` and `pgrep -x vm-probe` both returned no match (status 1). All self-created active resources had ended; passive artifacts were retained for inspection.

These sparse RSS/CPU samples describe this small workload; they are not peak VM memory, aggregate system memory, or a proof of a host resource ceiling. The configured guest limits and observed host usage are separate measurements.

### Failures Encountered and Resolved

1. Supplying Alpine's EFI zboot wrapper directly to `VZLinuxBootLoader` produced `VZErrorDomain Code=1`, “The virtual machine failed to start,” after about 0.092 seconds; helper exit 12. Inspection identified the gzip payload. Using the derived raw ARM64 Image fixed this startup failure. The failed instance's service exit was observed in unified logging.
2. The first raw-Image boot reached the custom init script but printed `mount: not found` and panicked because the original initramfs installs BusyBox applet links from its own init. Adding `/bin/busybox --install -s` fixed the custom init. That failed guest was stopped through the SDK at the 45-second operation deadline, confirmed `.stopped`, and the helper exited 20 after its observation window.
3. Two subsequent functional invocations exited 0. The second successful invocation added VM-service resource measurements; it confirmed the same `4 → 9 → 14` and post-stop stability behavior.

## Self-Contained Reproduction

Use a newly created empty local directory for all commands below. The only shared host directory is its `fixture` child. Reproduction requires an installed macOS ARM64 SDK/Swift toolchain and the standard platform tools used here. No package installation is part of this procedure.

Fetch the official archive/manifest once, verify before extraction, and derive the raw kernel:

```sh
curl --fail --show-error --max-time 30 --max-filesize 4096 -O \
  https://dl-cdn.alpinelinux.org/alpine/v3.24/releases/aarch64/alpine-netboot-3.24.4-aarch64.tar.gz.sha256
curl --fail --show-error --max-time 180 --max-filesize 433013001 -O \
  https://dl-cdn.alpinelinux.org/alpine/v3.24/releases/aarch64/alpine-netboot-3.24.4-aarch64.tar.gz
shasum -a 256 -c alpine-netboot-3.24.4-aarch64.tar.gz.sha256
tar -xzf alpine-netboot-3.24.4-aarch64.tar.gz \
  boot/vmlinuz-virt boot/initramfs-virt boot/config-6.18.60-0-virt
python3 - <<'PY'
import gzip, pathlib, struct
d = pathlib.Path("boot/vmlinuz-virt").read_bytes()
offset, size = struct.unpack_from("<II", d, 8)
assert d[4:8] == b"zimg" and d[24:28] == b"gzip"
raw = gzip.decompress(d[offset:offset + size])
assert raw[56:60] == b"ARM\x64"
pathlib.Path("boot/Image").write_bytes(raw)
PY
mkdir initrd fixture
(cd initrd && gzip -dc ../boot/initramfs-virt | cpio -idm)
```

Create `initrd/probe-init` with the following contents:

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
printf 'GUEST_MEM_KIB='
awk '/MemTotal/ {print $2}' /proc/meminfo
modprobe virtio_pci
modprobe virtiofs
mkdir -p /fixture
mount -t virtiofs fixture /fixture
printf 'SHARE_MOUNT_OK\n'
i=0
while [ "$i" -lt 120 ]; do
    i=$((i + 1))
    printf '%s\n' "$i" > /fixture/marker
    sync
    sleep 0.2
done
printf 'WRITER_BOUND_REACHED\n'
while :; do sleep 1; done
```

Create `vm.swift`:

```swift
import Foundation
import Virtualization
import Darwin

let base = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
let validateOnly = CommandLine.arguments.contains("--validate")
let config = VZVirtualMachineConfiguration()
print("supported=\(VZVirtualMachine.isSupported) cpuMin=\(VZVirtualMachineConfiguration.minimumAllowedCPUCount) memoryMin=\(VZVirtualMachineConfiguration.minimumAllowedMemorySize)")
guard VZVirtualMachine.isSupported else { exit(10) }
config.cpuCount = 2
config.memorySize = 512 * 1024 * 1024
config.platform = VZGenericPlatformConfiguration()
let loader = VZLinuxBootLoader(kernelURL: base.appendingPathComponent("boot/Image"))
loader.initialRamdiskURL = base.appendingPathComponent("probe-initramfs.gz")
loader.commandLine = "console=hvc0 rdinit=/probe-init panic=0 quiet"
config.bootLoader = loader
config.networkDevices = []
config.storageDevices = []
config.entropyDevices = [VZVirtioEntropyDeviceConfiguration()]
let consoleURL = base.appendingPathComponent("console.log")
FileManager.default.createFile(atPath: consoleURL.path, contents: nil)
let console = try FileHandle(forWritingTo: consoleURL)
let serial = VZVirtioConsoleDeviceSerialPortConfiguration()
serial.attachment = VZFileHandleSerialPortAttachment(fileHandleForReading: nil, fileHandleForWriting: console)
config.serialPorts = [serial]
let share = VZVirtioFileSystemDeviceConfiguration(tag: "fixture")
share.share = VZSingleDirectoryShare(directory: VZSharedDirectory(url: base.appendingPathComponent("fixture"), readOnly: false))
config.directorySharingDevices = [share]
do {
    try config.validate()
    print("CONFIG_VALID cpu=2 memoryBytes=\(config.memorySize) networkDevices=0 storageDevices=0 shares=1")
} catch {
    print("CONFIG_ERROR \(error)")
    try console.close()
    exit(11)
}
if validateOnly {
    try console.close()
    exit(0)
}

var vm: VZVirtualMachine? = VZVirtualMachine(configuration: config)
var timer: Timer?
let startedAt = Date()
var stopping = false
var stoppedAt: Date?
var previous: Data?
var liveChanges = 0
var stableSamples = 0
var failed = false
let markerURL = base.appendingPathComponent("fixture/marker")

func finish(_ code: Int32) -> Never {
    timer?.invalidate()
    try? console.close()
    print("HELPER_EXIT code=\(code) elapsedSeconds=\(Date().timeIntervalSince(startedAt))")
    fflush(stdout)
    exit(code)
}

func stopVM(_ reason: String) {
    guard !stopping, let machine = vm, machine.canStop else { return }
    stopping = true
    print("STOP_BEGIN reason=\(reason) state=\(machine.state.rawValue)")
    machine.stop { error in
        guard error == nil, machine.state == .stopped else {
            print("STOP_ERROR error=\(String(describing: error)) state=\(machine.state.rawValue)")
            failed = true
            stopping = false
            return
        }
        let output = (try? String(contentsOf: consoleURL, encoding: .utf8)) ?? ""
        let functionalOutput = output.contains("FIXED_COMMAND_OK") && output.contains("SHARE_MOUNT_OK")
        failed = failed || !functionalOutput
        print("STOP_COMPLETE state=\(machine.state.rawValue) fixedOutput=\(functionalOutput) liveChanges=\(liveChanges)")
        previous = try? Data(contentsOf: markerURL)
        stoppedAt = Date()
        vm = nil
    }
}

timer = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { _ in
    let elapsed = Date().timeIntervalSince(startedAt)
    let current = try? Data(contentsOf: markerURL)
    if let stopped = stoppedAt {
        if current != previous {
            failed = true
            print("POST_STOP_CHANGED")
        }
        previous = current
        stableSamples += 1
        print("POST_STOP_SAMPLE index=\(stableSamples) marker=\(String(data: current ?? Data(), encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? "missing")")
        if Date().timeIntervalSince(stopped) >= 5 {
            print("POST_STOP_STABLE samples=\(stableSamples) seconds=\(Date().timeIntervalSince(stopped))")
            finish(failed ? 20 : 0)
        }
        return
    }
    if let current, current != previous {
        liveChanges += 1
        previous = current
        print("LIVE_MARKER change=\(liveChanges) value=\(String(data: current, encoding: .utf8) ?? "?")")
    }
    if liveChanges >= 3 { stopVM("three-live-changes") }
    if elapsed >= 45 {
        failed = true
        stopVM("operation-timeout")
    }
    if elapsed >= 75 {
        print("LIFECYCLE_TIMEOUT state=\(String(describing: vm?.state.rawValue))")
        finish(21)
    }
    fflush(stdout)
}

vm!.start { result in
    switch result {
    case .success:
        print("START_COMPLETE state=\(vm!.state.rawValue) elapsedSeconds=\(Date().timeIntervalSince(startedAt))")
    case .failure(let error):
        print("START_ERROR \(error) state=\(String(describing: vm?.state.rawValue))")
        vm = nil
        finish(12)
    }
    fflush(stdout)
}
RunLoop.main.run()
```

Create `entitlements.plist`:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>com.apple.security.virtualization</key>
    <true/>
</dict>
</plist>
```

Build and run once:

```sh
chmod +x initrd/probe-init
(cd initrd && find . -print | cpio -o -H newc | gzip -n > ../probe-initramfs.gz)
xcrun swiftc vm.swift -o vm-probe -framework Virtualization
codesign --force --sign - --entitlements entitlements.plist vm-probe
codesign --verify --verbose=2 vm-probe
./vm-probe "$PWD" --validate
/usr/bin/time -l ./vm-probe "$PWD" > lifecycle.log 2> host-time.log
cat lifecycle.log console.log host-time.log
pgrep -x vm-probe
pgrep -x com.apple.Virtualization.VirtualMachine
```

Successful execution exits 0, prints successful stop state 0, and records an unchanged post-stop marker. Both final `pgrep` commands should have no matches/status 1 on a host with no other matching VM workloads. The source includes a 45-second operation deadline and a 75-second fatal lifecycle deadline; only successful stop completion permits the stability-success path. Fatal deadline and stop-error recovery paths were not exercised, and the helper is suitable only for this supervised functional experiment.

## Before Production Integration

- Establish an explicit host-side virtiofs outstanding-operation/drain contract, including filesystem flushes, delayed writes, and completion relative to SDK stop. The marker result alone supports only the measured finite observation.
- Define cleanup evidence for failed or stalled start/stop, helper crashes, and surviving platform service processes. The prototype's 75-second exit path provides bounded failure reporting rather than a verified production cleanup protocol.
- Measure peak and aggregate host VM memory/CPU under representative loads. Guest allocation settings and sparse service RSS samples answer different questions.
- Design authoritative per-invocation filesystem exposure, cancellation ordering, output bounds, and guest-image provenance updates. This fixture probe exposes a whole new directory and runs fixed commands; it provides no general command service.
- Verify transport behavior beyond one-way console output, including bounded input framing, oversized output, and permission failures, before defining a runtime interface.

Production Rust/frontend tests were outside this experiment's surfaces. No permanent test suite, runtime adapter, network service, product feature, or native-process-control experiment was added.
