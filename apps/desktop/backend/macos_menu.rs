//! AppKit owns editing, window management and the standard application actions.
//! Only Husk commands cross into the main renderer, never a browser tab or HUD.
use serde::Deserialize;
use std::{collections::HashMap, sync::Mutex};
use tauri::{
    menu::{
        AboutMetadata, Menu, MenuBuilder, MenuEvent, MenuItem, MenuItemKind, SubmenuBuilder,
        HELP_SUBMENU_ID, WINDOW_SUBMENU_ID,
    },
    AppHandle, Emitter, Manager, Wry,
};

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct MenuState {
    pub ready: bool,
    pub workspace: bool,
    pub session: bool,
    pub office: bool,
    pub has_office: bool,
    pub settings: bool,
    pub checking: bool,
    pub sidebar_open: bool,
    pub tools_open: bool,
    pub terminal_open: bool,
    pub shortcuts: HashMap<String, String>,
}

impl MenuState {
    fn enabled(&self, action: &str) -> bool {
        let workspace = self.ready && !self.settings;
        match action {
            "show" => true,
            "plugins" | "automations" | "settings" | "shortcuts" | "docs" | "feedback" => {
                self.ready
            }
            "update" => self.ready && !self.checking,
            "new-session" | "tools-sidebar" | "workspace-file" => workspace && self.workspace,
            "trace" => workspace && self.workspace && self.session,
            "mode-build" => workspace && self.office,
            "mode-office" => workspace && self.has_office && !self.office,
            "create-project" | "terminal" | "session-sidebar" => workspace,
            _ => false,
        }
    }

    fn toggle_label(&self, action: &str) -> Option<&'static str> {
        Some(match action {
            "session-sidebar" if self.sidebar_open => "隐藏会话侧栏",
            "session-sidebar" => "显示会话侧栏",
            "tools-sidebar" if self.tools_open => "隐藏工具侧栏",
            "tools-sidebar" => "显示工具侧栏",
            "terminal" if self.terminal_open => "隐藏终端",
            "terminal" => "显示终端",
            _ => return None,
        })
    }
}

struct Menus {
    dock: Menu<Wry>,
    last: Mutex<MenuState>,
}

fn item(app: &AppHandle, action: &str, title: &str) -> tauri::Result<MenuItem<Wry>> {
    MenuItem::with_id(
        app,
        format!("husk.{action}"),
        title,
        action == "show",
        None::<&str>,
    )
}

pub(crate) fn build(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let application = SubmenuBuilder::new(app, "Husk")
        .about_with_text(
            "关于 Husk",
            Some(AboutMetadata {
                name: Some("Husk".into()),
                version: Some(app.package_info().version.to_string()),
                copyright: app.config().bundle.copyright.clone(),
                ..Default::default()
            }),
        )
        .item(&item(app, "update", "检查更新…")?)
        .separator()
        .item(&item(app, "settings", "设置…")?)
        .separator()
        .services_with_text("服务")
        .separator()
        .hide_with_text("隐藏 Husk")
        .hide_others_with_text("隐藏其他")
        .show_all_with_text("全部显示")
        .separator()
        .quit_with_text("退出 Husk")
        .build()?;
    let file = SubmenuBuilder::new(app, "文件")
        .item(&item(app, "new-session", "新建会话")?)
        .item(&item(app, "create-project", "创建项目…")?)
        .separator()
        .item(&item(app, "plugins", "插件…")?)
        .item(&item(app, "automations", "自动任务…")?)
        .item(&item(app, "workspace-file", "浏览工作区文件")?)
        .separator()
        .close_window_with_text("关闭窗口")
        .build()?;
    let edit = SubmenuBuilder::new(app, "编辑")
        .undo_with_text("撤销")
        .redo_with_text("重做")
        .separator()
        .cut_with_text("剪切")
        .copy_with_text("拷贝")
        .paste_with_text("粘贴")
        .select_all_with_text("全选")
        .build()?;
    let view = SubmenuBuilder::new(app, "显示")
        .item(&item(app, "session-sidebar", "显示会话侧栏")?)
        .item(&item(app, "tools-sidebar", "显示工具侧栏")?)
        .item(&item(app, "terminal", "显示终端")?)
        .item(&item(app, "trace", "查看执行轨迹…")?)
        .separator()
        .item(&item(app, "mode-build", "切换到编程模式")?)
        .item(&item(app, "mode-office", "切换到工作模式")?)
        .separator()
        .fullscreen_with_text("切换全屏幕")
        .build()?;
    // These IDs let Tauri register the window list and Help search with NSApp.
    let window = SubmenuBuilder::with_id(app, WINDOW_SUBMENU_ID, "窗口")
        .minimize_with_text("最小化")
        .maximize_with_text("缩放")
        .separator()
        .item(&item(app, "show", "显示 Husk")?)
        .bring_all_to_front_with_text("全部移到前面")
        .build()?;
    let help = SubmenuBuilder::with_id(app, HELP_SUBMENU_ID, "帮助")
        .item(&item(app, "docs", "Husk 使用文档")?)
        .item(&item(app, "shortcuts", "键盘快捷键…")?)
        .separator()
        .item(&item(app, "feedback", "反馈问题…")?)
        .build()?;
    // The system supplies Hide and Quit in the Dock. Keep separate menu
    // instances so application key equivalents do not leak into the Dock.
    let dock = MenuBuilder::new(app)
        .item(&item(app, "show", "显示 Husk")?)
        .separator()
        .item(&item(app, "new-session", "新建会话")?)
        .item(&item(app, "create-project", "创建项目…")?)
        .separator()
        .item(&item(app, "settings", "设置…")?)
        .build()?;
    app.manage(Menus {
        dock,
        last: Mutex::default(),
    });
    MenuBuilder::new(app)
        .items(&[&application, &file, &edit, &view, &window, &help])
        .build()
}

pub(crate) fn install_dock(app: &AppHandle) -> Result<(), String> {
    crate::macos_dock::install(app, app.state::<Menus>().dock.clone())
}

pub(crate) fn on_event(app: &AppHandle, event: MenuEvent) {
    let Some(action) = event.id().as_ref().strip_prefix("husk.") else {
        return;
    };
    let menus = app.state::<Menus>();
    if !menus.last.lock().unwrap().enabled(action) {
        return;
    }
    crate::lifecycle::focus_main_window(app);
    if action != "show" {
        if let Err(error) = app.emit_to("main", "husk://menu", action) {
            tracing::warn!(%error, action, "macOS menu dispatch failed");
        }
    }
}

pub(crate) fn sync(app: &AppHandle, next: MenuState) -> tauri::Result<()> {
    let menus = app.state::<Menus>();
    let mut last = menus.last.lock().unwrap();
    let Some(bar) = app.menu() else { return Ok(()) };
    for root in bar.items()? {
        let MenuItemKind::Submenu(parent) = root else {
            continue;
        };
        for (position, entry) in parent.items()?.into_iter().enumerate() {
            let MenuItemKind::MenuItem(item) = entry else {
                continue;
            };
            let Some(action) = item.id().as_ref().strip_prefix("husk.") else {
                continue;
            };
            let title = next.toggle_label(action);
            let key = next.shortcuts.get(action);
            // muda 0.22 leaves the previous NSMenuItem key equivalent in place
            // for set_accelerator(None). Replace only that item when clearing.
            if key.is_none() && last.shortcuts.contains_key(action) {
                let replacement = MenuItem::with_id(
                    app,
                    item.id().clone(),
                    title.map(str::to_owned).unwrap_or(item.text()?),
                    next.enabled(action),
                    None::<&str>,
                )?;
                parent.remove(&item)?;
                parent.insert(&replacement, position)?;
                continue;
            }
            if key != last.shortcuts.get(action) {
                item.set_accelerator(key)?;
            }
            if let Some(title) = title {
                if item.text()? != title {
                    item.set_text(title)?;
                }
            }
            if next.enabled(action) != last.enabled(action) {
                item.set_enabled(next.enabled(action))?;
            }
        }
    }
    for entry in menus.dock.items()? {
        if let MenuItemKind::MenuItem(item) = entry {
            if let Some(action) = item.id().as_ref().strip_prefix("husk.") {
                item.set_enabled(next.enabled(action))?;
            }
        }
    }
    *last = next;
    Ok(())
}

#[tauri::command]
pub(crate) fn sync_macos_menu(webview: tauri::Webview, snapshot: MenuState) -> Result<(), String> {
    if webview.label() != "main" {
        return Err("Only the main window can update the menu".into());
    }
    sync(webview.app_handle(), snapshot).map_err(|e| e.to_string())
}
