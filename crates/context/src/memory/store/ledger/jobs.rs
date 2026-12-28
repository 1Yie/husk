use super::*;

impl MemoryStore {
    fn insert_episode_tx(
        &self,
        w: &WriteTransaction,
        tx: u64,
        mut e: Episode,
        evidence: u64,
        files: BTreeMap<String, String>,
    ) -> Res<u64> {
        let ws = self.workspace_id;
        e.workspace_id = ws;
        e.id = take_next_id(w)?;
        let mut n = Revision::new(
            e.id,
            Layer::Episode,
            "turn",
            &e.outcome,
            &e.task,
            Basis::Observed,
        );
        n.files = files;
        n.support = vec![vec![evidence]];
        n.valid_from = Some(e.created_at);
        save(w, ws, tx, &mut n)?;
        w.open_table(EPISODES)
            .map_err(err)?
            .insert(e.id, encode(&e)?.as_slice())
            .map_err(err)?;
        Ok(e.id)
    }
    pub(in crate::memory::store) fn append_episode(&self, e: Episode) -> Res<u64> {
        let w = self.db.begin_write().map_err(err)?;
        let ws = self.workspace_id;
        for row in w
            .open_table(EPISODES)
            .map_err(err)?
            .iter()
            .map_err(err)?
            .rev()
        {
            let other: Episode = decode(row.map_err(err)?.1.value())?;
            if other.workspace_id != ws {
                continue;
            }
            if other.task == e.task
                && other.outcome == e.outcome
                && other.files == e.files
                && other.correction == e.correction
                && e.created_at.abs_diff(other.created_at) <= EPISODE_DEDUPE_WINDOW
            {
                return Ok(other.id);
            }
            break;
        }
        let tx = sequence(&w)?;
        let raw = serde_json::to_string(&e).map_err(err)?;
        if looks_secret(&raw) {
            return Err("sensitive episode refused".into());
        }
        let eid = source(&w, ws, tx, "episode", "host", &raw, Basis::Observed)?;
        let id = self.insert_episode_tx(&w, tx, e, eid, BTreeMap::new())?;
        w.commit().map_err(err)?;
        Ok(id)
    }
    pub(in crate::memory) fn capture(
        &self,
        operation: Option<&str>,
        record: TurnRecord,
        task: String,
        tools: Vec<String>,
        expected: u64,
        extract: bool,
    ) -> Res<Option<Extraction>> {
        let ws = self.workspace_id;
        let mut files = BTreeMap::new();
        if extract {
            for path in record.files.iter().take(8) {
                if let Some((name, hash)) = self.file_digest(path) {
                    files.insert(name, hash);
                }
            }
        }
        let w = self.db.begin_write().map_err(err)?;
        self.check_epoch(&w, expected)?;
        let raw = serde_json::to_string(&record).map_err(err)?;
        let body = digest(raw.as_bytes());
        if w.open_table(DENY)
            .map_err(err)?
            .get((ws, format!("turn/{body}").as_str()))
            .map_err(err)?
            .is_some()
        {
            return Ok(None);
        }
        let op = operation.map(|id| digest(format!("turn/{id}").as_bytes()));
        if let Some(op) = &op {
            if receipt(&w, ws, op, &body)?.is_some() {
                return Ok(None);
            }
        }
        let tx = sequence(&w)?;
        let origin = operation.unwrap_or("local turn");
        let eid = source(&w, ws, tx, "turn", origin, &raw, Basis::Observed)?;
        let e = Episode {
            id: 0,
            workspace_id: ws,
            task,
            outcome: record.outcome.clone(),
            files: record.files.clone(),
            correction: record.correction.clone(),
            created_at: now(),
        };
        let id = self.insert_episode_tx(&w, tx, e, eid, files)?;
        if record.outcome == "success" {
            self.reconsider(&w, tx, id, &record.task)?;
        }
        if let Some(op) = op {
            remember_op(&w, ws, &op, &body, id)?;
        }
        if tools.len() >= 2 {
            let failed = tools.iter().any(|t| t.ends_with(" [failed]"));
            let steps = tools
                .iter()
                .map(|t| t.trim_end_matches(" [failed]").trim_end_matches(" [ok]"))
                .collect::<Vec<_>>()
                .join(" → ");
            let obs = source(&w, ws, tx, "tool sequence", origin, &steps, Basis::Observed)?;
            let mut run = Revision::new(
                take_next_id(&w)?,
                Layer::Episode,
                "workflow",
                if failed { "failed" } else { &record.outcome },
                &steps,
                Basis::Observed,
            );
            run.support = vec![vec![id, obs]];
            save(&w, ws, tx, &mut run)?;
            w.open_table(WORK)
                .map_err(err)?
                .insert((ws, run.id), 0)
                .map_err(err)?;
        }
        if extract {
            w.open_table(PENDING)
                .map_err(err)?
                .insert((ws, id), (now() + 300, tx, expected))
                .map_err(err)?;
        }
        w.commit().map_err(err)?;
        Ok(extract.then_some(Extraction {
            id,
            record,
            token: tx,
            epoch: expected,
        }))
    }

    pub(in crate::memory) fn recover_extraction(&self) -> Res<Option<Extraction>> {
        let ws = self.workspace_id;
        let w = self.db.begin_write().map_err(err)?;
        let mut jobs = w.open_table(PENDING).map_err(err)?;
        let next = jobs
            .range((ws, 0)..=(ws, u64::MAX))
            .map_err(err)?
            .find_map(|job| {
                job.ok()
                    .and_then(|(k, v)| (v.value().0 <= now()).then_some((k.value().1, v.value().2)))
            });
        let Some((id, epoch)) = next else {
            return Ok(None);
        };
        self.check_epoch(&w, epoch)?;
        let ep = get(&w, ws, id)?;
        let input = get(&w, ws, ep.parents().next().ok_or("missing turn")?)?;
        let record = serde_json::from_str(&input.value).map_err(err)?;
        let token = sequence(&w)?;
        jobs.insert((ws, id), (now() + 300, token, epoch))
            .map_err(err)?;
        drop(jobs);
        w.commit().map_err(err)?;
        Ok(Some(Extraction {
            id,
            record,
            token,
            epoch,
        }))
    }
    pub(in crate::memory) fn publish(
        &self,
        job: Extraction,
        summary: Option<String>,
        items: Vec<Proposal>,
    ) -> Res<()> {
        let ws = self.workspace_id;
        let w = self.db.begin_write().map_err(err)?;
        self.check_epoch(&w, job.epoch)?;
        let (expiry, token, _) = w
            .open_table(PENDING)
            .map_err(err)?
            .remove((ws, job.id))
            .map_err(err)?
            .ok_or("revoked job")?
            .value();
        if token != job.token || expiry < now() {
            return Err("lease expired".into());
        }
        let tx = sequence(&w)?;
        if let Some(task) = summary.filter(|v| !looks_secret(v)) {
            let mut t = w.open_table(EPISODES).map_err(err)?;
            let mut ep: Episode = decode(
                t.get(job.id)
                    .map_err(err)?
                    .ok_or("missing episode")?
                    .value(),
            )?;
            ep.task = task;
            t.insert(job.id, encode(&ep)?.as_slice()).map_err(err)?;
        }
        for p in items {
            match self.candidate(&w, tx, &p, vec![vec![job.id]]) {
                Err(e) if e == "memory suppressed" => continue,
                result => {
                    result?;
                }
            }
        }
        w.commit().map_err(err)
    }

    /// Run a bounded page of durable maintenance. Compute status again on reads
    /// so an overdue worker never makes a stale proof admissible.
    pub fn maintain(&self, limit: usize) -> Res<usize> {
        let ws = self.workspace_id;
        let jobs = {
            let r = self.db.begin_read().map_err(err)?;
            let t = r.open_table(WORK).map_err(err)?;
            let jobs = t
                .range((ws, 0)..=(ws, u64::MAX))
                .map_err(err)?
                .filter_map(|r| {
                    r.ok()
                        .and_then(|(k, v)| (v.value() <= now()).then_some(k.value().1))
                })
                .take(limit.min(64))
                .collect::<Vec<_>>();
            jobs
        };
        let mut done = 0;
        for id in jobs {
            let w = self.db.begin_write().map_err(err)?;
            if !self.enabled.load(std::sync::atomic::Ordering::Acquire) {
                break;
            }
            let due = w
                .open_table(WORK)
                .map_err(err)?
                .remove((ws, id))
                .map_err(err)?
                .map(|v| v.value());
            if due.is_none_or(|d| d > now()) {
                continue;
            }
            let mut n = get(&w, ws, id)?;
            let tx = sequence(&w)?;
            if n.retain_until.is_some_and(|d| d <= now()) {
                self.erase_nodes(&w, ws, vec![id])?;
            } else if n.layer == Layer::Episode && n.subject == "workflow" {
                let rows = scoped_heads(&w, ws)?;
                if n.predicate == "success" {
                    let runs: Vec<_> = rows
                        .iter()
                        .rev()
                        .filter(|r| {
                            r.layer == Layer::Episode
                                && r.subject == "workflow"
                                && r.value == n.value
                        })
                        .take_while(|r| r.predicate == "success")
                        .take(2)
                        .map(|r| r.id)
                        .collect();
                    if runs.len() == 2 {
                        match self.candidate(
                            &w,
                            tx,
                            &Proposal {
                                layer: Layer::Procedure,
                                subject: "workflow".into(),
                                predicate: "steps".into(),
                                value: n.value.clone(),
                            },
                            vec![runs],
                        ) {
                            Err(e) if e == "memory suppressed" => (),
                            res => {
                                res?;
                            }
                        }
                    }
                } else {
                    for mut proc in rows.into_iter().filter(|r| {
                        r.layer == Layer::Procedure
                            && r.value == n.value
                            && matches!(r.state, State::Active | State::Candidate)
                    }) {
                        proc.state = State::Stale;
                        proc.reason = "failed workflow validation".into();
                        proc.contradicts.push(id);
                        save(&w, ws, tx, &mut proc)?;
                    }
                }
            } else if n.due().is_some_and(|d| d <= now())
                && matches!(n.state, State::Active | State::Tentative)
            {
                n.state = State::Stale;
                n.reason = "verification due".into();
                save(&w, ws, tx, &mut n)?;
            } else {
                if let Some(at) = n.due().into_iter().chain(n.retain_until).min() {
                    w.open_table(WORK)
                        .map_err(err)?
                        .insert((ws, id), at)
                        .map_err(err)?;
                }
                for child in dependents(&w, ws, id)? {
                    w.open_table(WORK)
                        .map_err(err)?
                        .insert((ws, child), 0)
                        .map_err(err)?;
                }
            }
            w.commit().map_err(err)?;
            done += 1;
        }
        Ok(done)
    }
}
