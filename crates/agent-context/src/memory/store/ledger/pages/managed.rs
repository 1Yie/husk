//! Pages reference immutable ledger claims. Neither the page log nor a Wiki
//! stores a second copy of evidence that could survive a forget operation.
use super::*;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Reference {
    pub id: u64,
    pub version: u64,
    pub note: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Managed {
    pub key: String,
    pub references: Vec<Reference>,
    pub verified: u64,
    pub locked: bool,
}

impl MemoryPage {
    pub(super) fn hydrate(&mut self, snapshot: &Snapshot) {
        let Some(m) = &self.managed else { return };
        let mut lines = Vec::new();
        let mut missing = false;
        for reference in &m.references {
            let Some(n) = snapshot.rows.get(&reference.id) else {
                missing = true;
                continue;
            };
            if !snapshot.suppressed_notes.is_empty()
                && key_for(n).is_ok_and(|key| snapshot.suppressed_notes.contains(&key))
            {
                missing = true;
                continue;
            }
            if n.tx != reference.version || !snapshot.usable.contains(&n.id) {
                missing = true;
            }
            if matches!(n.state, State::Retracted | State::Archived) {
                continue;
            }
            let label = match n.layer {
                Layer::Procedure => "操作经验",
                _ if n.predicate == "decision" => "决策",
                _ if n.predicate == "experience" => "经验",
                _ if n.basis == Basis::User => "用户确认",
                _ => "已验证事实",
            };
            // A quoted fact cannot introduce a link or active Markdown.
            let text = n
                .text()
                .replace(['\n', '\r'], " ")
                .replace('[', "［")
                .replace(']', "］")
                .replace('`', "｀");
            if let Some(note) = &reference.note {
                lines.push(format!("- {text} · [[{note}]]"));
            } else {
                lines.push(format!("**{label}**\n\n{text}"));
            }
        }
        self.generated = lines.join("\n");
        if missing && self.review_reason.is_none() {
            self.review_reason = Some("依据已变化、失效或存在冲突".into());
        }
    }
    pub(super) fn combined(&self) -> String {
        if self.generated.is_empty() {
            return self.draft.markdown.clone();
        }
        format!("{}\n\n{}", self.generated, self.draft.markdown)
            .trim_end()
            .to_owned()
    }
}

pub(super) fn topic(n: &Revision) -> &'static str {
    if n.layer == Layer::Procedure {
        return "操作流程";
    }
    let text = n.text().to_lowercase();
    for (label, tokens) in [
        (
            "发布部署",
            &["发布", "部署", "回滚", "deploy", "release", "rollout"][..],
        ),
        (
            "构建与测试",
            &[
                "构建", "测试", "编译", "build", "test", "cargo", "pnpm", "npm", "bun",
            ],
        ),
        ("记忆系统", &["记忆", "知识库", "memory", "wiki"]),
        ("数据存储", &["数据库", "存储", "sql", "database", "redb"]),
        (
            "界面交互",
            &[
                "界面", "交互", "组件", "布局", "样式", "前端", "frontend", "react",
            ],
        ),
        (
            "架构决策",
            &["架构", "依赖", "模块", "architecture", "module"],
        ),
        ("项目配置", &["配置", "config", ".json", ".toml"]),
    ] {
        if tokens.iter().any(|v| text.contains(v)) {
            return label;
        }
    }
    "项目约定"
}

fn key_for(n: &Revision) -> Res<String> {
    let key = if n.slot() {
        digest(&encode(&(&n.subject, &n.predicate, &n.conditions))?)
    } else {
        digest(
            n.value
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase()
                .as_bytes(),
        )
    };
    Ok(format!("page/note/{key}"))
}

fn eligible(n: &Revision) -> bool {
    let text = n.text();
    n.state == State::Active
        && (4..=800).contains(&text.chars().count())
        && (matches!(n.layer, Layer::Fact) && matches!(n.basis, Basis::User | Basis::Observed)
            || n.layer == Layer::Procedure
                && n.support.iter().any(|group| group.len() >= 2)
                && n.value.split(" → ").collect::<BTreeSet<_>>().len() >= 2
                && !n
                    .value
                    .split(" → ")
                    .any(|tool| matches!(tool, "remember" | "memory_search")))
        && n.conditions.is_empty()
        && automatic::safe(n)
        && !text.contains("[[")
}

struct Plan {
    key: String,
    title: String,
    kind: PageKind,
    references: Vec<Reference>,
}

impl MemoryStore {
    pub fn auto_pages_enabled(&self) -> Res<bool> {
        let r = self.db.begin_read().map_err(err)?;
        let t = r.open_table(META).map_err(err)?;
        let key = format!("memory.pages.off.{}", self.workspace_id);
        let off = t.get(key.as_str()).map_err(err)?.is_some();
        Ok(!off)
    }
    pub fn set_auto_pages(&self, on: bool) -> Res<()> {
        let w = self.db.begin_write().map_err(err)?;
        let key = format!("memory.pages.off.{}", self.workspace_id);
        let mut t = w.open_table(META).map_err(err)?;
        if on {
            t.remove(key.as_str()).map_err(err)?;
        } else {
            t.insert(key.as_str(), &[1u8][..]).map_err(err)?;
        }
        drop(t);
        mark_view(&w, self.workspace_id, sequence(&w)?)?;
        w.commit().map_err(err)
    }
    pub fn lock_page(&self, id: u64, version: u64, locked: bool) -> Res<()> {
        let w = self.db.begin_write().map_err(err)?;
        let ws = self.workspace_id;
        let mut t = w.open_table(PAGES).map_err(err)?;
        let mut stored = current(&t, ws, id, version)?;
        let tx = sequence(&w)?;
        w.open_table(HISTORY)
            .map_err(err)?
            .insert((ws, id, version), encode(&stored.page)?.as_slice())
            .map_err(err)?;
        stored
            .page
            .managed
            .as_mut()
            .ok_or("手写页面始终受保护")?
            .locked = locked;
        stored.page.previous = version;
        stored.page.draft.version = tx;
        t.insert((ws, id), encode(&stored)?.as_slice())
            .map_err(err)?;
        drop(t);
        mark_view(&w, ws, tx)?;
        w.commit().map_err(err)
    }

    // Reconcile from the database, not from the last session's task list.
    // A missed turn, crash or missed maintenance tick needs no replay log.
    pub fn maintain_pages(&self) -> Res<usize> {
        let mut view = self.version()?;
        if !self.auto_pages_enabled()? {
            return Ok(0);
        }

        let ws = self.workspace_id;
        let mut snapshot = self.snapshot()?;
        if self.refresh_observations(&snapshot, view)? {
            view = self.version()?;
            if !self.auto_pages_enabled()? {
                return Ok(0);
            }
            snapshot = self.snapshot()?;
        }
        let mut existing = BTreeMap::new();
        let mut titles = BTreeSet::new();
        for p in self.stored_pages()? {
            titles.insert(p.page.draft.title.clone());
            if let Some(m) = &p.page.managed {
                existing.insert(m.key.clone(), p);
            }
        }
        let r = self.db.begin_read().map_err(err)?;
        let deny = r.open_table(DENY).map_err(err)?;
        let suppressed =
            |key: &str| -> Res<bool> { Ok(deny.get((ws, key)).map_err(err)?.is_some()) };
        let mut unique = BTreeMap::new();
        for id in &snapshot.usable {
            let n = &snapshot.rows[id];
            if !eligible(n) {
                continue;
            }
            let key = key_for(n)?;
            if !suppressed(&key)? {
                unique.insert(key, n);
            }
        }
        let mut plans = vec![];
        let mut groups: BTreeMap<&str, Vec<Reference>> = BTreeMap::new();
        for (key, n) in unique {
            let topic = topic(n);
            let title = existing
                .get(&key)
                .map(|p| p.page.draft.title.clone())
                .unwrap_or_else(|| format!("{topic} · 记录 #{}", n.id));
            if !existing.contains_key(&key) && titles.contains(&title) {
                continue;
            }
            plans.push(Plan {
                key,
                title: title.clone(),
                kind: PageKind::Note,
                references: vec![Reference {
                    id: n.id,
                    version: n.tx,
                    note: None,
                }],
            });
            groups.entry(topic).or_default().push(Reference {
                id: n.id,
                version: n.tx,
                note: Some(title),
            });
        }
        for (topic, mut refs) in groups {
            refs.sort_by_key(|item| item.id);
            for (part, chunk) in refs.chunks(24).enumerate() {
                let key = format!("page/wiki/{topic}/{part}");
                if suppressed(&key)? || chunk.len() < 2 && !existing.contains_key(&key) {
                    continue;
                }
                let title = if part == 0 {
                    format!("{topic} · Wiki")
                } else {
                    format!("{topic} · Wiki {}", part + 1)
                };
                if !existing.contains_key(&key) && titles.contains(&title) {
                    continue;
                }
                plans.push(Plan {
                    key,
                    title,
                    kind: PageKind::Wiki,
                    references: chunk.to_vec(),
                });
            }
        }
        let at = now();
        let mut pending = vec![];
        for plan in plans {
            let old = existing.remove(&plan.key);
            if let Some(s) = &old {
                let m = s.page.managed.as_ref().unwrap();
                if m.locked {
                    continue;
                }
                if m.references == plan.references {
                    // A human annotation is not evidence the worker can renew.
                    if !s.page.draft.sources.is_empty()
                        || !s.page.draft.markdown.is_empty()
                        || s.page.draft.review_days == 0
                        || at
                            < s.page
                                .updated
                                .saturating_add(u64::from(s.page.draft.review_days) * 86400)
                    {
                        continue;
                    }
                }
            }
            pending.push((plan, old));
            if pending.len() == 32 {
                break;
            }
        }
        if pending.is_empty() {
            return Ok(0);
        }
        let w = self.db.begin_write().map_err(err)?;
        let latest =
            meta_num(&w, &format!("memory.view.{ws}"))?.max(meta_num(&w, "memory.view.0")?);
        if latest != view || !self.enabled.load(std::sync::atomic::Ordering::Acquire) {
            return Ok(0);
        }
        let count = pending.len();
        let mut t = w.open_table(PAGES).map_err(err)?;
        for (plan, old) in pending {
            let tx = sequence(&w)?;
            let mut s = if let Some(mut old) = old {
                let d = &old.page.draft;
                w.open_table(HISTORY)
                    .map_err(err)?
                    .insert((ws, d.id, d.version), encode(&old.page)?.as_slice())
                    .map_err(err)?;
                old.page.previous = d.version;
                old.page.draft.version = tx;
                old
            } else {
                Stored {
                    hashes: BTreeMap::new(),
                    page: MemoryPage {
                        draft: PageDraft {
                            id: tx,
                            version: tx,
                            kind: plan.kind,
                            title: plan.title,
                            markdown: String::new(),
                            sources: vec![],
                            review_days: 90,
                        },
                        updated: at,
                        previous: 0,
                        review_reason: None,
                        managed: None,
                        generated: String::new(),
                    },
                }
            };
            if s.page.draft.markdown.is_empty() && s.page.draft.sources.is_empty() {
                s.page.updated = at;
            }
            s.page.managed = Some(Managed {
                key: plan.key,
                references: plan.references,
                verified: at,
                locked: false,
            });
            t.insert((ws, s.page.draft.id), encode(&s)?.as_slice())
                .map_err(err)?;
            mark_view(&w, ws, tx)?;
        }
        drop(t);
        w.commit().map_err(err)?;
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn remember(s: &MemoryStore, value: &str) -> u64 {
        let (id, active) = s
            .remember_from_turn(
                "decision",
                "decision",
                value,
                s.memory_epoch().unwrap(),
                Some(&format!("记住：{value}")),
            )
            .unwrap();
        assert!(active);
        id
    }
    #[test]
    fn automatic_notes_and_wiki_respect_user_edits_switch_and_tombstones() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("db");
        let s = MemoryStore::open(&db, dir.path()).unwrap();
        let other = MemoryStore::open(&db, &dir.path().join("other")).unwrap();
        s.set_auto_pages(false).unwrap();
        assert!(other.auto_pages_enabled().unwrap());
        remember(&s, "部署前先跑冒烟测试");
        remember(&s, "部署后监控错误率");
        assert_eq!(s.maintain_pages().unwrap(), 0);
        s.set_auto_pages(true).unwrap();
        assert_eq!(s.maintain_pages().unwrap(), 3);
        assert_eq!(s.maintain_pages().unwrap(), 0);
        let wiki = || {
            s.memory_pages()
                .unwrap()
                .into_iter()
                .find(|p| p.draft.kind == PageKind::Wiki)
                .unwrap()
        };
        let mut p = wiki();
        assert!(p.generated.contains("[[发布部署"));
        p.draft.markdown = "人工批注".into();
        let d = s.save_page(p.draft).unwrap().draft;
        s.lock_page(d.id, d.version, true).unwrap();
        remember(&s, "部署失败立即回滚");
        assert_eq!(s.maintain_pages().unwrap(), 1);
        assert!(!wiki().generated.contains("立即回滚"));
        s.lock_page(d.id, wiki().draft.version, false).unwrap();
        assert_eq!(s.maintain_pages().unwrap(), 1);
        assert_eq!(wiki().draft.markdown, "人工批注");
        assert!(wiki().generated.contains("立即回滚"));
        let note = s
            .memory_pages()
            .unwrap()
            .into_iter()
            .find(|p| p.draft.kind == PageKind::Note && p.generated.contains("立即回滚"))
            .unwrap();
        s.delete_page(note.draft.id, note.draft.version).unwrap();
        assert!(!wiki().generated.contains("立即回滚"));
        s.maintain_pages().unwrap();
        assert_eq!(s.memory_pages().unwrap().len(), 3);
        assert!(other.memory_pages().unwrap().is_empty());
    }
    #[test]
    fn renew_only_unannotated_pages_and_do_not_repeat_facts_in_a_request() {
        let dir = tempfile::tempdir().unwrap();
        let s = MemoryStore::open(&dir.path().join("db"), dir.path()).unwrap();
        remember(&s, "部署使用金丝雀发布");
        s.maintain_pages().unwrap();
        let expire = || {
            let mut stored = s.stored_pages().unwrap().pop().unwrap();
            stored.page.updated = now() - 91 * 86400;
            let w = s.db.begin_write().unwrap();
            w.open_table(PAGES)
                .unwrap()
                .insert(
                    (s.workspace_id, stored.page.draft.id),
                    encode(&stored).unwrap().as_slice(),
                )
                .unwrap();
            w.commit().unwrap();
        };
        expire();
        assert!(s.memory_pages().unwrap()[0].review_reason.is_some());
        assert_eq!(s.maintain_pages().unwrap(), 1);
        let mut p = s.memory_pages().unwrap().pop().unwrap();
        assert!(p.review_reason.is_none());
        assert_eq!(
            s.request_memory("部署使用金丝雀发布")
                .unwrap()
                .matches("部署使用金丝雀发布")
                .count(),
            1
        );
        p.draft.markdown = "注意时间窗口".into();
        s.save_page(p.draft).unwrap();
        expire();
        assert_eq!(s.maintain_pages().unwrap(), 0);
        assert!(s.memory_pages().unwrap()[0].review_reason.is_some());
        assert!(!s
            .request_memory("注意时间窗口")
            .unwrap()
            .contains("注意时间窗口"));
    }

    #[test]
    fn guesses_never_publish_and_erased_evidence_cannot_be_replayed() {
        let dir = tempfile::tempdir().unwrap();
        let s = MemoryStore::open(&dir.path().join("db"), dir.path()).unwrap();
        let (_, active) = s
            .remember_from_turn(
                "fact",
                "test",
                "模型猜测",
                s.memory_epoch().unwrap(),
                Some("你好"),
            )
            .unwrap();
        assert!(!active);
        assert_eq!(s.maintain_pages().unwrap(), 0);
        remember(&s, "发布使用灰度窗口");
        assert_eq!(s.maintain_pages().unwrap(), 1);
        assert!(s
            .page_hits("灰度窗口", 2, 1024)
            .unwrap()
            .contains("灰度窗口"));
        s.clear("facts").unwrap();
        assert!(s
            .remember_from_turn(
                "experience",
                "test",
                "发布使用灰度窗口",
                s.memory_epoch().unwrap(),
                Some("记住：发布使用灰度窗口")
            )
            .is_err());
        assert!(s.page_hits("灰度窗口", 2, 1024).unwrap().is_empty());
        assert!(s
            .memory_pages()
            .unwrap()
            .iter()
            .all(|p| p.generated.is_empty()));
    }
}
