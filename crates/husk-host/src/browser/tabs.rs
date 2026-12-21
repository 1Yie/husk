use super::*;
use agent_browser::Tab;

impl Slot {
    fn publish(&self, p: &page::Page, open: bool, closed: Option<&str>) {
        if let Some(service) = SERVICE.get() {
            (service.listener)(
                json!({"root":self.root,"id":self.id,"status":"pages","pages":p.tabs,"open":open,"closedTab":closed}),
            );
        }
        self.changed.notify_waiters();
    }
    pub fn tab_state(&self) -> Result<Value, String> {
        let mut p = self.page.lock().unwrap();
        if p.tabs.tabs.is_empty() {
            p.tabs.open(String::new(), true)?
        }
        let mut out = json!(p.tabs);
        if let Some((status, task)) = p.current_activity() {
            out["activity"] = json!({"status": status, "task": task});
        }
        Ok(out)
    }
    pub fn peek_state(&self) -> Value {
        let p = self.page.lock().unwrap();
        let mut out = json!(p.tabs);
        if let Some((status, task)) = p.current_activity() {
            out["activity"] = json!({"status": status, "task": task});
        }
        out
    }
    pub fn active_tab(&self, key: &str) -> bool {
        self.page.lock().unwrap().tabs.active == key
    }
    pub fn update_tab(&self, key: &str, change: impl FnOnce(&mut Tab)) {
        let mut p = self.page.lock().unwrap();
        if p.tabs.update(key, change) {
            self.publish(&p, false, None)
        }
    }
    pub fn user_tabs(&self, op: &str, key: &str, url: String) -> Result<Value, String> {
        if op == "popup" {
            return Err("无效的标签操作".into());
        }
        self.change_tabs(op, key, url, op == "new", None)
    }
    pub fn open_popup(&self, source: &str, url: String) -> Result<(), String> {
        let url = agent_browser::web_url(&json!({"url":url}))?;
        self.change_tabs("popup", source, url, false, None)?;
        Ok(())
    }
    pub(super) fn change_tabs(
        &self,
        op: &str,
        key: &str,
        url: String,
        new: bool,
        agent: Option<u64>,
    ) -> Result<Value, String> {
        let mut p = self.page.lock().unwrap();
        let agent = if op == "popup" {
            p.popup_task(key)?
        } else {
            agent
        };
        if agent.is_some_and(|id| !p.valid(id)) {
            return Err("Browser task canceled".into());
        }
        let old = p.tabs.active.clone();
        match op {
            "new" | "open" => p.tabs.open(url, new)?,
            "link" | "popup" => {
                let same = p
                    .tabs
                    .tabs
                    .iter()
                    .find(|t| t.url == url)
                    .map(|t| t.key.clone());
                if let Some(key) = same {
                    p.tabs.select(&key)?
                } else {
                    p.tabs.open(url, false)?
                }
            }
            "select" => p.tabs.select(key)?,
            "close" => p.tabs.close(key)?,
            _ => return Err("无效的标签操作".into()),
        }
        if old != p.tabs.active || op == "open" || op == "new" {
            p.switch(agent.is_some());
            if op == "popup" && agent.is_some() {
                p.require_observation();
            }
            self.event("pageIdle", false);
        }
        self.publish(
            &p,
            agent.is_some() && !matches!(op, "close" | "popup"),
            (op == "close").then_some(key),
        );
        Ok(json!(p.tabs))
    }
    pub(super) async fn await_mount(
        &self,
        id: u64,
        after: Option<u64>,
    ) -> Result<ToolResult, String> {
        let wait = async {
            loop {
                let notified = self.changed.notified();
                {
                    let p = self.page.lock().unwrap();
                    if !p.valid(id) {
                        return Err("Browser task or page changed".into());
                    }
                    if p.detached() {
                        return Err("Page hidden. Ask the user to show the original tab.".into());
                    }
                    if p.ready(id) {
                        let tab = p.tabs.current().unwrap();
                        if after.is_none_or(|n| n < tab.document) {
                            let url = url::Url::parse(&tab.url).map_err(|_| "Invalid page")?;
                            return Ok(ToolResult::text(json!({"status":"ready","origin":url.origin().ascii_serialization(),"tab":tab.reference,"document":tab.document}).to_string()));
                        }
                    }
                }
                notified.await;
            }
        };
        tokio::time::timeout(Duration::from_secs(20), wait)
            .await
            .map_err(|_| {
                "not_ready: Page load unconfirmed. Check the sidebar before opening again."
            })?
    }
    pub(super) async fn agent_tabs(&self, id: u64, args: &Value) -> Result<ToolResult, String> {
        let action = args["action"].as_str().unwrap_or("list");
        if action == "list" {
            let all = args["all"] == true;
            let p = self.page.lock().unwrap();
            if !p.valid(id) {
                return Err("Browser task canceled".into());
            }
            let mut tabs = Vec::new();
            for tab in &p.tabs.tabs {
                let active = tab.key == p.tabs.active;
                let status = if tab.url.is_empty() {
                    "blank"
                } else if active {
                    p.active_status(id)
                } else {
                    "hidden"
                };
                if all || matches!(status, "ready" | "loading") {
                    tabs.push(json!({
                        "tab":tab.reference, "title":tab.title, "active":active, "status":status,
                        "origin":url::Url::parse(&tab.url).ok().map(|u|u.origin().ascii_serialization())
                    }));
                }
            }
            return Ok(ToolResult::text(json!(tabs).to_string()));
        }
        let tab = self
            .page
            .lock()
            .unwrap()
            .tabs
            .tabs
            .iter()
            .find(|t| args["tab"] == t.reference)
            .cloned()
            .ok_or("List tabs first.")?;
        if action != "close" && !(action == "select" && !tab.url.is_empty()) {
            return Err("Invalid tab action".into());
        }
        self.change_tabs(action, &tab.key, String::new(), false, Some(id))
            .map_err(|_| "Tab or browser task changed. List tabs again.")?;
        if action == "select" {
            self.await_mount(id, None).await
        } else {
            Ok(ToolResult::text("Closed"))
        }
    }
}
