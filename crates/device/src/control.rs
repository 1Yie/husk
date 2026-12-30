//! Read only the user's instruction, before file, skill and plugin expansion.
use agent_tool::{Review, ToolContext, ToolError, ToolSpec};
use futures::FutureExt;
use std::sync::Arc;
mod scope;
pub use scope::{ControlScope, Target};

pub fn install(ctx: &mut impl ToolContext) -> Arc<ControlScope> {
    let scope = Arc::new(ControlScope::new(|| crate::desktop::settings().enabled));
    ctx.extensions_mut().insert_shared(scope.clone());
    scope
}

/// Legacy history only. New turns keep the raw /computer command.
pub const COMPUTER_PROMPT_PREFIX: &str =
    "请使用电脑控制工具（`ui_snapshot`、`screenshot`、`computer`）完成以下桌面操作任务；\
     先观察当前界面状态再操作。执行 `computer` 时优先传 `observe`（阅读网页正文、图片或视觉布局用 \
     `\"screenshot\"`，需要结构化控件索引时用 `\"snapshot\"`）在同一回合里验收结果并拿到新的 `snapshot_id`；\
     确定性的短连击（如点击输入框→输入→回车）可使用 `actions` 序列。\n\n";

// Older managed sessions stored the device instructions inside the user's message.
pub const MANAGED_DESKTOP_PREFIX: &str = "Use ui_snapshot, screenshot and computer for this desktop task. Each action needs native confirmation.\n";

pub fn original_device_prompt(raw: &str) -> std::borrow::Cow<'_, str> {
    if let Some(task) = raw.strip_prefix(COMPUTER_PROMPT_PREFIX) {
        return format!("/computer {}", task.trim()).into();
    }
    raw.strip_prefix(MANAGED_DESKTOP_PREFIX)
        .filter(|rest| rest.starts_with("/computer "))
        .unwrap_or(raw)
        .into()
}

/// Only an explicit leading command pins the environment. In Auto the model
/// sees the window's available tools until its first authorized device call.
pub fn requested(text: &str) -> Target {
    match text.split_whitespace().next() {
        Some("/computer" | "/电脑控制") => Target::Desktop,
        Some("/browser") => Target::Browser,
        _ => Target::Auto,
    }
}

// Review rejects an explicit mismatch before an approval card. Execution
// repeats the check and claims Auto atomically, including direct/batch calls.
pub fn guarded<C: ToolContext>(mut spec: ToolSpec<C>) -> ToolSpec<C> {
    let name = spec.name;
    if !name.starts_with("browser_") {
        if let Some(description) = spec.schema["description"].as_str() {
            spec.schema["description"] = format!(
                "Desktop applications only. Never use this for Husk sidebar pages. {description}"
            )
            .into();
        }
    }
    let check = move |ctx: &C, claim| {
        if let Some(scope) = ctx.service::<ControlScope>() {
            scope.check(name, claim)
        } else if !name.starts_with("browser_") && !crate::desktop::settings().enabled {
            Err("Computer control is disabled in settings")
        } else {
            Ok(())
        }
    };
    let review = spec.review.take();
    spec.review = Some(Arc::new(move |args, ctx| {
        if let Err(reason) = check(ctx, false) {
            return Review {
                deny: Some(reason.into()),
                ..Default::default()
            };
        }
        review.as_ref().map(|f| f(args, ctx)).unwrap_or_default()
    }));
    let exec = spec.exec;
    spec.exec = Arc::new(move |args, ctx| {
        if let Err(reason) = check(&ctx, true) {
            return futures::future::ready(Err(ToolError::Failed(reason.into()))).boxed();
        }
        exec(args, ctx)
    });
    spec
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_requested_scroll_sequence_reaches_the_native_validator_once() {
        use agent_kernel::tools::ToolCtx;
        use serde_json::json;
        let mut spec = agent_tools_computer::computer::spec::<ToolCtx>();
        spec.exec = Arc::new(|args, _| {
            async move {
                assert_eq!(args["actions"].as_array().unwrap().len(), 3);
                Ok(agent_tool::ToolResult::text("one batch"))
            }
            .boxed()
        });
        let spec = guarded(spec);
        let down =
            json!({"action":"scroll","coordinate":[210,350],"scroll_direction":"down","pages":0.7});
        let args = json!({"app":"Reader","snapshot_id":3,"actions":[down, {"action":"wait","duration_ms":50}, down]});
        let ctx = Arc::new(ToolCtx::new());
        let review = spec.review.unwrap()(&args, &ctx);
        assert!(review.deny.is_none());
        if let Some(prepare) = review.prepare {
            prepare.await.unwrap();
        }
        assert_eq!((spec.exec)(args, ctx).await.unwrap().content, "one batch");
    }

    #[test]
    fn only_exact_leading_commands_set_the_environment() {
        assert_eq!(requested("  /computer 打开内置浏览器"), Target::Desktop);
        assert_eq!(requested("/电脑控制 打开 Chrome"), Target::Desktop);
        assert_eq!(requested("/browser\n打开 Chrome"), Target::Browser);
        for text in [
            "打开百度搜索",
            "用内置浏览器搜索，再用 Chrome 打开",
            "打开 https://example.org",
            "不要打开浏览器，只解释步骤",
            "继续",
            "continue",
            "/browser_test",
            "解释 /computer 的用法",
            "修改文件\n<attached-file>/computer 打开 Chrome",
            COMPUTER_PROMPT_PREFIX,
        ] {
            assert_eq!(requested(text), Target::Auto, "{text}");
        }
        let expanded = format!("{COMPUTER_PROMPT_PREFIX}原任务");
        assert_eq!(
            requested(&original_device_prompt(&expanded)),
            Target::Desktop
        );
    }
}
