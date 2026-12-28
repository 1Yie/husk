use super::*;

impl MemoryStore {
    pub(in crate::memory::store) fn erase_nodes(
        &self,
        w: &WriteTransaction,
        ws: u64,
        roots: Vec<u64>,
    ) -> Res<()> {
        if roots.is_empty() {
            return Ok(());
        }
        bump(w, &epoch(ws))?;
        let tx = sequence(w)?;
        w.open_table(META)
            .map_err(err)?
            .insert(
                format!("memory.view.{ws}").as_str(),
                tx.to_be_bytes().as_slice(),
            )
            .map_err(err)?;
        w.open_table(PENDING)
            .map_err(err)?
            .retain_in((ws, 0)..=(ws, u64::MAX), |_, _| false)
            .map_err(err)?;
        // Forgetting a distilled item must also remove its source turn. A shared
        // turn can support several proposals; dependent proposals are revoked.
        let mut queue = VecDeque::from(roots);
        let mut turns = vec![];
        for &id in &queue {
            let item = get(w, ws, id)?;
            if matches!(item.layer, Layer::Fact | Layer::Preference) {
                for parent in item.parents() {
                    let input = get(w, ws, parent)?;
                    if input.layer == Layer::Episode && input.subject == "turn" {
                        turns.push(parent);
                    }
                }
            }
        }
        queue.extend(turns);
        let mut seen = BTreeSet::new();
        while let Some(id) = queue.pop_front() {
            if !seen.insert(id) {
                continue;
            }
            let n = get(w, ws, id)?;
            if n.layer == Layer::Evidence && n.predicate == "turn" {
                let key = format!("turn/{}", digest(n.value.as_bytes()));
                w.open_table(DENY)
                    .map_err(err)?
                    .insert((ws, key.as_str()), ())
                    .map_err(err)?;
            }
            let children = dependents(w, ws, id)?;
            for child in children {
                let mut dependent = get(w, ws, child)?;
                // Preserve an independent proof, e.g. a separate user confirmation.
                // Scrub references to the erased proof from every historical view.
                let old_parents: BTreeSet<_> = dependent.parents().collect();
                dependent.support.retain(|group| !group.contains(&id));
                if dependent.support.is_empty() {
                    queue.push_back(child);
                    continue;
                }
                let retained: BTreeSet<_> = dependent.parents().collect();
                for parent in old_parents.difference(&retained) {
                    w.open_table(EDGES)
                        .map_err(err)?
                        .remove((ws, *parent, child))
                        .map_err(err)?;
                }
                let mut log = w.open_table(LOG).map_err(err)?;
                let versions = log
                    .range((ws, child, 0)..=(ws, child, u64::MAX))
                    .map_err(err)?
                    .map(|row| decode::<Revision>(row.map_err(err)?.1.value()))
                    .collect::<Res<Vec<_>>>()?;
                for mut rev in versions {
                    rev.support.retain(|group| !group.contains(&id));
                    if rev.support.is_empty() {
                        log.remove((ws, child, rev.tx)).map_err(err)?;
                    } else {
                        log.insert((ws, child, rev.tx), encode(&rev)?.as_slice())
                            .map_err(err)?;
                    }
                }
                w.open_table(HEAD)
                    .map_err(err)?
                    .insert((ws, child), encode(&dependent)?.as_slice())
                    .map_err(err)?;
            }
            if matches!(n.layer, Layer::Fact | Layer::Procedure | Layer::Preference) {
                w.open_table(DENY)
                    .map_err(err)?
                    .insert((ws, fingerprint(&n)?.as_str()), ())
                    .map_err(err)?;
            }
            for parent in n.parents() {
                w.open_table(EDGES)
                    .map_err(err)?
                    .remove((ws, parent, id))
                    .map_err(err)?;
                if !seen.contains(&parent)
                    && dependents(w, ws, parent)?.is_empty()
                    && get(w, ws, parent)?.layer == Layer::Evidence
                {
                    queue.push_back(parent);
                }
            }
            w.open_table(HEAD)
                .map_err(err)?
                .remove((ws, id))
                .map_err(err)?;
            w.open_table(LOG)
                .map_err(err)?
                .retain_in((ws, id, 0)..=(ws, id, u64::MAX), |_, _| false)
                .map_err(err)?;
            w.open_table(WORK)
                .map_err(err)?
                .remove((ws, id))
                .map_err(err)?;
            w.open_table(FACTS).map_err(err)?.remove(id).map_err(err)?;
            w.open_table(EPISODES)
                .map_err(err)?
                .remove(id)
                .map_err(err)?;
            if n.layer == Layer::Preference && n.state == State::Active && n.in_range(now()) {
                let key = persona_row_key(
                    if ws == GLOBAL {
                        PersonaScope::Global
                    } else {
                        PersonaScope::Workspace
                    },
                    ws,
                    &n.predicate,
                );
                w.open_table(PERSONA)
                    .map_err(err)?
                    .remove(key.as_str())
                    .map_err(err)?;
            }
        }
        Ok(())
    }
    pub(in crate::memory::store) fn erase_persona_history(
        &self,
        w: &WriteTransaction,
        scope: PersonaScope,
        key: &str,
    ) -> Res<bool> {
        let ws = if scope == PersonaScope::Global {
            GLOBAL
        } else {
            self.workspace_id
        };
        let ids: Vec<_> = scoped_heads(w, ws)?
            .into_iter()
            .filter(|n| n.layer == Layer::Preference && n.predicate == key)
            .map(|n| n.id)
            .collect();
        let found = !ids.is_empty();
        self.erase_nodes(w, ws, ids)?;
        Ok(found)
    }

    pub(in crate::memory::store) fn clear_history(
        &self,
        w: &WriteTransaction,
        what: &str,
    ) -> Res<()> {
        let ws = self.workspace_id;
        let roots = scoped_heads(w, ws)?
            .into_iter()
            .filter(|n| match what {
                "all" => true,
                "facts" => matches!(n.layer, Layer::Fact | Layer::Procedure | Layer::Assessment),
                "persona" => n.layer == Layer::Preference,
                "episodes" => n.layer == Layer::Episode,
                _ => false,
            })
            .map(|n| n.id)
            .collect();
        self.erase_nodes(w, ws, roots)?;
        if matches!(what, "all" | "persona") {
            let roots = scoped_heads(w, GLOBAL)?.iter().map(|n| n.id).collect();
            self.erase_nodes(w, GLOBAL, roots)?;
        }
        Ok(())
    }
}
impl MemoryStore {
    pub(in crate::memory::store) fn erase_fact(&self, id: u64) -> Res<bool> {
        let w = self.db.begin_write().map_err(err)?;
        if w.open_table(HEAD)
            .map_err(err)?
            .get((self.workspace_id, id))
            .map_err(err)?
            .is_none()
        {
            return Ok(false);
        }
        let n = get(&w, self.workspace_id, id)?;
        if !matches!(
            n.layer,
            Layer::Fact | Layer::Procedure | Layer::Assessment | Layer::Preference
        ) {
            return Ok(false);
        }
        self.erase_nodes(&w, self.workspace_id, vec![id])?;
        w.commit().map_err(err)?;
        Ok(true)
    }
}
