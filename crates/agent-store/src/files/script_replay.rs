//! UI-only Code Mode artifacts. Never serialize these into model messages.
use super::*;

#[derive(Serialize, Deserialize, Default)]
pub struct ScriptReplay {
    pub source: String,
    pub calls: Vec<ScriptCall>,
}

#[derive(Serialize, Deserialize, Default)]
pub struct ScriptCall {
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
        self.script_replay_by_hash(id, message_hash(result)?)
    }
}
