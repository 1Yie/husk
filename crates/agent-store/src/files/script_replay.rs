//! UI-only tool trees. Never serialize these into model messages.
use super::*;

#[derive(Serialize, Deserialize, Default)]
pub struct ScriptReplay {
    #[serde(default)]
    pub tool: String,
    pub source: String,
    pub calls: Vec<ScriptCall>,
}

#[derive(Serialize, Deserialize, Default)]
pub struct ScriptCall {
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub child_id: Option<u64>,
    pub id: String,
    pub name: String,
    pub args: String,
    pub content: String,
    pub ok: bool,
    pub ui_type: Option<String>,
    pub started_at: i64,
    pub ts: Option<i64>,
}

impl ScriptReplay {
    // A successful write remains a change even if the script subsequently failed.
    pub(super) fn append_rows(self, rows: &mut Vec<ToolRow>, index: usize, tools: &[&str]) {
        for call in self.calls {
            if call.ok && tools.contains(&call.name.as_str()) {
                rows.push(ToolRow {
                    index,
                    tool: call.name,
                    args: call.args,
                    content: call.content,
                    is_error: false,
                });
            }
        }
    }
}

impl SessionStore {
    // Result identity includes its timestamp, output and call id. A retry can
    // reuse an id, and history indices move during compaction and pagination.
    fn replay_path(&self, id: i64, hash: u64) -> PathBuf {
        self.state_path(id, &format!("script-v1-{hash:016x}"))
    }

    pub(super) fn script_replay_by_hash(
        &self,
        id: i64,
        hash: u64,
    ) -> std::io::Result<Option<ScriptReplay>> {
        read_json(&self.replay_path(id, hash))
    }

    pub fn save_script_replay(
        &self,
        id: i64,
        result: &ChatMessage,
        replay: &ScriptReplay,
    ) -> std::io::Result<()> {
        let path = self.replay_path(id, message_hash(result)?);
        self.transaction(id, |_| atomic_json(&path, replay))
    }

    pub fn script_replay(
        &self,
        id: i64,
        result: &ChatMessage,
    ) -> std::io::Result<Option<ScriptReplay>> {
        if result.tool_call_id.is_none()
            || !result.content.as_deref().is_some_and(|s| {
                s.starts_with("Script completed\nWall time:")
                    || s.starts_with("Script failed\nWall time:")
            })
        {
            return Ok(None);
        }
        self.display_replay(id, result)
    }

    // Only look up sidecars for tools that can own an invocation tree.
    pub fn display_records<'a>(
        &'a self,
        id: i64,
        history: &'a [ChatMessage],
    ) -> impl Iterator<Item = (&'a ChatMessage, std::io::Result<Option<ScriptReplay>>)> + 'a {
        let containers: std::collections::HashSet<_> = history
            .iter()
            .flat_map(|m| m.tool_calls.iter().flatten())
            .filter(|c| matches!(c.name.as_str(), "batch_execute" | "delegate"))
            .map(|c| c.id.as_str())
            .collect();
        history.iter().map(move |row| {
            let record = if row
                .tool_call_id
                .as_deref()
                .is_some_and(|key| containers.contains(key))
            {
                self.display_replay(id, row)
            } else {
                self.script_replay(id, row)
            };
            (row, record)
        })
    }

    pub fn display_replay(
        &self,
        id: i64,
        result: &ChatMessage,
    ) -> std::io::Result<Option<ScriptReplay>> {
        self.script_replay_by_hash(id, message_hash(result)?)
    }
}
