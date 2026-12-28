//! User and evidence-backed Markdown. No time-based eviction. Only the current revision
//! can participate in live recall, and only while its sources still match.
use super::*;
mod backup;
mod managed;
pub use managed::Managed;
use redb::ReadableTableMetadata;

const PAGES: TableDefinition<Key, &[u8]> = TableDefinition::new("memory_pages");
const HISTORY: TableDefinition<(u64, u64, u64), &[u8]> =
    TableDefinition::new("memory_page_history");

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PageKind {
    Note,
    Wiki,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PageDraft {
    pub id: u64,
    pub version: u64,
    pub kind: PageKind,
    pub title: String,
    pub markdown: String,
    pub sources: Vec<String>,
    pub review_days: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MemoryPage {
    #[serde(flatten)]
    pub draft: PageDraft,
    pub updated: u64,
    pub previous: u64,
    #[serde(default)]
    pub review_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed: Option<Managed>,
    /// Rendered only on reads. The stored representation contains IDs, never a copy.
    #[serde(default, skip_serializing_if = "String::is_empty", skip_deserializing)]
    pub generated: String,
}

#[derive(Serialize, Deserialize)]
struct Stored {
    page: MemoryPage,
    hashes: BTreeMap<String, String>,
}

// Only ranking is cached. Never cache a decision about expiry, file
// contents, or which text is safe to send on the next model request.
pub(in crate::memory::store) struct PageMatches {
    view: u64,
    query_hash: String,
    ids: Vec<u64>,
}

impl Stored {
    fn checked(
        mut self,
        store: &MemoryStore,
        at: u64,
        cache: &mut HashMap<String, Option<String>>,
    ) -> MemoryPage {
        let p = &mut self.page;
        let days = p.draft.review_days;
        if days > 0 && at >= p.updated.saturating_add(u64::from(days) * 86400) {
            p.review_reason = Some("已到复核日期".into());
        } else {
            for (path, hash) in self.hashes {
                let actual = cache
                    .entry(path.clone())
                    .or_insert_with(|| store.file_digest(&path).map(|(_, h)| h));
                if actual.as_ref() != Some(&hash) {
                    p.review_reason = Some(format!("来源已变更或不可用 · {path}"));
                    break;
                }
            }
        }
        self.page
    }
}
impl MemoryStore {
    pub(in crate::memory::store) fn init_pages(w: &WriteTransaction) -> Res<()> {
        w.open_table(PAGES).map_err(err)?;
        w.open_table(HISTORY).map_err(err)?;
        Ok(())
    }

    fn stored_pages(&self) -> Res<Vec<Stored>> {
        let r = self.db.begin_read().map_err(err)?;
        let t = r.open_table(PAGES).map_err(err)?;
        let ws = self.workspace_id;
        let rows = t
            .range((ws, 0)..=(ws, u64::MAX))
            .map_err(err)?
            .map(|entry| decode(entry.map_err(err)?.1.value()))
            .collect();
        rows
    }

    pub fn memory_pages(&self) -> Res<Vec<MemoryPage>> {
        let mut cache = HashMap::new();
        let at = now();
        let snap = self.snapshot()?;
        let mut pages: Vec<_> = self
            .stored_pages()?
            .into_iter()
            .map(|p| {
                let mut page = p.checked(self, at, &mut cache);
                page.hydrate(&snap);
                page
            })
            // Avoid empty placeholders after forgetting the only source. A
            // page with user material or a version chain remains accessible.
            .filter(|p| {
                !p.generated.is_empty()
                    || !p.draft.markdown.is_empty()
                    || !p.draft.sources.is_empty()
                    || p.previous != 0
            })
            .collect();
        pages.sort_by_key(|p| {
            (
                p.review_reason.is_none(),
                std::cmp::Reverse(p.draft.version),
            )
        });
        Ok(pages)
    }

    /// History is accessible for explicit inspection only. Restoring saves
    /// a new revision and checks the current head, just like an ordinary edit.
    pub fn page_revision(&self, id: u64, version: u64) -> Res<MemoryPage> {
        let r = self.db.begin_read().map_err(err)?;
        let t = r.open_table(HISTORY).map_err(err)?;
        let data = t
            .get((self.workspace_id, id, version))
            .map_err(err)?
            .ok_or("历史版本不存在")?;
        let mut page: MemoryPage = decode(data.value())?;
        page.hydrate(&self.snapshot()?);
        page.review_reason = Some("历史版本，恢复前请核对内容和来源".into());
        Ok(page)
    }

    pub fn save_page(&self, mut draft: PageDraft) -> Res<MemoryPage> {
        let size_limit = if draft.id == 0 { 65536 } else { 196608 };
        validate_page(&mut draft, size_limit)?;
        let mut hashes = BTreeMap::new();
        for path in &draft.sources {
            if Path::new(path).is_absolute() || path.len() > 1024 || path.contains(['\n', '\r']) {
                return Err("请使用工作区相对路径".into());
            }
            let (name, hash) = self.file_digest(path).ok_or_else(|| {
                format!("来源不可用，请选择工作区内不超过 1 MiB 的普通文件 · {path}")
            })?;
            hashes.insert(name, hash);
        }
        draft.sources = hashes.keys().cloned().collect();
        let ws = self.workspace_id;
        let w = self.db.begin_write().map_err(err)?;
        let previous = draft.version;
        let tx = sequence(&w)?;
        let mut heads = w.open_table(PAGES).map_err(err)?;
        let mut managed = None;
        if draft.id == 0 && previous == 0 {
            for entry in heads.range((ws, 0)..=(ws, u64::MAX)).map_err(err)? {
                let old: Stored = decode(entry.map_err(err)?.1.value())?;
                if old.page.draft.title == draft.title {
                    return Err("同名页面已存在，请直接编辑".into());
                }
            }
            draft.id = tx;
        } else {
            let old = current(&heads, ws, draft.id, previous)?;
            // A restored Wiki may contain its generated section as plain
            // Markdown. Allow editing it down, but never grow beyond 64 KiB.
            if draft.markdown.len() > 65536.max(old.page.draft.markdown.len()) {
                return Err("正文最大 64 KiB".into());
            }
            managed = old.page.managed.clone();
            if managed.is_none() && draft.markdown.trim().is_empty() {
                return Err("正文不能为空".into());
            }
            if old.page.draft.kind != draft.kind {
                return Err("页面类型不能更改".into());
            }
            if old.page.draft.title != draft.title {
                return Err("标题用于 Wiki 链接，不能更改".into());
            }
            w.open_table(HISTORY)
                .map_err(err)?
                .insert((ws, draft.id, previous), encode(&old.page)?.as_slice())
                .map_err(err)?;
        }
        draft.version = tx;
        let stored = Stored {
            page: MemoryPage {
                draft,
                updated: now(),
                previous,
                review_reason: None,
                managed,
                generated: String::new(),
            },
            hashes,
        };
        heads
            .insert((ws, stored.page.draft.id), encode(&stored)?.as_slice())
            .map_err(err)?;
        drop(heads);
        mark_view(&w, ws, tx)?;
        w.commit().map_err(err)?;
        Ok(stored.page)
    }

    pub fn delete_page(&self, id: u64, version: u64) -> Res<()> {
        let ws = self.workspace_id;
        let w = self.db.begin_write().map_err(err)?;
        let mut heads = w.open_table(PAGES).map_err(err)?;
        let old = current(&heads, ws, id, version)?;
        if let Some(m) = old.page.managed {
            w.open_table(DENY)
                .map_err(err)?
                .insert((ws, m.key.as_str()), ())
                .map_err(err)?;
        }
        heads.remove((ws, id)).map_err(err)?;
        drop(heads);
        w.open_table(HISTORY)
            .map_err(err)?
            .retain_in((ws, id, 0)..=(ws, id, u64::MAX), |_, _| false)
            .map_err(err)?;
        mark_view(&w, ws, sequence(&w)?)?;
        w.commit().map_err(err)
    }

    pub(in crate::memory::store) fn clear_pages(&self, w: &WriteTransaction) -> Res<u64> {
        let ws = self.workspace_id;
        let mut t = w.open_table(PAGES).map_err(err)?;
        let before = t.len().map_err(err)?;
        t.retain_in((ws, 0)..=(ws, u64::MAX), |_, _| false)
            .map_err(err)?;
        let count = before - t.len().map_err(err)?;
        w.open_table(HISTORY)
            .map_err(err)?
            .retain_in((ws, 0, 0)..=(ws, u64::MAX, u64::MAX), |_, _| false)
            .map_err(err)?;
        if count > 0 {
            mark_view(w, ws, sequence(w)?)?;
        }
        Ok(count)
    }
}

fn current(t: &redb::Table<'_, Key, &[u8]>, ws: u64, id: u64, version: u64) -> Res<Stored> {
    let data = t.get((ws, id)).map_err(err)?.ok_or("页面已删除")?;
    let old: Stored = decode(data.value())?;
    if old.page.draft.version != version {
        return Err("页面已更新，请重新载入后再编辑".into());
    }
    Ok(old)
}

// Score individual passages, not entire notebooks. Age and access frequency
// deliberately do not affect rank. A long page can match near its end.
fn terms(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for word in text.split(|c: char| !c.is_alphanumeric() && c != '_') {
        if word.is_ascii() {
            if word.len() >= 3 {
                out.insert(word.into());
            }
        } else {
            let mut chars = word.chars();
            if let Some(mut a) = chars.next() {
                for b in chars {
                    out.insert(format!("{a}{b}"));
                    a = b;
                }
            }
        }
    }
    out
}
fn passage(d: &PageDraft, q: &str, words: &BTreeSet<String>) -> Option<(usize, String)> {
    let title = d.title.to_lowercase();
    let title_match =
        q == title || (title.chars().count() > 1 && q.contains(&title)) || title.contains(q);
    let mut best = 0;
    let mut hit = "";
    for line in d.markdown.lines().filter(|l| !l.trim().is_empty()) {
        let lower = line.to_lowercase();
        let score = if lower.contains(q) {
            1000
        } else {
            words
                .iter()
                .take(40)
                .filter(|word| lower.contains(word.as_str()))
                .count()
        };
        if hit.is_empty() || score > best {
            best = score;
            hit = line;
        }
        if score == 1000 {
            break;
        }
    }
    if !title_match && best < words.len().clamp(1, 2) {
        return None;
    }
    let excerpt = if d.markdown.chars().count() <= 260 {
        d.markdown.clone()
    } else if hit.chars().count() > 260 {
        let lower = hit.to_lowercase();
        let start = lower
            .find(q)
            .or_else(|| words.iter().find_map(|w| lower.find(w)))
            .unwrap_or(0);
        let offset = lower[..start].chars().count().saturating_sub(60);
        hit.chars().skip(offset).take(260).collect()
    } else {
        let start = d.markdown.find(hit).unwrap_or(0);
        d.markdown[start..].chars().take(260).collect()
    };
    Some((best + if title_match { 2000 } else { 0 }, excerpt))
}

impl MemoryStore {
    /// Never follow an old cursor into a newer version or the revision log.
    /// Return an ordinary miss on replay instead of failing the model request.
    pub fn read_page_chunk(&self, cursor: &str) -> Res<String> {
        const MISS: &str = "Page unavailable, changed or due for review. Search again.";
        let mut parts = cursor.split(':');
        let (Some(id), Some(version), Some(offset), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Ok(MISS.into());
        };
        let (Ok(id), Ok(version), Ok(offset)) = (
            id.parse::<u64>(),
            version.parse::<u64>(),
            offset.parse::<usize>(),
        ) else {
            return Ok(MISS.into());
        };
        let r = self.db.begin_read().map_err(err)?;
        let t = r.open_table(PAGES).map_err(err)?;
        let Some(data) = t.get((self.workspace_id, id)).map_err(err)? else {
            return Ok(MISS.into());
        };
        let stored: Stored = decode(data.value())?;
        if stored.page.draft.version != version {
            return Ok(MISS.into());
        }
        let mut page = stored.checked(self, now(), &mut HashMap::new());
        if page.managed.is_some() {
            page.hydrate(&self.snapshot()?);
        }
        if page.review_reason.is_some() {
            return Ok(MISS.into());
        }
        let body = page.combined();
        let mut chars = body.chars().skip(offset);
        let markdown: String = chars.by_ref().take(1400).collect();
        if markdown.is_empty() {
            return Ok(MISS.into());
        }
        let next = chars
            .next()
            .map(|_| format!("{id}:{version}:{}", offset + 1400));
        Ok(serde_json::json!({"markdown":markdown,"title":page.draft.title,"version":version,"next_cursor":next}).to_string())
    }

    #[cfg(test)]
    fn page_hits(&self, query: &str, limit: usize, budget: usize) -> Res<String> {
        self.page_hits_in(&self.snapshot()?, query, limit, budget, &[])
    }

    pub(in crate::memory::store) fn page_hits_in(
        &self,
        snapshot: &Snapshot,
        query: &str,
        limit: usize,
        budget: usize,
        already_shown: &[u64],
    ) -> Res<String> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Ok(String::new());
        }
        let r = self.db.begin_read().map_err(err)?;
        let ws = self.workspace_id;
        let t = r.open_table(PAGES).map_err(err)?;
        let m = r.open_table(META).map_err(err)?;
        let Some(tx) = m.get(format!("memory.view.{ws}").as_str()).map_err(err)? else {
            return Ok(String::new());
        };
        let view = u64::from_be_bytes(tx.value().try_into().map_err(err)?);
        let query_hash = digest(q.as_bytes());
        let words = terms(&q);
        let cached = self
            .page_matches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .filter(|c| c.view == view && c.query_hash == query_hash)
            .map(|c| c.ids.clone());
        let ids = if let Some(ids) = cached {
            ids
        } else {
            let mut hits = Vec::new();
            for entry in t.range((ws, 0)..=(ws, u64::MAX)).map_err(err)? {
                let mut p: Stored = decode(entry.map_err(err)?.1.value())?;
                if p.page.managed.is_some() {
                    p.page.hydrate(snapshot);
                    p.page.draft.markdown = p.page.combined();
                }
                let d = &p.page.draft;
                if let Some((score, _)) = passage(d, &q, &words) {
                    hits.push((score, d.version, d.id));
                }
            }
            hits.sort_unstable_by(|a, b| b.cmp(a));
            let ids: Vec<_> = hits.into_iter().map(|(_, _, id)| id).collect();
            *self.page_matches.lock().unwrap_or_else(|e| e.into_inner()) = Some(PageMatches {
                view,
                query_hash,
                ids: ids.clone(),
            });
            ids
        };
        let mut cache = HashMap::new();
        let mut out = String::new();
        let mut used = 0;
        for id in ids {
            let Some(row) = t.get((ws, id)).map_err(err)? else {
                continue;
            };
            let stored: Stored = decode(row.value())?;
            let mut page = stored.checked(self, now(), &mut cache);
            page.hydrate(snapshot);
            if page.review_reason.is_some()
                || page.draft.markdown.is_empty()
                    && page
                        .managed
                        .as_ref()
                        .is_some_and(|m| m.references.iter().all(|r| already_shown.contains(&r.id)))
            {
                continue;
            }
            page.draft.markdown = page.combined();
            let d = page.draft;
            let Some((_, snippet)) = passage(&d, &q, &words) else {
                continue;
            };
            let line = serde_json::json!({
                "markdown_excerpt": snippet,
                "title": d.title,
                "kind": d.kind,
                "version": d.version,
                "updated": page.updated,
                "page_cursor": format!("{}:{}:0",d.id,d.version)
            })
            .to_string();
            if push_line(&mut out, &line, budget) {
                used += 1;
            }
            if used >= limit {
                break;
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn draft() -> PageDraft {
        PageDraft {
            id: 0,
            version: 0,
            title: "部署约定".into(),
            markdown: "# 部署约定\n使用金丝雀发布".into(),
            kind: PageKind::Wiki,
            sources: vec![],
            review_days: 0,
        }
    }

    #[test]
    fn pages_survive_reopen_idle_years_and_fact_cleanup() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("db");
        let s = MemoryStore::open(&db, dir.path()).unwrap();
        let mut d = draft();
        d.kind = PageKind::Note;
        d.markdown = format!("{}\n最后一段写入：灰度窗口", "长文".repeat(3000));
        s.save_page(d).unwrap();
        s.clear("facts").unwrap();
        drop(s);
        let s = MemoryStore::open(&db, dir.path()).unwrap();
        let p = s.stored_pages().unwrap().pop().unwrap().checked(
            &s,
            now() + 86400 * 365 * 20,
            &mut HashMap::new(),
        );
        assert!(p.review_reason.is_none());
        assert!(s.request_memory("灰度窗口").unwrap().contains("最后一段"));
        assert!(s.search_report("灰度窗口", 3).unwrap().contains("最后一段"));
        assert!(!s
            .request_memory("编译调试")
            .unwrap()
            .contains("markdown_excerpt"));
    }

    #[test]
    fn due_or_changed_pages_remain_readable_but_do_not_feed_live_answers() {
        let dir = tempfile::tempdir().unwrap();
        let s = MemoryStore::open(&dir.path().join("db"), dir.path()).unwrap();
        let file = dir.path().join("deploy.sh");
        std::fs::write(&file, "v1").unwrap();
        let mut d = draft();
        d.review_days = 90;
        d.sources.push("deploy.sh".into());
        let p = s.save_page(d).unwrap();
        assert!(s.request_memory("部署约定").unwrap().contains("金丝雀"));
        let due = s.stored_pages().unwrap().pop().unwrap().checked(
            &s,
            p.updated + 90 * 86400,
            &mut HashMap::new(),
        );
        assert!(due.review_reason.is_some());
        std::fs::write(&file, "v2").unwrap();
        assert!(!s.request_memory("部署约定").unwrap().contains("金丝雀"));
        assert!(!s.search_report("部署约定", 3).unwrap().contains("金丝雀"));
        assert!(s.memory_pages().unwrap()[0].review_reason.is_some());
        s.save_page(p.draft).unwrap();
        assert!(s.request_memory("部署约定").unwrap().contains("金丝雀"));
        std::fs::remove_file(file).unwrap();
        assert!(s.memory_pages().unwrap()[0].review_reason.is_some());
    }

    #[test]
    fn history_conflicts_and_erase_are_scoped_and_atomic() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("db");
        let s = MemoryStore::open(&db, dir.path()).unwrap();
        let other = MemoryStore::open(&db, &dir.path().join("other")).unwrap();
        let first = s.save_page(draft()).unwrap();
        assert_eq!(s.version().unwrap(), first.draft.version);
        assert!(s.save_page(draft()).is_err());
        assert!(other.memory_pages().unwrap().is_empty());
        other.save_page(draft()).unwrap();
        let mut edit = first.draft.clone();
        edit.markdown = "改用蓝绿发布".into();
        let second = s.save_page(edit).unwrap();
        assert!(s.save_page(first.draft.clone()).is_err());
        let id = second.draft.id;
        assert!(s.delete_page(id, second.previous).is_err());
        assert!(other.page_revision(id, second.previous).is_err());
        assert!(!s.search_report("部署约定", 3).unwrap().contains("金丝雀"));
        let mut restored = s.page_revision(id, second.previous).unwrap().draft;
        assert_eq!(restored.markdown, first.draft.markdown);
        restored.version = second.draft.version;
        let third = s.save_page(restored).unwrap();
        assert_eq!(third.previous, second.draft.version);
        s.delete_page(id, third.draft.version).unwrap();
        assert!(s.page_revision(id, second.previous).is_err());
        assert!(s.memory_pages().unwrap().is_empty());
        let p = s.save_page(draft()).unwrap();
        s.save_page(p.draft.clone()).unwrap();
        s.clear("all").unwrap();
        assert!(s.page_revision(p.draft.id, p.draft.version).is_err());
        assert!(s.memory_pages().unwrap().is_empty());
        assert_eq!(other.memory_pages().unwrap().len(), 1);
    }

    #[test]
    fn chunks_recheck_version_sources_and_deadline_without_erasing_text() {
        let dir = tempfile::tempdir().unwrap();
        let s = MemoryStore::open(&dir.path().join("db"), dir.path()).unwrap();
        let mut d = draft();
        d.markdown = format!("{}最后一行", "🌱".repeat(1400));
        d.review_days = 1;
        let page = s.save_page(d).unwrap();
        let hit: serde_json::Value =
            serde_json::from_str(s.page_hits("部署约定", 1, 720).unwrap().trim()).unwrap();
        let first = hit["page_cursor"].as_str().unwrap();
        let chunk: serde_json::Value =
            serde_json::from_str(&s.read_page_chunk(first).unwrap()).unwrap();
        let next = chunk["next_cursor"].as_str().unwrap();
        assert!(s.read_page_chunk(next).unwrap().contains("最后一行"));
        let new = s.save_page(page.draft).unwrap();
        assert!(!s.read_page_chunk(next).unwrap().contains("最后一行"));
        let mut stored = s.stored_pages().unwrap().pop().unwrap();
        stored.page.updated = now() - 86400;
        let w = s.db.begin_write().unwrap();
        w.open_table(PAGES)
            .unwrap()
            .insert(
                (s.workspace_id, new.draft.id),
                encode(&stored).unwrap().as_slice(),
            )
            .unwrap();
        w.commit().unwrap();
        assert!(s.page_hits("部署约定", 1, 720).unwrap().is_empty());
        let cursor = format!("{}:{}:1400", new.draft.id, new.draft.version);
        assert!(!s.read_page_chunk(&cursor).unwrap().contains("最后一行"));
        assert!(s.memory_pages().unwrap()[0]
            .draft
            .markdown
            .contains("最后一行"));
    }

    #[test]
    fn restore_is_atomic_and_requires_review() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("db");
        let s = MemoryStore::open(&db, dir.path()).unwrap();
        let mut d = s.save_page(draft()).unwrap().draft;
        d.markdown = "最新金丝雀发布".into();
        s.save_page(d).unwrap();
        let mut d = draft();
        d.title = "第二篇".into();
        s.save_page(d).unwrap();
        let archive = s.backup_pages().unwrap();
        let other = MemoryStore::open(&db, &dir.path().join("other")).unwrap();
        assert!(other.restore_pages(&archive).is_err());
        s.clear("all").unwrap();
        assert!(s
            .restore_pages(&archive.replace("第二篇", "[[非法]]"))
            .is_err());
        assert!(s.memory_pages().unwrap().is_empty());
        assert_eq!(s.restore_pages(&archive).unwrap(), 2);
        assert_eq!(s.restore_pages(&archive).unwrap(), 0);
        assert!(s.page_hits("金丝雀", 2, 1024).unwrap().is_empty());
        let p = s
            .memory_pages()
            .unwrap()
            .into_iter()
            .find(|p| p.previous != 0)
            .unwrap();
        assert_eq!(
            s.page_revision(p.draft.id, p.previous)
                .unwrap()
                .draft
                .markdown,
            draft().markdown
        );
        s.save_page(p.draft).unwrap();
        assert!(s
            .page_hits("金丝雀", 2, 1024)
            .unwrap()
            .contains("最新金丝雀"));
    }
    #[test]
    fn rejects_credentials_and_external_sources() {
        let dir = tempfile::tempdir().unwrap();
        let s = MemoryStore::open(&dir.path().join("db"), dir.path()).unwrap();
        let mut d = draft();
        d.sources.push("../outside".into());
        assert!(s.save_page(d).is_err());
        let mut d = draft();
        d.markdown = "test\napi_key=sk-12345678901234567890".into();
        assert!(s.save_page(d).is_err());
    }
}

fn validate_page(draft: &mut PageDraft, limit: usize) -> Res<()> {
    draft.title = draft.title.trim().to_string();
    if draft.title.is_empty()
        || draft.title.chars().count() > 80
        || draft.title.contains(['[', ']'])
        || draft.title.chars().any(char::is_control)
    {
        return Err("标题应为 1–80 字，不能包含方括号或换行".into());
    }
    if (draft.id == 0 && draft.markdown.trim().is_empty())
        || draft.markdown.len() > limit
        || draft.markdown.contains('\0')
    {
        return Err(format!("请输入有效的 Markdown，最大 {} KiB", limit / 1024));
    }
    if draft.review_days > 3650 || draft.sources.len() > 8 {
        return Err("复核间隔最长 3650 天，最多关联 8 个来源".into());
    }
    if crate::memory::distill::has_credential_shape(&draft.markdown)
        || looks_secret(&draft.title)
        || draft.markdown.contains("PRIVATE KEY-----")
    {
        return Err("内容疑似包含密钥，请移除后保存".into());
    }
    Ok(())
}
