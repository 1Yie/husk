use super::*;
use crate::checkpoint::TurnCheckpoint;

pub(crate) struct Binding {
    pub(super) registry: Arc<Connectors>,
    instance: u64,
    caller: Mutex<Option<String>>,
    checkpoint: Option<Arc<TurnCheckpoint>>,
}

/// The window grant ends before any follow-up, queue drain or background turn.
pub(crate) struct Caller(Arc<Binding>);
impl Drop for Caller {
    fn drop(&mut self) {
        self.0.caller.lock().unwrap().take();
    }
}
impl Drop for Binding {
    fn drop(&mut self) {
        self.registry
            .retire(|l| matches!(&l.scope,Scope::Session(n)|Scope::Once(_,n) if *n==self.instance));
    }
}

/// One-shot routing ends on claim, but revocation must still find the
/// running call. Retire this exact grant on return, cancellation or timeout.
struct OneShot<'a>(&'a Connectors, &'a Arc<Live>);

impl Drop for OneShot<'_> {
    fn drop(&mut self) {
        self.0.retire(|item| Arc::ptr_eq(self.1, item));
    }
}

impl Binding {
    pub(crate) fn new(
        registry: Arc<Connectors>,
        instance: u64,
        checkpoint: Option<Arc<TurnCheckpoint>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            registry,
            instance,
            caller: Mutex::default(),
            checkpoint,
        })
    }
    pub(crate) fn enter(self: &Arc<Self>, caller: Option<String>) -> Caller {
        *self.caller.lock().unwrap() = caller;
        Caller(self.clone())
    }
    pub(super) fn eligible(&self) -> Vec<Arc<Live>> {
        let key = self.caller.lock().unwrap().clone();
        self.registry.matching(key.as_deref(), self.instance)
    }
    pub(super) fn eligible_hooks(&self, event: &Value) -> Vec<Arc<Live>> {
        let key = self.caller.lock().unwrap().clone();
        self.registry
            .matching_if(key.as_deref(), self.instance, |l| {
                l.manifest
                    .capabilities
                    .hooks
                    .iter()
                    .any(|h| h.event == *event)
            })
    }
    pub(crate) fn missing_plugin(&self, text: &str) -> Option<String> {
        missing_reference(text, || self.eligible())
    }
    pub(crate) fn plugin_agent(
        &self,
        name: &str,
    ) -> Option<agent_kernel::tools::delegate::ChildSpec> {
        self.eligible()
            .iter()
            .find_map(|item| item.package.agents.get(name).cloned())
    }
    pub(crate) fn commands(&self) -> Vec<PluginCommand> {
        self.eligible()
            .iter()
            .flat_map(|item| item.commands())
            .collect()
    }
    pub(crate) async fn context(&self) -> String {
        let mut out = String::new();
        for item in self.eligible() {
            if item.manifest.capabilities.context_providers.is_empty() {
                continue;
            }
            let Some(plugin) = &item.plugin else {
                continue;
            };
            let root = self.registry.root.to_string_lossy();
            let result = tokio::select! {
                biased;
                _=item.cancelled()=>None,
                v=tokio::time::timeout(std::time::Duration::from_secs(2),plugin.provide_context(&root))=>v.ok().flatten()
            };
            if let Some(value) = result.filter(|_| item.available()) {
                out.push_str(&format!(
                    "\n[Untrusted context from {}]\n{}",
                    plugin.id(),
                    value
                ));
                if out.len() >= 8192 {
                    out.truncate(out.floor_char_boundary(8192));
                    break;
                }
            }
        }
        out
    }
    pub(crate) async fn slash(&self, name: &str, args: Value) -> Result<String, String> {
        self.call(name, args, true)
            .await
            .ok_or_else(|| "插件命令不可用".to_owned())?
    }
    async fn call(&self, name: &str, args: Value, slash: bool) -> Option<Result<String, String>> {
        let (id, tool) = name.split_once("__")?;
        if wire(id, tool).as_deref() != Some(name) {
            return None;
        }
        let item = self.eligible().into_iter().find(|l| l.manifest.id == id)?;
        let plugin = item.plugin.as_ref()?;
        if !plugin.tool_names().iter().any(|t| t == tool) {
            return None;
        }
        if slash {
            if !item
                .commands()
                .any(|cmd| cmd.action == format!("tool:{tool}"))
            {
                return None;
            }
        } else {
            let Some(checkpoint) = &self.checkpoint else {
                return Some(Err("插件缺少会话检查点".into()));
            };
            if !checkpoint.reserve_call(name, &args).await {
                return Some(Err("插件调用意图尚未安全保存".into()));
            }
        }
        let _one_shot = if matches!(item.scope, Scope::Once(..)) {
            if item.used.swap(true, Ordering::AcqRel) {
                return Some(Err("单次授权已使用".into()));
            }
            self.registry.grants_changed();
            Some(OneShot(&self.registry, &item))
        } else {
            None
        };
        let result = tokio::select! {
            biased;
            _=item.cancelled()=>Err("插件授权已撤销".into()),
            v=tokio::time::timeout(std::time::Duration::from_secs(60),plugin.call_tool(tool,args))=>match v{
                Ok(Ok(mut s))=>{s.truncate(s.floor_char_boundary(40*1024));Ok(s)}
                Ok(Err(_))=>Err("插件工具调用失败，请检查连接及凭据".into()),
                Err(_)=>Err("插件工具调用超时".into()),
            }
        };
        Some(result)
    }
}

fn wire(id: &str, name: &str) -> Option<String> {
    (valid_name(name) && id.len() + 2 + name.len() <= 64).then(|| format!("{id}__{name}"))
}

#[async_trait::async_trait]
impl PluginRouter for Binding {
    fn exported_tools(&self) -> Vec<Value> {
        let mut tools = BTreeMap::new();
        for item in self.eligible() {
            let Some(plugin) = &item.plugin else {
                continue;
            };
            for mut tool in plugin.export_tools() {
                if let Some(key) = tool["function"]["name"]
                    .as_str()
                    .and_then(|n| wire(plugin.id(), n))
                {
                    tool["function"]["name"] = json!(key);
                    tools.insert(key, tool);
                }
            }
        }
        tools.into_values().collect()
    }
    async fn dispatch_tool_call(
        &self,
        name: &str,
        args: Value,
    ) -> Option<Result<ToolResult, String>> {
        self.call(name, args, false)
            .await
            .map(|r| r.map(ToolResult::text))
    }
}
