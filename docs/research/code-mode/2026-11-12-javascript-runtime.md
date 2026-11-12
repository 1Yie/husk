# JavaScript Runtime Selection

Investigation date: 2026-11-12.

The comparison uses published source, official documentation, release metadata, and CI configuration. No candidate was compiled or benchmarked during this investigation. Binary size, peak RSS, interruption latency, and platform behavior remain prototype measurements.

## Candidates

| Criterion | rquickjs 0.14.0 / QuickJS-NG | Boa 0.22.0 | deno_core 0.413.0 / V8 |
| --- | --- | --- | --- |
| Rust integration | Rust wrapper over a bundled C engine | Rust implementation | Runtime, event loop, extensions, and native engine integration |
| Promise and async | Promise support and optional Rust-future integration | Promise/job executor support; async evaluation APIs | Promise/event loop/op integration |
| Execution ownership | Per-runtime ownership; host futures and JS jobs require coordinated driving | Context and job executor with explicit ownership | Isolate affinity; host event loop and termination handle |
| JS memory control | Runtime memory limit with the default allocator | No public hard per-VM heap cap established by the investigation | Heap limits and near-limit callbacks; not a whole-process memory limit |
| Interruption | Engine interrupt handler and stack limit | Runtime limits and async evaluation budgets; callback execution needs adversarial testing | Isolate termination; native operations need separate cancellation |
| Default host surface | Core engine; avoid loader, filesystem, and Node-like extensions | Default context may install a current-directory module loader | Core ops and globals require substantial minimization |
| Build footprint | Small-engine candidate; bundled C compilation | Pure-Rust candidate with a substantial dependency graph | Native engine/build artifacts; distribution cost needs measurement |
| Platform evidence | Official CI covers macOS, Linux, and Windows variants | Cross-platform Rust implementation and upstream CI | Backend-specific native builds; exact supported artifact matrix must be checked |
| License | MIT wrapper and upstream engine licensing | MIT or Unlicense | MIT runtime plus engine and third-party licenses |
| Maintenance evidence | Versioned release and active official repository/CI | Versioned release and active official repository/CI | Versioned release and active official repository/CI |

These are separate runtime contexts, not OS security boundaries. An engine exploit, native allocation failure, or process-wide abort requires containment beyond an ordinary JS context.

## Source Findings That Affect Configuration

### rquickjs

The published `rquickjs-core` source, `src/runtime/raw.rs:284–292`, states that `set_memory_limit` is a no-op with a custom allocator, including the `rust-alloc` or `allocator` features. The prototype should retain the default allocator and verify the resolved Cargo feature graph.

The same file at lines 295–307 implements the stack limit. Zero disables it; values above 16 MiB are treated as zero. Configuration must validate bounds before invoking this API.

Lines 431–466 implement the interrupt handler. The prototype must test loops, recursive calls, Promise chains, and expensive native operations rather than extrapolating one loop test to all interruption behavior.

### Boa

The published `boa_engine` source, `src/context/mod.rs:1215–1221`, installs `SimpleModuleLoader::new(Path::new("."))` when no loader is supplied and initialization succeeds. A constrained host must explicitly supply an idle/denying loader.

The investigation found async evaluation budgets and job-executor cancellation, but did not establish a hard per-runtime heap cap. Job-level cancellation alone also needs testing against a synchronous callback that never returns.

### deno_core

The published `ops_builtin.rs:47–155` registers `op_panic`, whose implementation calls Rust `panic!`. Husk's release profile uses `panic = "abort"`. Default core ops therefore require a deliberate deny-by-default design; a generic deno_core bootstrap cannot be assumed safe for untrusted code in the desktop process.

Version 0.413.0 declares `deno_v8` and also has an optional QuickJS backend. Older assumptions about its dependency graph and backend behavior cannot be used for this version. Bare V8 and deno_core expose different host surfaces.

## Recommendation

Prototype rquickjs first, with no module loader or host filesystem/network globals, a default allocator, explicit JS memory and stack caps, a monotonic deadline, and an interrupt flag.

Use three independently verified boundaries:

1. **Restricted VM:** only JSON-compatible tool bridge functions, bounded console output, and structured return values.
2. **Worker process:** a kernel-controlled lifetime, bounded IPC, a sanitized environment, and termination on cancellation, deadline, protocol violation, or resource failure.
3. **OS sandbox:** use existing sandbox interfaces and reject launch when the required isolation is unavailable. The current Windows Job and none backends are insufficient for a filesystem/network-isolated worker.

The worker holds no registry, approval authority, workspace handles, model credentials, or direct Rust service objects. Tool invocation remains in the trusted parent kernel. The parent treats every worker message as untrusted input.

Keeping the VM in-process would reduce IPC and packaging work, but would make native engine crashes and process-wide aborts desktop failures. Boa remains a candidate if a pure-Rust engine is required, subject to a proven memory and interruption boundary. deno_core requires more default-host-surface and distribution work than the requested minimal JavaScript environment.

## Prototype Gates

Before production selection:

- Compile the minimal rquickjs feature set; inspect transitive features and native linkage.
- Execute arithmetic, structured return values, async/await, Promise.all, and catchable independent tool errors.
- Deny local imports, filesystem, network, environment variables, process creation, and Node/Deno host globals.
- Test loops, recursion, allocation exhaustion, Promise flooding, abandoned promises, unhandled rejection, and cancellation during pending host work.
- Bound source, messages, active and total tool requests, console output, and returned values on both sides of IPC.
- Confirm that a killed worker cannot execute a late tool request or commit a pending staged write.
- Exercise platform sandbox refusal paths and verify available target compilation.
- Measure cold start, warm execution, IPC overhead, RSS, concurrency, and binary-size increment with named commands and release/debug profiles.

Only measured results should decide the final dependency and launch configuration. The request's same-task comparison against traditional tool calling belongs in a later benchmark with the same tool implementations, inputs, and outputs.

## Primary Sources

Retrieved on 2026-11-12:

- [rquickjs 0.14.0](https://crates.io/crates/rquickjs/0.14.0), [official source and CI](https://github.com/DelSkayn/rquickjs), and [published rquickjs-core source](https://crates.io/api/v1/crates/rquickjs-core/0.14.0/download).
- [Boa 0.22.0](https://crates.io/crates/boa_engine/0.22.0), [official source and CI](https://github.com/boa-dev/boa), and [published engine source](https://crates.io/api/v1/crates/boa_engine/0.22.0/download).
- [deno_core 0.413.0](https://crates.io/crates/deno_core/0.413.0), [official source and CI](https://github.com/denoland/deno_core), and [published source](https://crates.io/api/v1/crates/deno_core/0.413.0/download).
- Husk `Cargo.toml`: the workspace prohibits C/C++ dynamic dependencies; the pure-Rust comment specifically applies to agent-context. The release panic policy is also declared there.
