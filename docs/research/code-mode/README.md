# Code Mode Research

Question: How can Husk support programmatic JavaScript tool orchestration while preserving the kernel's authority, approvals, sandbox boundaries, cancellation, and auditability?

Conclusion: The existing tool registry is reusable, but its dispatch method is not a complete policy gateway. A shared kernel invocation path is required. The investigated sandbox implementations do not provide universal copy-on-write execution; the design must explicitly resolve this capability gap before claiming the requested security guarantees.

## Reports

- [2026-11-12-execution-and-security](./2026-11-12-execution-and-security.md): execution ownership, reusable interfaces, security gaps, and integration gates.
- [2026-11-12-javascript-runtime](./2026-11-12-javascript-runtime.md): JavaScript engine comparison, isolation layers, and prototype acceptance.
- [2026-11-13-macos-tool-process-owner](./2026-11-13-macos-tool-process-owner.md): native fork escape evidence, owner cleanup/resource limits, and safe decision paths.
- [2026-11-13-macos-vm-prototype](./2026-11-13-macos-vm-prototype.md): single-VM Linux boot, console output, fixture sharing, completed stop, measured marker stability, and remaining host-I/O drain questions.
- [2026-11-13-macos-vm-io-lifecycle](./2026-11-13-macos-vm-io-lifecycle.md): stop, cancellation, timeout and validation-error observations; object release, launchd service attribution, and the unverified Host-I/O completion boundary.
