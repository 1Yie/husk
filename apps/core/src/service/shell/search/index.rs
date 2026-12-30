//! Disposable per-profile index. Source paths always come from a fresh workspace
//! walk or sidebar seed, never from the cache or the IPC caller.
use super::{Instant, Job};
use anyhow::{ensure, Result};
use husk_host::session_manager::SidebarProjectSource;
use husk_llm::{ChatMessage, Role};
use rusqlite::{params, Connection, OpenFlags};
use std::{
    collections::HashMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

pub(super) struct Chat {
    pub root: String,
    pub id: i64,
    pub title: String,
    pub project: String,
    pub preview: String,
    pub updated: u64,
}
pub(super) struct Index {
    pub path: PathBuf,
    pub conn: Connection,
    pub fresh: Option<(u64, Instant, bool)>,
    pub names: Vec<String>,
    pub sessions: HashMap<String, Chat>,
    pub skipped: usize,
}

impl Index {
    pub fn open(path: PathBuf) -> Result<Self> {
        if path.try_exists()? || path.is_symlink() {
            husk_private_fs::read_file(&path)?;
        }
        // macOS /var and /tmp are aliases. Resolve only the trusted parent;
        // SQLite must still reject a symlink at the database leaf.
        let canonical = path
            .parent()
            .unwrap()
            .canonicalize()?
            .join(path.file_name().unwrap());
        let conn = Connection::open_with_flags(
            &canonical,
            OpenFlags::default() | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        }
        conn.execute_batch("
            PRAGMA temp_store=MEMORY;
            PRAGMA secure_delete=ON;
            CREATE TABLE IF NOT EXISTS docs(id INTEGER PRIMARY KEY, key TEXT UNIQUE, stamp TEXT NOT NULL, body TEXT NOT NULL);
            CREATE VIRTUAL TABLE IF NOT EXISTS grams USING fts5(body,content='docs',content_rowid='id',tokenize='trigram',detail=none);
            CREATE TRIGGER IF NOT EXISTS remove_doc AFTER DELETE ON docs BEGIN
              INSERT INTO grams(grams,rowid,body) VALUES('delete',old.id,old.body);
            END;
            CREATE TRIGGER IF NOT EXISTS add_doc AFTER INSERT ON docs BEGIN
              INSERT INTO grams(rowid,body) VALUES(new.id,new.body);
            END;
        ")?;
        Ok(Self {
            path,
            conn,
            fresh: None,
            names: vec![],
            sessions: HashMap::new(),
            skipped: 0,
        })
    }

    pub fn inventory(&mut self, root: &Path, job: &Job) -> Result<()> {
        let root = root.canonicalize()?;
        self.names.clear();
        self.skipped = 0;
        job.check()?;
        let cache_dir = self.path.parent().unwrap().canonicalize()?;
        let mut walk = ignore::WalkBuilder::new(&root);
        walk.filter_entry(move |e| e.path() != cache_dir)
            .hidden(true)
            .git_ignore(true)
            .git_exclude(true)
            .require_git(false)
            .follow_links(false);
        for entry in walk.build() {
            job.check()?;
            let Ok(entry) = entry else {
                self.skipped += 1;
                continue;
            };
            if !entry.file_type().is_some_and(|t| t.is_file()) {
                continue;
            }
            let rel = entry.path().strip_prefix(&root)?;
            let Some(path) = rel.to_str() else { continue };
            let path = path.replace(std::path::MAIN_SEPARATOR, "/");
            self.names.push(path);
        }
        Ok(())
    }

    pub fn index_files(&mut self, root: &Path, job: &Job) -> Result<bool> {
        let root = root.canonicalize()?;
        let mut sync = Sync::new(&self.conn, job)?;
        for path in &self.names {
            job.check()?;
            let file = root.join(path);
            let Ok(meta) = file.symlink_metadata() else {
                self.skipped += 1;
                continue;
            };
            // Match the desktop preview size ceiling. Never cache symlinks,
            // binary data, or an index located inside its own workspace.
            if !meta.is_file() || meta.len() > MAX_FILE {
                self.skipped += 1;
                continue;
            }
            let stamp = stamp(&meta);
            if sync.unchanged(path, &stamp) {
                continue;
            }
            let Ok(body) = read_text(&root, &file, &stamp) else {
                self.skipped += 1;
                continue;
            };
            if sync.put(path, &stamp, body)? {
                return Ok(false);
            }
        }
        sync.finish()?;
        Ok(true)
    }

    pub fn chats(&mut self, sources: Vec<SidebarProjectSource>, job: &Job) -> Result<bool> {
        self.sessions.clear();
        self.skipped = 0;
        let mut sync = Sync::new(&self.conn, job)?;
        for source in sources {
            job.check()?;
            let Some(store) = source.store else { continue };
            for meta in store.list().into_iter().filter(|m| !m.archived) {
                job.check()?;
                let id = meta.id;
                let key = format!("{}:{id}", source.project.root);
                let preview = source
                    .live
                    .get(&id)
                    .map(|x| x.0.as_str())
                    .unwrap_or(&meta.preview);
                self.sessions.insert(
                    key.clone(),
                    Chat {
                        root: source.project.root.clone(),
                        id,
                        title: meta.title,
                        project: source.project.name.clone(),
                        preview: husk_host::commands::user_intent_text(preview),
                        updated: meta.updated_at,
                    },
                );
                let Ok(revision) = store.current_revision(id) else {
                    self.skipped += 1;
                    continue;
                };
                let stamp = revision.to_string();
                if sync.unchanged(&key, &stamp) {
                    continue;
                }
                let Ok(history) = store.load_history_checked(id) else {
                    self.skipped += 1;
                    continue;
                };
                let mut text = String::new();
                for m in history.unwrap_or_default() {
                    job.check()?;
                    if let Some(line) = visible(m) {
                        text.push_str(&line);
                        text.push('\n');
                    }
                }
                if store.current_revision(id).ok() != Some(revision) {
                    self.skipped += 1;
                    continue;
                }
                if sync.put(&key, &stamp, text)? {
                    return Ok(false);
                }
            }
        }
        sync.finish()?;
        Ok(true)
    }
}

fn visible(message: ChatMessage) -> Option<String> {
    if let Some(steer) = message.steer_text() {
        return Some(steer.to_owned());
    }
    if message.notice.is_some() {
        return None;
    }
    match message.role {
        Role::User => Some(husk_host::commands::user_intent_text(&message.content?)),
        Role::Assistant => message.content,
        _ => None,
    }
}

const MAX_FILE: u64 = 2 * 1024 * 1024;
fn stamp(m: &fs::Metadata) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        format!(
            "{}:{}:{}:{}:{}:{}",
            m.ino(),
            m.len(),
            m.mtime(),
            m.mtime_nsec(),
            m.ctime(),
            m.ctime_nsec()
        )
    }
    #[cfg(not(unix))]
    {
        format!("{}:{:?}", m.len(), m.modified())
    }
}
fn read_text(root: &Path, path: &Path, expected: &str) -> Result<String> {
    ensure!(path.canonicalize()?.starts_with(root), "路径越界");
    let mut file = husk_private_fs::read_file(path)?;
    let mut data = Vec::new();
    file.by_ref().take(MAX_FILE + 1).read_to_end(&mut data)?;
    ensure!(
        data.len() <= MAX_FILE as usize && stamp(&file.metadata()?) == expected,
        "文件已更新"
    );
    if data.contains(&0) {
        return Ok(String::new());
    }
    Ok(String::from_utf8(data).unwrap_or_default())
}

// Commit bounded batches so a cancelled cold build can resume. A partial
// inventory must never prune unseen documents or become a query snapshot.
struct Sync<'a> {
    conn: &'a Connection,
    job: &'a Job,
    old: HashMap<String, String>,
    pending: Vec<(String, String, String)>,
    bytes: usize,
    started: Instant,
}
impl<'a> Sync<'a> {
    fn new(conn: &'a Connection, job: &'a Job) -> Result<Self> {
        let mut stmt = conn.prepare("SELECT key,stamp FROM docs")?;
        let old = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Self {
            conn,
            job,
            old,
            pending: vec![],
            bytes: 0,
            started: Instant::now(),
        })
    }
    fn unchanged(&mut self, key: &str, stamp: &str) -> bool {
        if self.old.get(key).is_some_and(|s| s == stamp) {
            self.old.remove(key);
            true
        } else {
            false
        }
    }
    // Yield only after a durable batch, well before the 60 s IPC timeout.
    // A continuation rechecks stamps and never queries a partial index.
    fn put(&mut self, key: &str, stamp: &str, text: String) -> Result<bool> {
        self.old.remove(key);
        self.bytes += text.len();
        self.pending.push((key.into(), stamp.into(), text));
        if self.pending.len() >= 128 || self.bytes >= 2 * 1024 * 1024 {
            self.flush()?;
            return Ok(self.started.elapsed().as_secs() >= 10);
        }
        Ok(false)
    }
    fn flush(&mut self) -> Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let tx = self.conn.unchecked_transaction()?;
        for (key, stamp, body) in self.pending.drain(..) {
            self.job.check()?;
            tx.prepare_cached("DELETE FROM docs WHERE key=?")?
                .execute([&key])?;
            tx.prepare_cached("INSERT INTO docs(key,stamp,body) VALUES(?,?,?)")?
                .execute(params![key, stamp, body])?;
        }
        tx.commit()?;
        self.bytes = 0;
        Ok(())
    }
    fn finish(mut self) -> Result<()> {
        self.flush()?;
        if !self.old.is_empty() {
            let tx = self.conn.unchecked_transaction()?;
            for key in self.old.keys() {
                self.job.check()?;
                tx.prepare_cached("DELETE FROM docs WHERE key=?")?
                    .execute([key])?;
            }
            tx.commit()?;
        }
        Ok(())
    }
}
