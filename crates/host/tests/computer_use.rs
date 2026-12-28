//! Computer-use acceptance: the registry shape of `screenshot`/`computer`
//! across agent modes and permission modes, and the tool-image channel from
//! a tool result through to the persisted message.
//!
//! No real X server is touched: the tests install a scripted desktop backend
//! that writes a real PNG, so the whole path (tool → `ToolResult.images` →
//! engine → `ChatMessage.images`) is exercised deterministically.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use agent_capabilities::{DesktopCtx, WorkspaceCtx, WorkspacePaths};
use agent_computer::{DesktopBackend, MouseButton, ScreenshotMeta, ScrollDir};
use agent_kernel::permissions::{CallRisk, Decision, PermissionGate, PermissionMode};
use agent_kernel::tools::registry::ToolClass;
use agent_kernel::tools::{ToolCtx, ToolRegistry};
use husk_host::mode::AgentMode;

fn registry() -> ToolRegistry {
    husk_host::session::base_registries().0
}

fn desktop_gate(
    mode: PermissionMode,
    rules: agent_kernel::permissions::PermissionRules,
) -> PermissionGate {
    PermissionGate::new(mode, rules).with_policy(
        "computer",
        Arc::new(husk_coding::computer_policy::ComputerPolicy),
    )
}

/// A desktop backend that behaves, without a display: it records the calls it
/// received and writes a real 1×1 PNG for captures.
#[derive(Default)]
struct FakeDesktop {
    foreground: Option<(u32, u64)>,
    clicks: std::sync::Mutex<Vec<([i32; 2], &'static str)>>,
    typed: std::sync::Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl DesktopBackend for FakeDesktop {
    fn id(&self) -> &'static str {
        "fake"
    }

    async fn foreground_window(&self) -> anyhow::Result<(u32, u64)> {
        self.foreground
            .ok_or_else(|| anyhow::anyhow!("missing test foreground window"))
    }

    async fn screenshot(&self, dest: &Path) -> anyhow::Result<ScreenshotMeta> {
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // A real PNG so `ImageRef::data_url` can frame it later.
        let img = image::DynamicImage::ImageRgb8(image::RgbImage::new(4, 4));
        img.save_with_format(dest, image::ImageFormat::Png)?;
        Ok(ScreenshotMeta {
            path: dest.to_path_buf(),
            display: [1920, 1080],
            image: [4, 4],
        })
    }

    async fn click(&self, button: MouseButton, at: [i32; 2]) -> anyhow::Result<()> {
        let name = match button {
            MouseButton::Left => "left",
            MouseButton::Right => "right",
            MouseButton::Middle => "middle",
        };
        self.clicks.lock().unwrap().push((at, name));
        Ok(())
    }

    async fn double_click(&self, at: [i32; 2]) -> anyhow::Result<()> {
        self.clicks.lock().unwrap().push((at, "double"));
        Ok(())
    }

    async fn move_to(&self, _at: [i32; 2]) -> anyhow::Result<()> {
        Ok(())
    }

    async fn drag(&self, _from: [i32; 2], _to: [i32; 2]) -> anyhow::Result<()> {
        Ok(())
    }

    async fn type_text(&self, text: &str) -> anyhow::Result<()> {
        self.typed.lock().unwrap().push(text.to_string());
        Ok(())
    }

    async fn key(&self, _combo: &str, _hold_ms: Option<u64>) -> anyhow::Result<()> {
        Ok(())
    }

    async fn scroll(
        &self,
        _dir: ScrollDir,
        _amount: i32,
        _at: Option<[i32; 2]>,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    async fn cursor_position(&self) -> anyhow::Result<[i32; 2]> {
        Ok([10, 20])
    }

    async fn launch_app(&self, _command: &str) -> anyhow::Result<()> {
        Ok(())
    }
}

fn ctx_at(dir: &Path, desktop: Arc<FakeDesktop>) -> Arc<ToolCtx> {
    // The host's own directory names — the tool derives `.husk/attachments`
    // from these rather than hardcoding them.
    let mut ctx = ToolCtx::new().with_workspace(dir).with_desktop(desktop);
    ctx.install_paths(agent_paths::AppPaths::new(dir, dir, ".husk"));
    Arc::new(ctx)
}

/// The registry the model is offered must carry both tools in build/goal mode
/// and only the observation one in plan mode — "look, do not touch".
#[test]
fn plan_mode_keeps_the_eyes_and_drops_the_hands() {
    let build = registry();
    assert!(build.spec("screenshot").is_some());
    assert!(build.spec("computer").is_some());

    let plan = build.readonly_only();
    assert!(
        plan.spec("screenshot").is_some(),
        "plan mode must see the screen"
    );
    assert!(
        plan.spec("computer").is_none(),
        "plan mode must not drive it"
    );

    // The full registry keeps `computer` out of a readonly batch by class.
    assert_eq!(build.spec("computer").unwrap().class, ToolClass::Process);
    assert_eq!(
        build.spec("screenshot").unwrap().class,
        ToolClass::Observation
    );
    assert!(build.spec("screenshot").is_some_and(|s| s.readonly));
}

/// `screenshot` is an observation: it runs without a confirmation in every
/// non-denying mode. `computer` is a process action: it confirms in `default`
/// / `acceptEdits`, denies in `dontAsk`, and auto-runs in `bypass`.
#[test]
fn permission_matrix_for_desktop_tools() {
    let shot_readonly = registry().spec("screenshot").map(|s| s.readonly).unwrap();
    let comp_class = registry().spec("computer").map(|s| s.class);

    for mode in [
        "default",
        "acceptEdits",
        "auto",
        "dontAsk",
        "bypassPermissions",
    ] {
        let g = desktop_gate(PermissionMode::from_str(mode), Default::default());
        let shot = g.decide(
            "screenshot",
            Some(ToolClass::Observation),
            shot_readonly,
            CallRisk::Normal,
            "",
        );
        assert_eq!(shot, Decision::Allow, "screenshot must auto-run in {mode}");
    }

    let full = desktop_gate(PermissionMode::Bypass, Default::default());
    assert_eq!(
        full.decide("computer", comp_class, false, CallRisk::Normal, "click"),
        Decision::Allow
    );
    for mode in ["default", "acceptEdits", "auto"] {
        let g = desktop_gate(PermissionMode::from_str(mode), Default::default());
        assert!(
            matches!(
                g.decide("computer", comp_class, false, CallRisk::Normal, "click"),
                Decision::Ask { .. }
            ),
            "computer must confirm in {mode}"
        );
    }
    // Explicit grants also allow the tool in automatic mode.
    let mut rules = agent_kernel::permissions::PermissionRules::default();
    rules.allow.insert("computer".to_string());
    let g = desktop_gate(PermissionMode::from_str("auto"), rules);
    assert_eq!(
        g.decide("computer", comp_class, false, CallRisk::Normal, "click"),
        Decision::Allow,
        "session-allowed computer must run in auto"
    );
    // dontAsk → deny outright (not a pre-approved tool)
    let g = desktop_gate(PermissionMode::DontAsk, Default::default());
    assert!(matches!(
        g.decide("computer", comp_class, false, CallRisk::Normal, "click"),
        Decision::Deny { .. }
    ));
}

/// A delegated subagent must not be able to drive the desktop. The policy
/// layer does NOT provide this: `for_subagent()` is `auto` + `headless`, and
/// `headless` only turns `Ask` into `Deny` — `auto` never asks in the first
/// place. The actual guard is the registry exclusion every child is built
/// from, asserted here against the same filter `session.rs` uses.
#[test]
fn child_registries_never_carry_desktop_input() {
    let registry = registry();
    let child_full = husk_host::session::base_registries().1;
    let child_ro = child_full.readonly_only();

    for child in [&child_full, &child_ro] {
        assert!(
            child.spec("computer").is_none(),
            "a child must not drive the desktop"
        );
    }
    // …while the eyes are inherited: a delegated visual check needs to see.
    assert!(child_full.spec("screenshot").is_some());
    assert!(child_ro.spec("screenshot").is_some());

    // And the second guard: `for_subagent` is `auto`+`headless` — the
    // elevated `computer` gate produces `Ask` in auto, and `headless`
    // converts that `Ask` into a `Deny`. Between the registry exclusion
    // and this, a delegated subagent can't drive the desktop on any path.
    let g = PermissionGate::for_subagent().with_policy(
        "computer",
        Arc::new(husk_coding::computer_policy::ComputerPolicy),
    );
    let comp_class = registry.spec("computer").map(|s| s.class);
    assert!(
        matches!(
            g.decide("computer", comp_class, false, CallRisk::Normal, "click"),
            Decision::Deny { .. }
        ),
        "the headless gate must turn computer's Ask into a Deny"
    );
}

/// The write path end to end: `screenshot` writes a PNG into
/// `.husk/attachments/`, prints both resolutions, and hands the frame back
/// through `ToolResult.images`.
#[tokio::test]
async fn screenshot_stages_a_png_and_returns_the_frame() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(FakeDesktop::default());
    let res = registry()
        .dispatch(
            "screenshot",
            serde_json::json!({}),
            ctx_at(dir.path(), fake),
        )
        .await
        .unwrap();

    assert_eq!(res.ui_type, Some("screenshot"));
    // The text teaches the coordinate contract the model must follow.
    assert!(
        res.content.contains("display: 1920x1080"),
        "{}",
        res.content
    );
    assert!(res.content.contains("image: 4x4"), "{}", res.content);
    assert!(res.content.contains("computer"), "{}", res.content);

    // The file is on disk under the staged-attachment directory…
    let png = dir.path().join(".husk/attachments");
    let entries: Vec<PathBuf> = std::fs::read_dir(&png)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert!(entries[0].to_string_lossy().ends_with(".png"));
    // …and the frame is attached for a vision model to read.
    assert_eq!(res.images.len(), 1);
    assert_eq!(res.images[0].path, entries[0].canonicalize().unwrap());
    assert!(
        res.images[0].data_url().is_some(),
        "frame must be wire-encodable"
    );
}

#[tokio::test]
async fn concurrent_screenshots_only_clean_up_their_own_session() {
    use agent_tools_computer::screenshot::ScreenshotFiles;
    let workspace = tempfile::tempdir().unwrap();
    let session = || {
        let mut ctx = ctx_at(workspace.path(), Arc::new(FakeDesktop::default()));
        let files = Arc::new(ScreenshotFiles::default());
        Arc::get_mut(&mut ctx)
            .unwrap()
            .ext
            .insert_shared(files.clone());
        (ctx, files)
    };
    let (a, first) = session();
    let (b, second) = session();
    let reg = registry();
    let shot = |ctx| reg.dispatch("screenshot", serde_json::json!({}), ctx);
    let (one, two) = tokio::join!(shot(a), shot(b));
    let one = one.unwrap();
    let two = two.unwrap();
    assert_ne!(one.images[0].path, two.images[0].path);
    first.clear();
    assert!(!one.images[0].path.exists());
    assert!(two.images[0].data_url().is_some());
    second.clear();
    assert!(!two.images[0].path.exists());
}

#[tokio::test]
async fn global_input_requires_a_known_foreground_window() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(FakeDesktop::default());
    let result = registry()
        .dispatch(
            "computer",
            serde_json::json!({"action": "left_click", "coordinate": [12, 34]}),
            ctx_at(dir.path(), fake.clone()),
        )
        .await;
    assert!(matches!(result, Err(e) if e.to_string().contains("missing test foreground window")));
    assert!(fake.clicks.lock().unwrap().is_empty());
}

/// Dispatch is observable on the backend. Only the cursor query verifies
/// an effect without a separate observation.
#[tokio::test]
async fn computer_delivers_actions_to_the_backend() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(FakeDesktop {
        foreground: Some((42, 1)),
        ..Default::default()
    });
    let r = registry();

    let click = r
        .dispatch(
            "computer",
            serde_json::json!({"action": "left_click", "coordinate": [12, 34]}),
            ctx_at(dir.path(), fake.clone()),
        )
        .await
        .unwrap();
    assert!(click.content.contains("delivery=pointer"));
    assert!(click.content.contains("effect=unverified"));
    assert_eq!(
        fake.clicks.lock().unwrap().as_slice(),
        &[([12, 34], "left")]
    );

    let out = r
        .dispatch(
            "computer",
            serde_json::json!({"action": "type", "text": "hello"}),
            ctx_at(dir.path(), fake.clone()),
        )
        .await
        .unwrap();
    assert!(
        out.content.contains("Sent text \"hello\""),
        "{}",
        out.content
    );
    assert!(out.content.contains("delivery=keyboard"));
    assert!(out.content.contains("effect=unverified"));
    assert_eq!(
        fake.typed.lock().unwrap().as_slice(),
        &["hello".to_string()]
    );

    let out = r
        .dispatch(
            "computer",
            serde_json::json!({"action": "cursor_position"}),
            ctx_at(dir.path(), fake),
        )
        .await
        .unwrap();
    assert!(out.content.contains("(10, 20)"), "{}", out.content);
    assert!(out.content.contains("delivery=query"));
    assert!(out.content.contains("effect=verified"));
}

/// The agent-mode contract at the engine's own seam: the same registry the
/// model is shown must be the one plan mode filters, and `readonly_only`
/// must not be bypassable by batching a captured full registry.
#[test]
fn agent_modes_shape_the_tool_set() {
    assert_eq!(AgentMode::from_str("plan"), AgentMode::Plan);
    let full = registry();
    let plan = full.filtered(|s| s.readonly);
    assert!(plan.spec("computer").is_none(), "plan drops the driver");
    assert!(plan.spec("screenshot").is_some(), "plan keeps the camera");
}
