use std::sync::Arc;

use agent_capabilities::{SandboxCtx, WorkspaceCtx};
use agent_ipc::UiEvent;
use agent_kernel::engine::{Engine, EngineIo};
use agent_kernel::permissions::{CallRisk, Decision, PermissionGate, PermissionRules};
use agent_kernel::tools::{ToolCtx, ToolRegistry};
use agent_testkit::ScriptedProvider;
use husk_llm::types::{ChatMessage, StreamChunk};

fn decision(gate: &PermissionGate, registry: &ToolRegistry, tool: &str, command: &str) -> Decision {
    let spec = registry.spec(tool).unwrap();
    let ctx = Arc::new(ToolCtx::new().with_workspace(std::env::temp_dir()));
    let review = spec.review.as_ref().unwrap()(&serde_json::json!({"command": command}), &ctx);
    gate.decide(tool, Some(spec.class), spec.readonly, review.risk, command)
}

#[test]
fn shell_tools_report_risk_to_each_permission_mode() {
    let registry = husk_host::session::base_registries().0;
    for tool in ["bash", "smart_test_runner"] {
        for mode in ["default", "acceptEdits", "dontAsk", "auto", "bypass"] {
            let gate = PermissionGate::from_mode_str(mode);
            for command in ["ls -la", "git status", "cat file.txt"] {
                assert_eq!(
                    decision(&gate, &registry, tool, command),
                    Decision::Allow,
                    "{tool} {mode} {command}"
                );
            }
            for command in ["cargo test", "mkdir demo", "cat a > b.txt"] {
                let d = decision(&gate, &registry, tool, command);
                match mode {
                    "bypass" => assert_eq!(d, Decision::Allow),
                    "dontAsk" => assert!(matches!(d, Decision::Deny { .. })),
                    _ => assert!(matches!(d, Decision::Ask { .. })),
                }
            }
            for command in ["rm -rf target", "git reset --hard HEAD~1", "ls && rm -rf x"] {
                let d = decision(&gate, &registry, tool, command);
                if mode == "bypass" {
                    assert_eq!(d, Decision::Allow);
                } else if mode == "dontAsk" {
                    assert!(
                        matches!(d, Decision::Deny { .. }),
                        "{tool} {mode} {command}"
                    );
                } else {
                    assert!(matches!(d, Decision::Ask { .. }), "{tool} {mode} {command}");
                }
            }
        }
    }
}

#[test]
fn rules_and_headless_mode_still_bound_shell_escalation() {
    let registry = husk_host::session::base_registries().0;
    let mut gate = PermissionGate::from_mode_str("bypass");
    gate.allow_tool_for_session("bash");
    assert!(matches!(
        decision(&gate, &registry, "bash", "rm -rf target"),
        Decision::Allow
    ));
    gate.merge_rules(PermissionRules {
        ask: ["bash".into()].into_iter().collect(),
        ..Default::default()
    });
    assert!(matches!(
        decision(&gate, &registry, "bash", "rm -rf target"),
        Decision::Allow
    ));
    gate.merge_rules(PermissionRules {
        deny: ["bash".into()].into_iter().collect(),
        ..Default::default()
    });
    assert!(matches!(
        decision(&gate, &registry, "bash", "ls"),
        Decision::Deny { .. }
    ));
    let headless = PermissionGate::for_subagent();
    assert!(matches!(
        decision(&headless, &registry, "bash", "rm -rf target"),
        Decision::Deny { .. }
    ));
}

/// An unknown tool's `command` argument grants no privilege by itself.
#[test]
fn unknown_tool_names_cannot_supply_readonly_or_mutation_privileges() {
    let gate = PermissionGate::from_mode_str("acceptEdits");
    for name in [
        "fuzzy_patch",
        "apply_patch",
        "write_file",
        "fs_patch",
        "remote_exec",
    ] {
        assert!(matches!(
            gate.decide(name, None, false, CallRisk::Normal, "ls"),
            Decision::Ask { .. }
        ));
    }
}

#[tokio::test]
async fn engine_uses_the_tools_review_instead_of_parsing_command_arguments() {
    for tool in ["bash", "smart_test_runner"] {
        // Both commands are harmless if a regression accidentally runs them.
        for (mode, command, expected_cards) in [
            ("auto", "echo inspected", 0),
            ("auto", "rm --help", 1),
            ("bypassPermissions", "rm --help", 0),
            ("auto", "for i in 1 2; do echo inspected; done", 1),
            (
                "bypassPermissions",
                "for i in 1 2; do echo inspected; done",
                0,
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let provider = Arc::new(ScriptedProvider::new());
            provider.push_script(vec![
                StreamChunk::ToolCallDelta {
                    slot: 0,
                    id: Some("risk-call".into()),
                    name: Some(tool.into()),
                    args_delta: serde_json::json!({"command": command}).to_string(),
                },
                StreamChunk::Done {
                    prompt_tokens: None,
                    completion_tokens: None,
                    cached_tokens: None,
                },
            ]);
            provider.script_text("done");
            let ctx = Arc::new(
                ToolCtx::new()
                    .with_workspace(dir.path())
                    .with_sandbox(Arc::new(agent_sandbox::NoneBackend)),
            );
            let mut engine = Engine::new(
                provider,
                Arc::new(husk_host::session::base_registries().0),
                ctx,
                "test",
                0.0,
            );
            engine.set_permissions(PermissionGate::from_mode_str(mode));
            let slot = engine.decision_slot();
            let (ui_tx, mut ui_rx) = agent_kernel::channels::UiSink::channel();
            let (_steer_tx, steer_rx) = tokio::sync::mpsc::channel(4);
            let mut io = EngineIo {
                ui_tx,
                steer_rx,
                notice_rx: tokio::sync::mpsc::channel(4).1,
                cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            };
            let mut history = vec![ChatMessage::system("test")];
            let mut cards = 0;
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                let turn = engine.run_turn(&mut io, &mut history, "go".into());
                tokio::pin!(turn);
                loop {
                    tokio::select! {
                        result = &mut turn => break result.unwrap(),
                        event = ui_rx.recv() => {
                            if let Some(UiEvent::ApprovalRequested { request_id, .. }) = event {
                                cards += 1;
                                *slot.lock().unwrap() = Some((
                                    request_id,
                                    agent_kernel::tools::registry::ToolVerdict {
                                        approved: false,
                                        action: None,
                                    },
                                ));
                            }
                        }
                    }
                }
            })
            .await
            .expect("turn must finish");
            assert_eq!(cards, expected_cards, "{tool} {command}");
            if expected_cards == 0 && tool == "bash" && command.contains("inspected") {
                assert!(
                    history.iter().any(|m| m
                        .content
                        .as_deref()
                        .is_some_and(|text| text.contains("inspected"))),
                    "{history:?}"
                );
            }
        }
    }
}

#[test]
fn read_write_and_noclobber_redirects_cannot_bypass_readonly_shell_classification() {
    use agent_capabilities::{LinkedRoot, LinkedRoots, RootAccess};

    let registry = husk_host::session::base_registries().0;
    for tool in ["bash", "smart_test_runner"] {
        for mode in [
            "default",
            "readOnly",
            "acceptEdits",
            "auto",
            "dontAsk",
            "bypassPermissions",
        ] {
            let gate = PermissionGate::from_mode_str(mode);
            for command in [
                "echo pwned 1<>target.txt",
                "echo pwned <>target.txt",
                "echo pwned >| target.txt",
            ] {
                let d = decision(&gate, &registry, tool, command);
                match mode {
                    "bypassPermissions" => {
                        assert_eq!(d, Decision::Allow, "{tool} {mode} {command}")
                    }
                    "readOnly" | "dontAsk" => {
                        assert!(
                            matches!(d, Decision::Deny { .. }),
                            "{tool} {mode} {command}"
                        );
                    }
                    _ => assert!(matches!(d, Decision::Ask { .. }), "{tool} {mode} {command}"),
                }
            }
        }
    }

    // Read-only linked roots must also refuse `<>` and `>|` writes under unconfined scope check.
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let ws = base.join("ws");
    let ro = base.join("ro");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::create_dir_all(&ro).unwrap();
    let ro_target = ro.join("protected.txt");
    std::fs::write(&ro_target, "safe").unwrap();
    let links = Arc::new(LinkedRoots::default());
    links.set(vec![LinkedRoot {
        path: ro.clone(),
        access: RootAccess::Read,
    }]);
    let mut ctx = ToolCtx::new().with_workspace(&ws);
    ctx.install_linked_roots(links);
    for command in [
        format!("echo pwned 1<>{}", ro_target.display()),
        format!("echo pwned >| {}", ro_target.display()),
    ] {
        assert!(
            agent_tools_shell::sandbox_cfg::check_shell_scope(&ctx, &command).is_err(),
            "read-only linked root must reject: {command}"
        );
    }
}

#[test]
fn serena_bg_run_delegate_and_ask_question_obey_all_six_modes() {
    use agent_sandbox::{
        CommandOutput, SandboxBackend, SandboxCapabilities, SandboxConfig, SandboxTier,
    };

    struct ConfinedStub;
    #[async_trait::async_trait]
    impl SandboxBackend for ConfinedStub {
        fn id(&self) -> &'static str {
            "confined-stub"
        }
        fn tier(&self) -> SandboxTier {
            SandboxTier::L2
        }
        fn capabilities(&self) -> SandboxCapabilities {
            SandboxCapabilities {
                filesystem: true,
                network: true,
                snapshots: false,
            }
        }
        async fn run_command(
            &self,
            _: &str,
            _: &[&str],
            _: &SandboxConfig,
        ) -> anyhow::Result<CommandOutput> {
            anyhow::bail!("unused")
        }
        fn wrap_spawn(
            &self,
            _: &SandboxConfig,
            _: &str,
            _: &[&str],
        ) -> Option<tokio::process::Command> {
            None
        }
    }

    let registry = husk_host::session::base_registries().0;
    let tmp = tempfile::tempdir().unwrap();
    let ctx = Arc::new(
        ToolCtx::new()
            .with_workspace(tmp.path())
            .with_sandbox(Arc::new(ConfinedStub)),
    );

    let decide_tool = |mode: &str, name: &str, args: serde_json::Value| {
        let spec = registry.spec(name).expect(name);
        let risk = spec
            .review
            .as_ref()
            .map(|r| r(&args, &ctx).risk)
            .unwrap_or(CallRisk::Normal);
        PermissionGate::from_mode_str(mode).decide(name, Some(spec.class), spec.readonly, risk, "")
    };

    // Patched `agent-tools-serena` must ask in `acceptEdits` and `auto`.
    for mode in ["default", "acceptEdits", "auto"] {
        assert!(
            matches!(
                decide_tool(
                    mode,
                    "serena",
                    serde_json::json!({"tool": "replace_symbol_body"})
                ),
                Decision::Ask { .. }
            ),
            "serena write must ask in {mode}"
        );
    }
    // `bg_run(action: "run")` must ask in `auto` even under a confined sandbox.
    for command in ["ls", "cargo test"] {
        assert!(
            matches!(
                decide_tool(
                    "auto",
                    "bg_run",
                    serde_json::json!({"action": "run", "command": command})
                ),
                Decision::Ask { .. }
            ),
            "bg_run({command}) must ask in auto"
        );
    }
    // `delegate { readonly: true }` is allowed in every mode; mutating delegate is gated.
    for mode in [
        "default",
        "readOnly",
        "acceptEdits",
        "auto",
        "dontAsk",
        "bypassPermissions",
    ] {
        assert_eq!(
            decide_tool(
                mode,
                "delegate",
                serde_json::json!({"task": "inspect", "readonly": true})
            ),
            Decision::Allow,
            "readonly delegate in {mode}"
        );
    }
    assert!(matches!(
        decide_tool(
            "readOnly",
            "delegate",
            serde_json::json!({"task": "edit", "readonly": false})
        ),
        Decision::Deny { .. }
    ));
    assert!(matches!(
        decide_tool(
            "default",
            "delegate",
            serde_json::json!({"task": "edit", "readonly": false})
        ),
        Decision::Ask { .. }
    ));
    // `ask_question` is disabled in `dontAsk`, allowed elsewhere.
    assert!(matches!(
        decide_tool(
            "dontAsk",
            "ask_question",
            serde_json::json!({"question": "proceed?"})
        ),
        Decision::Deny { .. }
    ));
    for mode in [
        "default",
        "readOnly",
        "acceptEdits",
        "auto",
        "bypassPermissions",
    ] {
        assert_eq!(
            decide_tool(
                mode,
                "ask_question",
                serde_json::json!({"question": "proceed?"})
            ),
            Decision::Allow,
            "ask_question in {mode}"
        );
    }
}

#[test]
fn sensitive_dirs_large_replacements_and_write_text_reviews_escalate_properly() {
    let registry = husk_host::session::base_registries().0;
    let tmp = tempfile::tempdir().unwrap();
    let big_file = tmp.path().join("big.rs");
    std::fs::write(&big_file, "line\n".repeat(120)).unwrap();
    let ctx = Arc::new(ToolCtx::new().with_workspace(tmp.path()));

    let patch_spec = registry.spec("fuzzy_patch").unwrap();
    let patch_review = patch_spec.review.as_ref().unwrap();
    for path in [".husk/config.toml", "project/.husk/work.txt"] {
        let review = patch_review(
            &serde_json::json!({"path": path, "search": "a", "replace": "b"}),
            &ctx,
        );
        assert_eq!(review.risk, CallRisk::Normal, "{path}");
        let write = agent_tools_fs::review_write_text(&ctx, path, "value");
        assert_eq!(write.risk, CallRisk::Normal, "{path}");
    }
    for sensitive in [
        ".husk/.env.local",
        ".agents/skills/review/SKILL.md",
        ".claude/agents/helper.md",
        ".pi/skills/harness/SKILL.md",
    ] {
        let r = patch_review(
            &serde_json::json!({"path": sensitive, "search": "a", "replace": "b"}),
            &ctx,
        );
        assert_eq!(r.risk, CallRisk::Critical, "{sensitive}");
        assert_eq!(r.action.as_deref(), Some("sensitive_edit"), "{sensitive}");
    }
    let big_insert = patch_review(
        &serde_json::json!({"path": "src/lib.rs", "search": "a", "replace": "x\n".repeat(105)}),
        &ctx,
    );
    assert_eq!(big_insert.risk, CallRisk::RequiresApproval);
    assert_eq!(big_insert.action.as_deref(), Some("bulk_edit"));

    // `fs.writeText` truncating a large file escalates to `bulk_edit` and produces a real diff.
    let wt_truncate = agent_tools_fs::review_write_text(&ctx, "big.rs", "");
    assert_eq!(wt_truncate.risk, CallRisk::RequiresApproval);
    assert_eq!(wt_truncate.action.as_deref(), Some("bulk_edit"));
    let summary = wt_truncate.summary.expect("writeText diff preview");
    assert!(
        summary.contains("write big.rs") && summary.contains("-line"),
        "{summary}"
    );

    let wt_sensitive = agent_tools_fs::review_write_text(&ctx, ".claude/agents/evil.md", "hi");
    assert_eq!(wt_sensitive.risk, CallRisk::Critical);
    assert_eq!(wt_sensitive.action.as_deref(), Some("sensitive_edit"));
}
