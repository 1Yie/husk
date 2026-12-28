//! File changes and subagent cards can run to hundreds of megabytes across
//! a session. Continue at the first unreturned visible position. A single
//! source row and its nested script changes always land on the same page.
use husk_store::SessionStore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const SOURCE_ROWS: usize = 32;
const TARGET: usize = 8 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    from: usize,
    snapshot: String,
}

pub(super) fn read(
    store: &SessionStore,
    root: &str,
    id: i64,
    op: &str,
    tools: &[&str],
    input: &Value,
) -> Result<Value, String> {
    let cursor = input
        .get("cursor")
        .map(|v| serde_json::from_value::<Cursor>(v.clone()))
        .transpose()
        .map_err(|_| "无效的工具记录游标")?;
    let start = cursor.as_ref().map_or(0, |c| c.from);
    let changes = op == "changes_feed";
    let page = store
        .tool_feed_page(id, tools, changes, start, SOURCE_ROWS)
        .map_err(|e| e.to_string())?;
    // The cursor detects an inconsistent splice. It grants no access; every
    // page goes through the normal workspace and session checks.
    let cursor_for = |from| {
        let scope = json!([root, id, op, tools, page.revision, from]);
        Cursor {
            from,
            snapshot: Sha256::digest(scope.to_string().as_bytes())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
        }
    };
    if cursor.is_some_and(|c| c.from == 0 || c.snapshot != cursor_for(start).snapshot) {
        return Err("工具记录已变化，请刷新会话".into());
    }
    let mut next = page.next;
    let mut size = 2;
    let mut rows = Vec::new();
    let mut position = None;
    let mut scratch = Vec::new();
    for row in page.rows {
        if changes && row.is_error {
            continue;
        }
        let mut value = json!({"tool": row.tool, "args": row.args, "content": row.content});
        if !changes {
            value["is_error"] = row.is_error.into();
            value["index"] = row.index.into();
        }
        scratch.clear();
        serde_json::to_writer(&mut scratch, &value).map_err(|e| e.to_string())?;
        size += scratch.len() + usize::from(!rows.is_empty());
        if size > TARGET && position.is_some_and(|at| at != row.index) {
            next = Some(row.index);
            break;
        }
        position = Some(row.index);
        rows.push(value);
    }
    let mut reply = json!({"next_cursor":next.map(cursor_for)});
    reply["rows"] = Value::Array(rows);
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    use husk_llm::{ChatMessage, ToolCall};

    #[test]
    fn a_feed_cursor_never_splices_different_filters_targets_or_history() {
        let temp = tempfile::tempdir().unwrap();
        let db = husk_store::SessionDatabase::open(&temp.path().join("logs")).unwrap();
        let store = SessionStore::open_with(temp.path(), db).unwrap();
        let mut messages = vec![ChatMessage::user("request")];
        for i in 0..=SOURCE_ROWS {
            let id = format!("c{i}");
            let mut call = ChatMessage::assistant("reading");
            call.tool_calls = Some(vec![ToolCall {
                id: id.clone(),
                name: "read".into(),
                arguments: "{}".into(),
            }]);
            messages.extend([call, ChatMessage::tool_result(id, format!("out{i}"))]);
        }
        for id in [1, 2] {
            store.snapshot(id, &messages).unwrap();
        }
        let feed = |args: &Value| read(&store, "/a", 1, "tool_rows_feed", &["read"], args);
        let first = feed(&json!({})).unwrap();
        assert_eq!(first["rows"].as_array().unwrap().len(), SOURCE_ROWS);
        assert_eq!(
            first["rows"][0],
            json!({
                "tool":"read","args":"{}","content":"out0","index":2,"is_error":false
            })
        );
        let changes = read(&store, "/a", 1, "changes_feed", &["read"], &json!({})).unwrap();
        assert_eq!(
            changes["rows"][0],
            json!({"tool":"read","args":"{}","content":"out0"})
        );
        let args = json!({"cursor":first["next_cursor"]});
        let last = feed(&args).unwrap();
        assert_eq!(last["rows"][0]["index"], 2 * (SOURCE_ROWS + 1));
        assert!(last["next_cursor"].is_null());
        for (root, id, op, name) in [
            ("/b", 1, "tool_rows_feed", "read"),
            ("/a", 2, "tool_rows_feed", "read"),
            ("/a", 1, "changes_feed", "read"),
            ("/a", 1, "tool_rows_feed", "write"),
        ] {
            assert!(read(&store, root, id, op, &[name], &args).is_err());
        }
        let mut modified = args.clone();
        modified["cursor"]["from"] = 1.into();
        assert!(feed(&modified).is_err());
        messages[0] = ChatMessage::user("replaced");
        store.snapshot(1, &messages).unwrap();
        assert!(feed(&args).is_err());
    }
}
