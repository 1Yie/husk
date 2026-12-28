use super::*;

/// Header counts follow the CURRENT history: assistant rows are model
/// runs, tool rows are task steps; notices and user rows count as neither.
#[test]
fn history_counts_tally_assistant_and_tool_rows() {
    let history = vec![
        ChatMessage::system("sys"),
        ChatMessage::user("go"),
        ChatMessage::assistant("calling"),
        ChatMessage::tool_result("c1", "ok"),
        ChatMessage::tool_result("c2", "ok"),
        ChatMessage::assistant("done"),
        ChatMessage::notice("note"),
    ];
    assert_eq!(history_counts(&history), (2, 2));
    assert_eq!(history_counts(&history[..2]), (0, 0));
}

/// An all-zero Usage is not a measurement and must not replace the last
/// real meter; any non-zero field (cache write included) is.
#[test]
fn all_zero_usage_is_not_a_reading() {
    assert_eq!(measured_usage(None, 0), None);
    assert_eq!(measured_usage(Some((0, 0, 0)), 0), None);
    assert_eq!(measured_usage(Some((0, 0, 0)), 5), Some((0, 0, 0, 5)));
    assert_eq!(measured_usage(Some((10, 2, 8)), 0), Some((10, 2, 8, 0)));
}

/// Parent and child bases share the host tools; the child only differs by
/// the parent's restricted capabilities. Guards against a host tool landing
/// in one registry and not the other.
#[test]
fn base_registries_carry_the_same_host_tools() {
    let (full, child) = base_registries();
    for spec in host_tools() {
        assert!(
            full.spec(spec.name).is_some(),
            "{} missing in parent",
            spec.name
        );
        if spec.name != "computer" && spec.class != ToolClass::HumanInteraction {
            assert!(
                child.spec(spec.name).is_some(),
                "{} missing in child",
                spec.name
            );
        }
    }
    for stripped in ["delegate", "remember", "computer"] {
        assert!(full.spec(stripped).is_some());
        assert!(
            child.spec(stripped).is_none(),
            "child must not hold {stripped}"
        );
    }
}

#[test]
fn v3_contract_contains_no_session_inputs() {
    assert!(!SYSTEM_PROMPT_TEMPLATE.contains("{{"));
    assert!(!SYSTEM_PROMPT_TEMPLATE.contains("<!--"));
    assert!(SYSTEM_PROMPT_TEMPLATE.contains("Authority and access"));
    assert!(SYSTEM_PROMPT_TEMPLATE.contains("read-only"));
    assert!(SYSTEM_PROMPT_TEMPLATE.contains("only with evidence"));
}

/// Catalog refreshes must not depend on the previous wording.
#[test]
fn rewrites_regions_by_marker_not_by_content() {
    let prompt = "a\n<!-- mode -->\nMode: build — old wording\n<!-- /mode -->\nb";
    let out = replace_block(prompt, "mode", "Mode: plan — new");
    assert!(out.contains("Mode: plan — new"), "{out}");
    assert!(!out.contains("old wording"), "{out}");
    assert!(out.starts_with("a\n<!-- mode -->"), "{out}");
    assert!(out.ends_with("<!-- /mode -->\nb"), "{out}");
    // No marker → untouched, never a half-mangled prompt.
    assert_eq!(replace_block("no markers", "mode", "x"), "no markers");
}

#[test]
fn memory_context_rows_are_recognised() {
    let row = ChatMessage::user_hidden(format!("{MEMORY_CONTEXT_OPEN}\nfact\n</memory-context>"));
    assert!(is_memory_context(&row));
    assert!(!is_memory_context(&ChatMessage::user("<memory-context>")));
}

#[test]
fn resume_drops_legacy_recall_without_removing_user_input() {
    let mut history = vec![
        ChatMessage::user_hidden(format!("{MEMORY_CONTEXT_OPEN}old")),
        ChatMessage::user("task"),
    ];
    strip_memory_history(&mut history);
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].content.as_deref(), Some("task"));
}

/// Spawn and per-turn both route through this: the region is swapped
/// verbatim, the rest of the prompt is untouched, and the placeholder
/// never survives.
#[test]
fn refreshes_the_marked_region() {
    let prompt = "head\n<!-- memory -->\n{{MEMORY_BLOCK}}\n<!-- /memory -->\ntail";
    let first = set_memory_block(prompt, "── recent episodes ──\n• did a thing [ok]");
    assert!(!first.contains("{{MEMORY_BLOCK}}"), "{first}");
    assert!(first.contains("• did a thing [ok]"), "{first}");
    assert!(first.starts_with("head\n<!-- memory -->"), "{first}");
    assert!(first.ends_with("<!-- /memory -->\ntail"), "{first}");

    // A later turn replaces the previous block, not appends.
    let second = set_memory_block(
        &first,
        "── relevant facts ──\n• newer fact (confidence 0.90)",
    );
    assert!(!second.contains("did a thing"), "{second}");
    assert!(second.contains("• newer fact"), "{second}");
}

/// A prompt persisted before the markers existed only has the
/// store-failure literal — the old swap still applies.
#[test]
fn falls_back_to_the_legacy_literal() {
    let legacy = "head\n```\n(no memory)\n```\ntail";
    let out = set_memory_block(legacy, "── persona ──\nlang: zh");
    assert!(out.contains("lang: zh"), "{out}");
    assert!(!out.contains("(no memory)"), "{out}");
    assert!(out.starts_with("head"), "{out}");
    assert!(out.ends_with("tail"), "{out}");
}

/// Neither markers nor the literal: leave it alone (never corrupt a
/// replayed prompt).
#[test]
fn leaves_unrelated_prompts_alone() {
    let other = "head\nrecalled memory lives here\ntail";
    assert_eq!(set_memory_block(other, "block"), other);
}

/// A steered turn reaches the distiller as one correction string; an
/// unsteered turn stays `None` (no fact is seeded).
#[test]
fn steers_join_into_one_correction_string() {
    assert_eq!(steered_with(&[]), None);
    assert_eq!(
        steered_with(&["use X".to_string(), "never Y".to_string()]),
        Some("use X; never Y".to_string())
    );
    // Whitespace-only steers are dropped, not joined as "a; ; b".
    assert_eq!(
        steered_with(&["use X".to_string(), "   ".to_string()]),
        Some("use X".to_string())
    );
}

/// Denied tools reach the distiller as the correction string; a turn
/// with no approval-card denials stays `None`.
#[test]
fn denials_join_into_correction_string() {
    assert_eq!(denied_tools(&[]), None);
    assert_eq!(
        denied_tools(&["apply_patch".to_string(), "shell".to_string()]),
        Some("denied tool(s): apply_patch, shell".to_string())
    );
}
