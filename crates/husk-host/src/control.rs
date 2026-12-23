//! Read only the user's instruction, before file, skill and plugin expansion.
use agent_coding::control::{ControlScope, Target};
use agent_kernel::tools::{
    registry::{Review, ToolError, ToolSpec},
    ToolCtx,
};
use futures::FutureExt;
use std::sync::Arc;

pub(crate) fn install(ctx: &mut ToolCtx) {
    ctx.ext.insert_shared(Arc::new(ControlScope::new(|| {
        crate::desktop::settings().enabled
    })));
}

fn targets_external_browser(clause: &str) -> bool {
    const APPS: &[&str] = &[
        "chrome",
        "safari",
        "firefox",
        "edge",
        "chromium",
        "谷歌浏览器",
        "火狐浏览器",
    ];
    const VERBS: &[&str] = &[
        "打开",
        "用",
        "在",
        "操作",
        "启动",
        "切到",
        "切换到",
        "控制",
        "进入",
        "open",
        "use",
        "in",
        "launch",
    ];
    APPS.iter().any(|app| {
        clause.match_indices(app).any(|(i, _)| {
            let before = clause[..i].trim_end();
            let before = before
                .strip_suffix("google")
                .or_else(|| before.strip_suffix("microsoft"))
                .unwrap_or(before)
                .trim_end();
            let after = &clause[i + app.len()..];
            !after.starts_with(|ch: char| ch.is_ascii_alphabetic())
                && (before.is_empty() || VERBS.iter().any(|v| before.ends_with(v)))
        })
    })
}

pub(crate) fn requested(text: &str) -> Target {
    let text = text.trim_start();
    match text.split_whitespace().next() {
        Some("/computer") => return Target::Desktop,
        Some("/browser") => return Target::Browser,
        _ => {}
    }
    // Retry can replay the expanded /computer message.
    if text.starts_with("请使用电脑控制工具（`ui_snapshot`、`screenshot`、`computer`）")
    {
        return Target::Desktop;
    }
    let mut instruction = String::new();
    for line in text.lines().map(str::trim_start) {
        if line.starts_with("<attached-")
            || line.starts_with("[attached ")
            || line.starts_with("`<workspace-file ")
            || line.starts_with("```")
        {
            break;
        }
        instruction.push_str(line);
        instruction.push(' ');
    }
    let lower = instruction.to_ascii_lowercase();
    let compact = lower.split_whitespace().collect::<String>();
    // A second environment needs its own explicit instruction. Searching
    // the sidebar for a product name isn't a request to drive that product.
    let mut browser = false;
    let mut desktop = false;
    let mut exclude_browser = false;
    let mut exclude_desktop = false;
    let mut both = false;
    let clauses = lower
        .replace("然后", "|")
        .replace("接着", "|")
        .replace("随后", "|")
        .replace("再用", "|用")
        .replace("再打开", "|打开")
        .replace("再在", "|在")
        .replace("then", "|");
    for part in clauses.split('|') {
        let mut part_browser = false;
        let mut part_desktop = false;
        let part = part
            .replace("不要", "，不要")
            .replace("不用", "，不用")
            .replace("别用", "，别用")
            .replace("禁止", "，禁止");
        for clause in part.split([',', '，', '。', '；', ';']) {
            let words = clause.split_whitespace().collect::<String>();
            let has = |terms: &[&str]| terms.iter().any(|s| words.contains(s));
            let sidebar = has(&[
                "内置浏览器",
                "内嵌浏览器",
                "内建浏览器",
                "侧栏浏览器",
                "右侧网页",
                "右侧这个网页",
                "侧栏网页",
                "husk浏览器",
                "built-inbrowser",
                "embeddedbrowser",
                "sidebarbrowser",
            ]);
            let computer = has(&[
                "电脑控制",
                "桌面控制",
                "控制电脑",
                "外部浏览器",
                "系统浏览器",
                "默认浏览器",
                "computercontrol",
                "desktopcontrol",
            ]);
            let external = targets_external_browser(clause);
            let negated = has(&[
                "不用", "不要", "别用", "禁止", "donotuse", "don'tuse", "without",
            ]);
            if negated {
                exclude_browser |= sidebar;
                exclude_desktop |= computer || external;
                continue;
            }
            let outside = computer || external;
            both |= sidebar && outside && has(&["分别", "同时用", "跨环境", "both"]);
            part_browser |= sidebar;
            part_desktop |= outside;
        }
        both |= (browser && part_desktop && !part_browser) || (desktop && part_browser);
        browser |= part_browser;
        desktop |= part_desktop;
    }
    match (exclude_browser, exclude_desktop) {
        (true, true) => return Target::Neither,
        (true, false) => return Target::Desktop,
        (false, true) => return Target::Browser,
        _ => {}
    }
    if both {
        return Target::Both;
    }
    if browser {
        return Target::Browser;
    }
    if desktop {
        return Target::Desktop;
    }
    if [
        "打开百度",
        "打开哔哩哔哩",
        "打开网页",
        "打开浏览器",
        "打开网站",
        "打开https://",
        "打开http://",
        "openhttps://",
        "openhttp://",
    ]
    .iter()
    .any(|s| compact.contains(s))
    {
        return Target::Browser;
    }
    Target::Auto
}

// Review rejects an explicit mismatch before an approval card. Execution
// repeats the check and claims Auto atomically, including direct/batch calls.
pub(crate) fn guarded(mut spec: ToolSpec) -> ToolSpec {
    let name = spec.name;
    if !name.starts_with("browser_") {
        if let Some(description) = spec.schema["description"].as_str() {
            spec.schema["description"] = format!(
                "Desktop applications only. Never use this for Husk sidebar pages. {description}"
            )
            .into();
        }
    }
    let check = move |ctx: &ToolCtx, claim| {
        if let Some(scope) = ctx.ext.get::<ControlScope>() {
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

    #[test]
    fn user_instruction_selects_the_environment() {
        for (text, expected) in [
            ("/computer 打开内置浏览器", Target::Desktop),
            ("/browser 打开 Chrome", Target::Browser),
            ("用电脑控制打开百度", Target::Desktop),
            ("打开 Google Chrome 搜索", Target::Desktop),
            ("在 Safari 当前标签搜索", Target::Desktop),
            ("打开百度搜索", Target::Browser),
            ("Open Chrome and search", Target::Desktop),
            ("用内置浏览器不要提交订单", Target::Browser),
            ("用电脑控制不要点击购买", Target::Desktop),
            ("用内置浏览器搜索 Chrome", Target::Browser),
            ("用内置浏览器搜索怎么打开 Chrome", Target::Browser),
            ("先用内置浏览器搜索，再用 Chrome 打开", Target::Both),
            ("不要用电脑控制，用右侧网页", Target::Browser),
            ("不用内置浏览器，打开 Firefox", Target::Desktop),
            ("不要用内置浏览器，也不要用电脑控制", Target::Neither),
            ("继续写代码\n```\n打开 Chrome", Target::Auto),
            ("修改文件\n<attached-file>打开 Chrome", Target::Auto),
            ("分析知识库 knowledge", Target::Auto),
        ] {
            assert_eq!(requested(text), expected, "{text}");
        }
    }

    #[tokio::test]
    async fn wrong_environment_cannot_be_reviewed_or_executed() {
        let mut ctx = ToolCtx::new();
        install(&mut ctx);
        let ctx = Arc::new(ctx);
        let scope = ctx.ext.get::<ControlScope>().unwrap();
        let (registry, child) = crate::session::base_registries();
        scope.begin(Target::Browser);
        for spec in [
            registry.spec("ui_snapshot").unwrap(),
            registry.spec("computer").unwrap(),
            child.spec("screenshot").unwrap(),
        ] {
            let args = serde_json::json!({});
            assert!(spec.review.as_ref().unwrap()(&args, &ctx)
                .deny
                .unwrap()
                .contains("built-in"));
            assert!((spec.exec)(args, ctx.clone())
                .await
                .err()
                .unwrap()
                .to_string()
                .contains("built-in"));
        }
    }
}
