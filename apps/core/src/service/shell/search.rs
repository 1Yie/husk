//! Window-scoped cancellation, profile-scoped derived indexes. A search never
//! selects a workspace or opens a session actor.
mod index;
mod rank;

use super::{managed, Selection};
use anyhow::{ensure, Result};
use index::Index;
use serde::Deserialize;
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Scope {
    Chats,
    Files,
    Text,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    scope: Scope,
    ticket: u64,
    #[serde(default)]
    query: String,
    #[serde(default)]
    cycle: u64,
    #[serde(default)]
    offset: usize,
    #[serde(default)]
    root: String,
}

#[derive(Default)]
pub(super) struct Requests {
    chats: Arc<AtomicU64>,
    files: Arc<AtomicU64>,
}

#[derive(Clone)]
struct Job {
    latest: Arc<AtomicU64>,
    ticket: u64,
}
impl Job {
    fn cancelled(&self) -> bool {
        self.latest.load(Ordering::Acquire) != self.ticket
    }
    fn check(&self) -> Result<()> {
        ensure!(!self.cancelled(), "搜索已取消");
        Ok(())
    }
}

#[derive(Default)]
struct Lane {
    db: Mutex<Option<Index>>,
}
#[derive(Default)]
pub(super) struct Indexes {
    chats: Lane,
    files: Lane,
}

impl Requests {
    pub(super) fn close(&self) {
        self.chats.store(u64::MAX, Ordering::Release);
        self.files.store(u64::MAX, Ordering::Release);
    }
    pub(super) fn run(
        &self,
        indexes: &Indexes,
        home: &Path,
        selected: &Selection,
        payload: Value,
        cancel: bool,
    ) -> Result<Value> {
        let mut req: Request = serde_json::from_value(payload)?;
        let (latest, lane) = if req.scope == Scope::Chats {
            (&self.chats, &indexes.chats)
        } else {
            (&self.files, &indexes.files)
        };
        // Even tickets start work. The following odd ticket cancels only
        // that request, even if separate IPC connections arrive out of order.
        ensure!(
            req.ticket > 0 && req.ticket % 2 == 0 && req.ticket < (1 << 53),
            "无效搜索请求"
        );
        if cancel {
            latest.fetch_max(req.ticket + 1, Ordering::AcqRel);
            return Ok(Value::Null);
        }
        ensure!(req.offset <= 1000000, "搜索位置超出范围");
        req.query = req.query.trim().to_lowercase();
        ensure!(
            !req.query.is_empty()
                && req.query.len() <= 512
                && !req.query.contains(['\r', '\n', '\0']),
            "请输入单行搜索内容（最多 512 字节）"
        );
        let chats = req.scope == Scope::Chats;
        if !chats {
            ensure!(
                selected.project.is_some()
                    && super::sessions::workspace_paths_match(&req.root, &selected.root),
                "工作区已切换，请重新查询"
            );
        }
        latest.fetch_max(req.ticket, Ordering::AcqRel);
        let job = Job {
            latest: latest.clone(),
            ticket: req.ticket,
        };
        job.check()?;
        let dir = home.join("search");
        managed::private_dir(&dir)?;
        let path = if chats {
            dir.join("chats-v1.sqlite")
        } else {
            workspace_db(&dir, &selected.root)
        };
        let mut lock = lane
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("搜索索引不可用"))?;
        job.check()?;
        if lock.as_ref().is_none_or(|db| db.path != path) {
            *lock = Some(Index::open(path)?);
        }
        let db = lock.as_mut().unwrap();
        let token = job.clone();
        db.conn
            .progress_handler(2000, Some(move || token.cancelled()));
        let result = (|| {
            // Pin a page sequence to its inventory. The text request following
            // a filename search can reuse the walk without touching file bodies twice.
            let refresh = db.fresh.is_none_or(|(cycle, at, _)| {
                cycle != req.cycle || (req.offset == 0 && at.elapsed() > Duration::from_secs(3))
            });
            if refresh {
                db.fresh = None;
                if chats {
                    let seed = selected
                        .manager
                        .lock()
                        .map_err(|_| anyhow::anyhow!("会话列表不可用"))?
                        .sidebar_seed_for(selected.id);
                    if !db.chats(seed.snapshot().sidebar_sources(), &job)? {
                        return Ok(serde_json::json!({"indexing":true}));
                    }
                } else {
                    db.inventory(&selected.root, &job)?;
                }
                db.fresh = Some((req.cycle, Instant::now(), chats));
            }
            if req.scope == Scope::Text && db.fresh.is_some_and(|(_, _, full)| !full) {
                if !db.index_files(&selected.root, &job)? {
                    return Ok(serde_json::json!({"indexing":true}));
                }
                db.fresh = Some((req.cycle, Instant::now(), true));
            }
            job.check()?;
            rank::search(db, &req, &job)
        })();
        db.conn.progress_handler(0, None::<fn() -> bool>);
        result
    }
}

fn workspace_db(dir: &Path, root: &Path) -> PathBuf {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(root.as_os_str().as_encoded_bytes());
    let hex: String = hash.iter().map(|b| format!("{b:02x}")).collect();
    dir.join(format!("files-v1-{hex}.sqlite"))
}

#[cfg(test)]
mod tests;
