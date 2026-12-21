//! User-initiated, portable snapshots. Imported Markdown never confers ledger trust.
use super::*;
const MAX: usize = 32 * 1024 * 1024;
#[derive(Serialize, Deserialize)]
struct Archive {
    format: String,
    workspace: String,
    pages: Vec<Vec<Edition>>,
}
#[derive(Serialize, Deserialize)]
struct Edition {
    draft: PageDraft,
    updated: u64,
}
impl MemoryStore {
    pub fn backup_pages(&self) -> Res<String> {
        let r = self.db.begin_read().map_err(err)?;
        let ws = self.workspace_id;
        let snap = Snapshot::load(&r, ws, None)?;
        let heads = r.open_table(PAGES).map_err(err)?;
        let history = r.open_table(HISTORY).map_err(err)?;
        let mut pages = Vec::new();
        for row in heads.range((ws, 0)..=(ws, u64::MAX)).map_err(err)? {
            let mut page = decode::<Stored>(row.map_err(err)?.1.value())?.page;
            let mut editions = vec![];
            loop {
                page.hydrate(&snap);
                let prev = page.previous;
                let id = page.draft.id;
                page.draft.markdown = page.combined();
                if page.draft.markdown.is_empty() {
                    page.draft.markdown = "（原始依据已不可用）".into();
                }
                validate_page(&mut page.draft, 196608)?;
                editions.push(Edition {
                    draft: page.draft,
                    updated: page.updated,
                });
                if prev == 0 {
                    break;
                }
                page = decode(
                    history
                        .get((ws, id, prev))
                        .map_err(err)?
                        .ok_or("历史版本缺失")?
                        .value(),
                )?;
            }
            editions.reverse();
            pages.push(editions);
        }
        let json = serde_json::to_string(&Archive {
            format: "husk-knowledge-v1".into(),
            workspace: ws.to_string(),
            pages,
        })
        .map_err(err)?;
        if json.len() > MAX {
            return Err("知识库备份超过 32 MiB".into());
        }
        Ok(json)
    }

    pub fn restore_pages(&self, json: &str) -> Res<usize> {
        if json.len() > MAX {
            return Err("知识库备份超过 32 MiB".into());
        }
        let archive: Archive = serde_json::from_str(json).map_err(err)?;
        let ws = self.workspace_id;
        if archive.format != "husk-knowledge-v1" || archive.workspace != ws.to_string() {
            return Err("备份格式或工作区不符".into());
        }
        let w = self.db.begin_write().map_err(err)?;
        let mut heads = w.open_table(PAGES).map_err(err)?;
        let mut history = w.open_table(HISTORY).map_err(err)?;
        let mut titles = BTreeSet::new();
        for row in heads.range((ws, 0)..=(ws, u64::MAX)).map_err(err)? {
            titles.insert(
                decode::<Stored>(row.map_err(err)?.1.value())?
                    .page
                    .draft
                    .title,
            );
        }
        let mut count = 0;
        for editions in archive.pages {
            let first = editions.first().ok_or("空版本链")?;
            let title = first.draft.title.trim().to_owned();
            let kind = first.draft.kind;
            if !titles.insert(title.clone()) {
                continue;
            }
            let mut id = 0;
            let mut previous = 0;
            let len = editions.len();
            for (i, Edition { mut draft, updated }) in editions.into_iter().enumerate() {
                draft.id = 0;
                validate_page(&mut draft, 196608)?;
                if draft.title != title
                    || draft.kind != kind
                    || draft.sources.iter().any(|path| {
                        path.is_empty()
                            || path.len() > 1024
                            || path.chars().any(char::is_control)
                            || !Path::new(path)
                                .components()
                                .all(|c| matches!(c, std::path::Component::Normal(_)))
                    })
                {
                    return Err("备份页面或来源无效".into());
                }
                let tx = sequence(&w)?;
                if id == 0 {
                    id = tx;
                }
                draft.id = id;
                draft.version = tx;
                let page = MemoryPage {
                    draft,
                    updated: updated.min(now()),
                    previous,
                    review_reason: Some("从备份恢复，请核对正文和来源".into()),
                    managed: None,
                    generated: String::new(),
                };
                if i + 1 == len {
                    heads
                        .insert(
                            (ws, id),
                            encode(&Stored {
                                page,
                                hashes: BTreeMap::new(),
                            })?
                            .as_slice(),
                        )
                        .map_err(err)?;
                    mark_view(&w, ws, tx)?;
                } else {
                    history
                        .insert((ws, id, tx), encode(&page)?.as_slice())
                        .map_err(err)?;
                }
                previous = tx;
            }
            count += 1;
        }
        drop(history);
        drop(heads);
        w.commit().map_err(err)?;
        Ok(count)
    }
}
