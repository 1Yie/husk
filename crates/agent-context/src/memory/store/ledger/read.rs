use super::*;

impl MemoryStore {
    // The only source of paths is the host's write tracker. Model output
    // may select a tracked path, never introduce a file to open.
    pub(super) fn file_digest(&self, path: &str) -> Option<(String, String)> {
        self.tracked_bytes(path)
            .map(|(name, bytes)| (name, digest(&bytes)))
    }
    pub(super) fn tracked_bytes(&self, path: &str) -> Option<(String, Vec<u8>)> {
        use std::io::Read;
        const LIMIT: u64 = 1024 * 1024;
        let root = self.workspace_root.canonicalize().ok()?;
        let raw = root.join(path);
        let rel = raw.strip_prefix(&root).ok()?;
        if !rel
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
            || raw.canonicalize().ok()? != raw
        {
            return None;
        }
        let meta = raw.symlink_metadata().ok()?;
        if !meta.is_file() || meta.len() > LIMIT {
            return None;
        }
        let mut bytes = vec![];
        std::fs::File::open(&raw)
            .ok()?
            .take(LIMIT + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() as u64 != meta.len() {
            return None;
        }
        Some((rel.to_str()?.to_owned(), bytes))
    }
    pub(super) fn files_match(
        &self,
        n: &Revision,
        cache: &mut HashMap<String, Option<String>>,
    ) -> bool {
        n.files.iter().all(|(path, hash)| {
            if cache.len() >= 32 && !cache.contains_key(path) {
                return false;
            }
            cache
                .entry(path.clone())
                .or_insert_with(|| self.file_digest(path).map(|(_, h)| h))
                .as_ref()
                == Some(hash)
        })
    }
    fn check_files(&self, s: &mut Snapshot) {
        let mut cache = HashMap::new();
        for n in s.rows.values_mut().rev().filter(|n| {
            n.layer == Layer::Fact
                && matches!(n.state, State::Active | State::Tentative)
                && !n.files.is_empty()
        }) {
            if !self.files_match(n, &mut cache) {
                n.state = State::Stale;
                n.reason = "file digest changed or unavailable".into();
            }
        }
    }

    pub(in crate::memory::store) fn snapshot(&self) -> Res<Snapshot> {
        let mut context = BTreeMap::from([
            ("os".into(), std::env::consts::OS.into()),
            ("arch".into(), std::env::consts::ARCH.into()),
        ]);
        if let Ok(Some(branch)) = crate::git::worktree_branch(&self.workspace_root) {
            context.insert("branch".into(), branch);
        }
        self.snapshot_at(now(), None, &context)
    }
    fn snapshot_at(
        &self,
        at: u64,
        known: Option<u64>,
        conditions: &BTreeMap<String, String>,
    ) -> Res<Snapshot> {
        let r = self.db.begin_read().map_err(err)?;
        let mut s = Snapshot::load(&r, self.workspace_id, known)?;
        if known.is_none() {
            self.check_files(&mut s);
        }
        let clock = if known.is_none() {
            now()
        } else {
            s.rows
                .values()
                .map(|n| n.recorded_at)
                .max()
                .unwrap_or_default()
        };
        s.evaluate(at, clock, conditions);
        Ok(s)
    }
    /// World time is UTC seconds. Transaction time is the returned commit ID.
    pub fn knowledge_at(
        &self,
        valid_at: u64,
        known_at: Option<u64>,
        conditions: &BTreeMap<String, String>,
    ) -> Res<Vec<Revision>> {
        let s = self.snapshot_at(valid_at, known_at, conditions)?;
        Ok(s.rows
            .into_values()
            .filter(|n| {
                s.usable.contains(&n.id)
                    && matches!(n.layer, Layer::Fact | Layer::Procedure | Layer::Preference)
            })
            .collect())
    }
    pub fn explain(&self, id: u64) -> Res<Explanation> {
        let r = self.db.begin_read().map_err(err)?;
        let ws = self.workspace_id;
        let mut s = Snapshot::load(&r, ws, None)?;
        self.check_files(&mut s);
        let context = s
            .rows
            .get(&id)
            .ok_or("memory unavailable")?
            .conditions
            .clone();
        s.evaluate(now(), now(), &context);
        let log = r.open_table(LOG).map_err(err)?;
        let hydrate = |node: &Revision| -> Res<Revision> {
            if node.layer != Layer::Evidence {
                return Ok(node.clone());
            }
            let raw = log
                .get((ws, node.id, node.tx))
                .map_err(err)?
                .ok_or("missing evidence")?;
            decode(raw.value())
        };
        let current = hydrate(s.rows.get(&id).ok_or("memory unavailable")?)?;
        let history = r
            .open_table(LOG)
            .map_err(err)?
            .range((ws, id, 0)..=(ws, id, u64::MAX))
            .map_err(err)?
            .map(|row| decode(row.map_err(err)?.1.value()))
            .collect::<Res<Vec<_>>>()?;
        let mut inputs = Vec::new();
        let mut seen = HashSet::new();
        let mut pending: Vec<_> = current
            .parents()
            .chain(current.contradicts.iter().copied())
            .chain(current.replaces)
            .collect();
        while let Some(input) = pending.pop() {
            if !seen.insert(input) {
                continue;
            }
            if let Some(node) = s.rows.get(&input) {
                pending.extend(node.parents());
                inputs.push(hydrate(node)?);
            }
        }
        let tier = match current.layer {
            Layer::Evidence => "archive",
            _ if !s.usable.contains(&id) => "cold",
            Layer::Preference => "hot",
            _ => "warm",
        };
        let next = match current.state {
            State::Disputed => Some("核对冲突记录及各自的来源，再决定采纳哪个值。"),
            State::Tentative => Some("相关时自动作为线索提供，使用前需核实。"),
            State::Candidate => Some("请对照来源核实内容和适用条件。"),
            State::Stale => Some("请重新验证来源及其依赖，过期记录已暂停使用。"),
            State::Active if !s.usable.contains(&id) => Some("尚未进入有效期或当前条件不匹配。"),
            _ => None,
        };
        let assessment = next.map(|next| Assessment {
            layer: Layer::Assessment,
            next,
            missing: current
                .parents()
                .filter(|p| !s.usable.contains(p))
                .collect(),
        });
        let view = r
            .open_table(META)
            .map_err(err)?
            .get(format!("memory.view.{ws}").as_str())
            .map_err(err)?
            .map(|v| v.value().try_into().map(u64::from_be_bytes).map_err(err))
            .transpose()?
            .unwrap_or_default()
            .to_string();
        Ok(Explanation {
            view,
            assessment,
            current,
            history,
            inputs,
            tier,
        })
    }
}
