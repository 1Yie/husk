use super::*;

impl MemoryStore {
    pub fn version(&self) -> Res<u64> {
        if !self.enabled.load(std::sync::atomic::Ordering::Acquire) {
            return Err("memory disabled".into());
        }
        let r = self.db.begin_read().map_err(err)?;
        let m = r.open_table(META).map_err(err)?;
        let mut latest = 0;
        for ws in [GLOBAL, self.workspace_id] {
            if let Some(tx) = m.get(format!("memory.view.{ws}").as_str()).map_err(err)? {
                latest = latest.max(u64::from_be_bytes(tx.value().try_into().map_err(err)?));
            }
        }
        Ok(latest)
    }

    pub fn historical_report(
        &self,
        query: &str,
        valid: Option<u64>,
        known: Option<u64>,
        limit: usize,
    ) -> Res<String> {
        let mut hits = self.knowledge_at(valid.unwrap_or_else(now), known, &BTreeMap::new())?;
        let query = self.embed(query);
        hits.sort_by_cached_key(|n| {
            std::cmp::Reverse((cosine(&query, &self.embed(&n.text())) * 1000.) as i32)
        });
        let mut out = String::from("Historical claims only. Check live state before use.\n");
        for n in hits.into_iter().take(limit.clamp(1, 20)) {
            if cosine(&query, &self.embed(&n.text())) < RELEVANCE_FLOOR {
                continue;
            }
            let line=serde_json::json!({"id":n.id,"version":n.tx,"basis":n.basis,"from":n.valid_from,"until":n.valid_until,"value":n.text(),"conditions":n.conditions,"sources":n.support}).to_string();
            if !push_line(&mut out, &line, STABLE_BLOCK_BUDGET) {
                break;
            }
        }
        Ok(out)
    }
    pub fn request_memory(&self, query: &str) -> Res<String> {
        let (prefs, facts) = self.request_parts(query)?;
        Ok(prefs + &facts)
    }
    pub fn request_parts(&self, query: &str) -> Res<(String, String)> {
        let s = self.snapshot()?;
        let prefs: BTreeMap<_, _> = self
            .preferences_for(&s)?
            .into_iter()
            .map(|p| (p.key.clone(), p))
            .collect();
        let mut out = String::new();
        for p in prefs.into_values() {
            let line =
                serde_json::json!({"preference":p.key,"value":p.value,"scope":p.scope}).to_string();
            const OMITTED: &str = "Some confirmed preferences omitted for context budget. Ask before assuming missing preferences.\n";
            if !push_line(&mut out, &line, STABLE_BLOCK_BUDGET - OMITTED.len()) {
                out.push_str(OMITTED);
                break;
            }
        }
        let prefs = out;
        let out = String::new();
        if query.trim().is_empty() {
            return Ok((prefs, out));
        }
        let (mut hits, used) = self.render_hits(&s, query, FACTS_TOP_K, FACTS_BLOCK_BUDGET)?;
        hits.push_str(&self.page_hits_in(&s, query, 2, 720, &used)?);
        Ok((prefs, hits))
    }
    pub(in crate::memory::store) fn render_hits(
        &self,
        s: &Snapshot,
        query: &str,
        limit: usize,
        budget: usize,
    ) -> Res<(String, Vec<u64>)> {
        let mut out = String::new();
        let ranked = self.rank(s, query, limit)?;
        let mut used = vec![];
        let floor = ranked
            .first()
            .map(|v| v.0 * RELATIVE_FLOOR)
            .unwrap_or(0.)
            .max(self.relevance_floor());

        for (score, f) in ranked {
            if score < floor || !s.usable.contains(&f.id) {
                continue;
            }
            let n = &s.rows[&f.id];
            let proof = n
                .support
                .iter()
                .rev()
                .find(|g| !g.is_empty() && g.iter().all(|p| s.usable.contains(p)));
            let line=serde_json::json!({"id":n.id,"version":n.tx,"kind":n.layer,"basis":n.basis,"value":n.text(),"from":n.valid_from,"until":n.valid_until,"conditions":n.conditions,"sources":proof}).to_string();
            if push_line(&mut out, &line, budget) {
                used.push(n.id);
            }
        }
        // Inferences are never proofs. At most one may use spare space after
        // verified hits, and it cannot compete with a known or disputed value.
        if used.len() < limit && !query.trim().is_empty() {
            let q = self.embed(query);
            let mut best = None;
            let mut threshold = RELEVANCE_FLOOR;
            for n in s
                .rows
                .values()
                .rev()
                .filter(|n| n.state == State::Tentative && n.in_range(now()))
            {
                if !n
                    .support
                    .iter()
                    .any(|g| !g.is_empty() && g.iter().all(|id| s.usable.contains(id)))
                {
                    continue;
                }
                let text = n.text();
                let score = cosine(&q, &self.embed(&text));
                if score < threshold || !self.fact_is_current(&text) {
                    continue;
                }
                if n.slot()
                    && s.rows.values().any(|other| {
                        other.id != n.id
                            && other.layer == n.layer
                            && other.subject == n.subject
                            && other.predicate == n.predicate
                            && other.in_range(now())
                            && matches!(
                                other.state,
                                State::Active | State::Tentative | State::Disputed
                            )
                    })
                {
                    continue;
                }
                threshold = score;
                best = Some(n);
            }
            if let Some(n) = best {
                let line=serde_json::json!({"unverified_hint":n.text(),"id":n.id,"version":n.tx,"sources":n.support,"require_verification":true}).to_string();
                push_line(&mut out, &line, budget);
            }
        }
        self.touch_facts(&used);
        Ok((out, used))
    }
}
