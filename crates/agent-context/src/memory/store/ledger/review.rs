use super::*;

impl MemoryStore {
    /// Review is intentionally absent from the model tool registry.
    pub fn review(
        &self,
        id: u64,
        expected: u64,
        decision: Decision,
        effective: Option<u64>,
    ) -> Res<Revision> {
        self.review_at(id, expected, decision, effective, None)
    }
    pub fn review_at(
        &self,
        id: u64,
        expected: u64,
        decision: Decision,
        effective: Option<u64>,
        view: Option<u64>,
    ) -> Res<Revision> {
        let w = self.db.begin_write().map_err(err)?;
        let ws = self.workspace_id;
        let mut n = get(&w, ws, id)?;
        if n.retain_until.is_some_and(|d| d <= now()) {
            return Err("memory expired".into());
        }
        if n.tx != expected {
            return Err("memory changed, reload before reviewing".into());
        }
        if matches!(n.state, State::Retracted | State::Superseded) {
            return Err("terminal memory version".into());
        }
        let tx = sequence(&w)?;
        let at = effective.unwrap_or_else(now);
        match decision {
            Decision::Invalidate => {
                n.state = State::Stale;
                n.reason = "source changed".into();
            }
            Decision::Archive => {
                n.state = State::Archived;
                n.reason = "archived".into();
            }
            Decision::Retract => {
                n.state = State::Retracted;
                n.reason = "retracted".into();
            }
            Decision::Recheck if n.layer == Layer::Evidence => {
                n.state = State::Active;
                n.reason = "source verified".into();
                n.verified_at = Some(now());
            }
            Decision::Confirm | Decision::Replace | Decision::Recheck => {
                if !matches!(n.layer, Layer::Fact | Layer::Preference | Layer::Procedure) {
                    return Err("unsupported decision".into());
                }
                validate("value", &n.value)?;
                if !n.files.is_empty() && !self.files_match(&n, &mut HashMap::new()) {
                    return Err(
                        "source file changed, inspect the new file and correct the assertion"
                            .into(),
                    );
                }
                if n.valid_until.is_some_and(|end| end <= at) {
                    return Err("empty validity interval".into());
                }
                let replaces =
                    matches!(decision, Decision::Replace) || n.layer == Layer::Preference;
                if replaces && n.slot() {
                    for mut old in scoped_heads(&w, ws)? {
                        if old.id == id
                            || old.layer != n.layer
                            || old.subject != n.subject
                            || old.predicate != n.predicate
                            || old.conditions != n.conditions
                            || old.state != State::Active
                            || !old.in_range(at)
                        {
                            continue;
                        }
                        if old.tx > view.unwrap_or(expected) {
                            return Err(
                                "conflicting memory changed, reload before reviewing".into()
                            );
                        }
                        old.valid_until = Some(at);
                        old.reason = format!("superseded by {id}");
                        if old.valid_from == Some(at) {
                            old.state = State::Superseded;
                        }
                        save(&w, ws, tx, &mut old)?;
                    }
                }
                if matches!(n.state, State::Candidate | State::Tentative) || effective.is_some() {
                    n.valid_from = Some(at);
                }
                let eid = source(&w, ws, tx, "confirmation", "user", &n.text(), Basis::User)?;
                if n.layer == Layer::Procedure {
                    for g in &mut n.support {
                        g.push(eid);
                    }
                } else {
                    n.basis = Basis::User;
                    n.support.push(vec![eid]);
                }
                if n.state == State::Tentative {
                    n.recheck_after = None;
                }
                n.state = State::Active;
                n.verified_at = Some(now());
                n.confidence = 1.;
                n.reason = if replaces {
                    "user replacement"
                } else {
                    "user confirmation"
                }
                .into();
                if n.layer == Layer::Preference {
                    let key = persona_row_key(PersonaScope::Workspace, ws, &n.predicate);
                    w.open_table(PERSONA)
                        .map_err(err)?
                        .insert(key.as_str(), n.value.as_bytes())
                        .map_err(err)?;
                }
            }
        }
        if n.layer == Layer::Preference && n.state != State::Active {
            let key = persona_row_key(PersonaScope::Workspace, ws, &n.predicate);
            let mut prefs = w.open_table(PERSONA).map_err(err)?;
            let matched = prefs
                .get(key.as_str())
                .map_err(err)?
                .is_some_and(|v| v.value() == n.value.as_bytes());
            if matched {
                prefs.remove(key.as_str()).map_err(err)?;
            }
        }
        save(&w, ws, tx, &mut n)?;
        if matches!(n.layer, Layer::Fact | Layer::Procedure) {
            self.project(&w, &n)?;
        }
        w.commit().map_err(err)?;
        Ok(n)
    }
}
