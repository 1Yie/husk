//! Keep the newest complete rows of a single checked snapshot. A row count
//! alone is not a byte limit, particularly with tool replay data and JSON
//! escaping. The smaller of the two clients accepts 16 MiB including metadata.
use super::SessionManager;
use husk_llm::ChatMessage;
use husk_store::{counts_as_turn, HistoryPageSnapshot, SessionStore};
use std::io::{self, Write};

const PAGE_TARGET: usize = 8 * 1024 * 1024;

struct Bytes(usize);
pub(super) fn encoded_size(value: &impl serde::Serialize) -> io::Result<usize> {
    let mut bytes = Bytes(0);
    serde_json::to_writer(&mut bytes, value)?;
    Ok(bytes.0)
}

impl Write for Bytes {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 += bytes.len();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

// A hard frame limit is enforced separately on the final envelope. Keep at
// least the last row (or tool group), even when it exceeds the page target.
// Returning an empty non-terminal page would stall the client's cursor.
fn suffix_start<T: serde::Serialize>(
    rows: &[ChatMessage],
    rendered: &[T],
    target: usize,
) -> io::Result<usize> {
    debug_assert_eq!(rows.len(), rendered.len());
    let mut bytes = 2; // []
    let mut start = rows.len();
    let mut required = start;
    for (i, value) in rendered.iter().enumerate().rev() {
        bytes += usize::from(i + 1 < rows.len()) + encoded_size(value)?;
        if bytes > target && start < rows.len() {
            break;
        }
        // A result can share an issuer with other results. Do not accept a
        // cut inside the group, and never match a reused id in a prior turn.
        if let Some(id) = rows[i].tool_call_id.as_ref() {
            if let Some(at) = (0..i)
                .rev()
                .take_while(|&at| !counts_as_turn(&rows[at]))
                .find(|&at| rows[at].tool_calls.iter().flatten().any(|c| &c.id == id))
            {
                required = required.min(at);
            }
        }
        if i <= required {
            start = i;
        }
    }
    Ok(start)
}

fn offset_before(rows: &[ChatMessage], start: usize) -> usize {
    rows[..start].iter().filter(|m| counts_as_turn(m)).count()
}

pub(super) fn trim_display(
    rows: &[ChatMessage],
    rendered: &mut Vec<serde_json::Value>,
) -> io::Result<usize> {
    let start = suffix_start(rows, rendered, PAGE_TARGET)?;
    rendered.drain(..start);
    Ok(offset_before(rows, start))
}

impl SessionManager {
    pub fn raw_snapshot(
        store: &SessionStore,
        id: i64,
        before: Option<usize>,
        count: usize,
        anchor: Option<(usize, &str)>,
    ) -> io::Result<HistoryPageSnapshot> {
        let mut page = store.load_history_page_checked(id, before, count, anchor)?;
        let start = suffix_start(&page.history, &page.history, PAGE_TARGET)?;
        page.turn_offset += offset_before(&page.history, start);
        page.history.drain(..start);
        // The anchor identifies the prefix at the unchanged end of the page.
        Ok(page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use husk_llm::ToolCall;

    #[test]
    fn byte_boundary_counts_escapes_and_display_only_artifacts() {
        let rows = [
            ChatMessage::user("prompt"),
            ChatMessage::user_steer("adjust"),
            ChatMessage::assistant("\n\"\\"),
        ];
        let mut view = rows
            .iter()
            .map(|m| serde_json::to_value(m).unwrap())
            .collect::<Vec<_>>();
        let exact = serde_json::to_vec(&view).unwrap().len();
        assert_eq!(suffix_start(&rows, &view, exact).unwrap(), 0);
        assert_eq!(suffix_start(&rows, &view, exact - 1).unwrap(), 1);
        view[1]["script_replay"] = serde_json::json!({"source": "λ".repeat(exact)});
        let start = suffix_start(&rows, &view, exact).unwrap();
        assert_eq!(start, 2);
        assert_eq!(offset_before(&rows, start), 1);
        assert_eq!(suffix_start(&rows, &view, 0).unwrap(), 2);
        assert_eq!(suffix_start(&[], &view[..0], 0).unwrap(), 0);
    }

    #[test]
    fn byte_boundary_keeps_the_issuer_and_all_results_or_defers_the_group() {
        let mut ask = ChatMessage::assistant("reading");
        ask.tool_calls = Some(
            ["a", "b"]
                .map(|id| ToolCall {
                    id: id.into(),
                    name: "read".into(),
                    arguments: "{}".into(),
                })
                .into(),
        );
        let rows = [
            ChatMessage::user("prompt"),
            ask,
            ChatMessage::tool_result("a", "first"),
            ChatMessage::tool_result("b", "second"),
            ChatMessage::assistant("answer"),
        ];
        let mid = serde_json::to_vec(&rows[2..]).unwrap().len();
        assert_eq!(suffix_start(&rows, &rows, mid).unwrap(), 4);
        assert_eq!(suffix_start(&rows[..4], &rows[..4], 1).unwrap(), 1);
        let exact = serde_json::to_vec(&rows[1..]).unwrap().len();
        assert_eq!(suffix_start(&rows, &rows, exact).unwrap(), 1);
    }
}
