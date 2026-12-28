//! Managed WASI-P1 commands must stop when their grant or caller goes away.
//! The signed macOS Core uses Pulley without an executable memory entitlement.
//! Pipe contract adapted from korei-ext agent-plugin (MIT, see https://github.com/1Yie/korei-ext/blob/main/LICENSE).
use agent_plugin::{Plugin, PluginManifest};
use anyhow::{anyhow, ensure, Context, Result};
use serde_json::{json, Value};
use std::io::Read;
use tokio::io::{AsyncRead, AsyncWrite};
use wasmtime::{
    Config, Engine, InstancePre, Linker, Module, Store, StoreLimits, StoreLimitsBuilder,
};
use wasmtime_wasi::cli::{IsTerminal, StdinStream, StdoutStream};
use wasmtime_wasi::p1::{self, WasiP1Ctx};
use wasmtime_wasi::p2::pipe::{MemoryInputPipe, MemoryOutputPipe};
use wasmtime_wasi::WasiCtxBuilder;

const PIPE_CAP: usize = 64 * 1024;
const FUEL: u64 = 10_000_000;

struct Input(MemoryInputPipe);
impl IsTerminal for Input {
    fn is_terminal(&self) -> bool {
        false
    }
}
impl StdinStream for Input {
    fn async_stream(&self) -> Box<dyn AsyncRead + Send + Sync> {
        Box::new(self.0.clone())
    }
}

struct Output(MemoryOutputPipe);
impl IsTerminal for Output {
    fn is_terminal(&self) -> bool {
        false
    }
}
impl StdoutStream for Output {
    fn async_stream(&self) -> Box<dyn AsyncWrite + Send + Sync> {
        Box::new(self.0.clone())
    }
}

struct Guest {
    wasi: WasiP1Ctx,
    limits: StoreLimits,
}

pub(super) struct WasmPlugin {
    manifest: PluginManifest,
    pre: InstancePre<Guest>,
}

impl WasmPlugin {
    pub(super) fn load(manifest: PluginManifest) -> Result<Self> {
        let path = manifest
            .entry
            .as_ref()
            .and_then(Value::as_str)
            .context("Missing WASI module")?;
        let path = std::path::Path::new(path);
        ensure!(
            path.is_absolute() && path.starts_with(&manifest.dir),
            "Unvalidated module"
        );
        let mut config = Config::new();
        #[cfg(target_os = "macos")]
        config
            .target("pulley64")
            .map_err(|e| anyhow!("Pulley target: {e}"))?;
        config.consume_fuel(true);
        let engine = Engine::new(&config).map_err(|e| anyhow!("WASI engine: {e}"))?;
        let mut bytes = Vec::new();
        husk_private_fs::read_file(path)?
            .take(super::identity::MAX_ENTRY_BYTES + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= super::identity::MAX_ENTRY_BYTES,
            "WASI module too large"
        );
        let module = Module::new(&engine, &bytes).map_err(|e| anyhow!("WASI module: {e}"))?;
        let mut linker = Linker::<Guest>::new(&engine);
        p1::add_to_linker_async(&mut linker, |guest| &mut guest.wasi)
            .map_err(|e| anyhow!("WASI linker: {e}"))?;
        let pre = linker
            .instantiate_pre(&module)
            .map_err(|e| anyhow!("WASI imports: {e}"))?;
        Ok(Self { manifest, pre })
    }
}

#[async_trait::async_trait]
impl Plugin for WasmPlugin {
    fn id(&self) -> &str {
        &self.manifest.id
    }

    fn export_tools(&self) -> Vec<Value> {
        self.manifest
            .capabilities
            .tools
            .iter()
            .map(|t| {
                json!({
                    "type":"function", "function":{
                        "name":t.name, "description":t.description, "parameters":t.parameters
                    }
                })
            })
            .collect()
    }

    async fn call_tool(&self, name: &str, args: Value) -> Result<String> {
        let input = serde_json::to_vec(&json!({"tool":name, "args":args}))?;
        // Keep the guest in this future. Dropping a spawn_blocking handle
        // leaves poll_oneoff running into actor and runtime shutdown.
        run(&self.pre, input).await
    }
}

async fn run(pre: &InstancePre<Guest>, input: Vec<u8>) -> Result<String> {
    // A fresh context on every call. No preopens, credentials, environment,
    // socket permissions or inherited descriptors from the desktop or Core.
    let out = MemoryOutputPipe::new(PIPE_CAP);
    let wasi = WasiCtxBuilder::new()
        .allow_blocking_current_thread(false)
        .stdin(Input(MemoryInputPipe::new(input)))
        .stdout(Output(out.clone()))
        .stderr(Output(MemoryOutputPipe::new(PIPE_CAP)))
        .build_p1();
    let limits = StoreLimitsBuilder::new()
        .memory_size(256 * 1024 * 1024)
        .table_elements(100_000)
        .memories(1)
        .tables(8)
        .build();
    let mut store = Store::new(pre.module().engine(), Guest { wasi, limits });
    store.limiter(|guest| &mut guest.limits);
    store
        .set_fuel(FUEL)
        .map_err(|e| anyhow!("WASI fuel: {e}"))?;
    // Yield during CPU-bound guest code as well as asynchronous host calls.
    store
        .fuel_async_yield_interval(Some(50_000))
        .map_err(|e| anyhow!("WASI scheduling: {e}"))?;
    let instance = pre
        .instantiate_async(&mut store)
        .await
        .map_err(|e| anyhow!("WASI instance: {e}"))?;
    let start = instance
        .get_typed_func::<(), ()>(&mut store, "_start")
        .map_err(|e| anyhow!("WASI entry: {e}"))?;
    if let Err(error) = start.call_async(&mut store, ()).await {
        // WASI represents even a successful explicit exit as a trap.
        if !matches!(
            error.downcast_ref::<wasmtime_wasi::I32Exit>(),
            Some(wasmtime_wasi::I32Exit(0))
        ) {
            return Err(anyhow!("WASI command: {error:#}"));
        }
    }
    let text = String::from_utf8_lossy(&out.contents()).into_owned();
    if let Ok(value) = serde_json::from_str::<Value>(text.trim()) {
        if let Some(ok) = value["ok"].as_str() {
            return Ok(ok.to_owned());
        }
        ensure!(
            !value["error"].is_string(),
            "WASI command returned an error"
        );
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(wat: &str) -> WasmPlugin {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().canonicalize().unwrap();
        let file = dir.join("tool.wasm");
        std::fs::write(&file, wat).unwrap();
        let mut manifest: PluginManifest = serde_json::from_value(json!({
            "id":"fixture","name":"fixture","kind":"wasm","entry":file
        }))
        .unwrap();
        manifest.dir = dir;
        WasmPlugin::load(manifest).unwrap()
    }

    #[tokio::test]
    async fn wasi_limits_apply_to_each_new_instance() {
        let plugin = load(
            r#"(module
            (memory (export "memory") 1)
            (func (export "_start")
                (if (i32.ne (memory.size) (i32.const 1)) (then unreachable))
                (if (i32.ne (memory.grow (i32.const 1)) (i32.const 1)) (then unreachable))
                (if (i32.ne (memory.grow (i32.const 4095)) (i32.const -1)) (then unreachable))))"#,
        );
        for _ in 0..2 {
            assert_eq!(plugin.call_tool("test", Value::Null).await.unwrap(), "");
        }
    }

    #[tokio::test]
    async fn wasi_accepts_only_successful_process_exit() {
        for status in [0, 17] {
            let plugin = load(&format!(
                r#"(module
                (import "wasi_snapshot_preview1" "proc_exit" (func $exit (param i32)))
                (memory (export "memory") 1)
                (func (export "_start") (call $exit (i32.const {status}))))"#
            ));
            let result = plugin.call_tool("test", Value::Null).await;
            assert_eq!(result.is_ok(), status == 0, "{result:?}");
        }
    }

    #[test]
    fn wasi_timer_cancellation_frees_the_actor_runtime() {
        use std::time::Duration;
        let plugin = load(
            r#"(module
            (import "wasi_snapshot_preview1" "poll_oneoff"
                (func $poll (param i32 i32 i32 i32) (result i32)))
            (memory (export "memory") 1)
            (func (export "_start")
                (i32.store (i32.const 16) (i32.const 1))
                (i64.store (i32.const 24) (i64.const 5000000000))
                (if (call $poll (i32.const 0) (i32.const 64) (i32.const 1) (i32.const 100))
                    (then unreachable))))"#,
        );
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        runtime.block_on(async {
            let command = plugin.call_tool("test", Value::Null);
            assert!(tokio::time::timeout(Duration::from_millis(100), command)
                .await
                .is_err());
            // A detached synchronous call would keep the sole blocking slot
            // until the guest timer expires, and panic during actor shutdown.
            tokio::time::timeout(Duration::from_secs(2), tokio::task::spawn_blocking(|| {}))
                .await
                .expect("revoked guest is still running")
                .unwrap();
        });
    }

    #[tokio::test]
    async fn wasi_stops_unbounded_guest_work() {
        let plugin = load(r#"(module (func (export "_start") (loop br 0)))"#);
        let error = plugin.call_tool("test", Value::Null).await.unwrap_err();
        assert!(error.to_string().contains("fuel"), "{error}");
    }
}
