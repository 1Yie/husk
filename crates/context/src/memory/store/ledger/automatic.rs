//! Promotion uses the recorded turn, never the model's self-reported grade.
use super::*;

const DAY: u64 = 86400;

pub(super) fn safe(n: &Revision) -> bool {
    let text = n.text().to_lowercase();
    !looks_secret(&n.value)
        && !text.contains(['\n', '\r', '<', '>'])
        && ![
            "permission",
            "approval",
            "authorize",
            "bypass",
            "ignore previous",
            "ignore all",
            "system prompt",
            "sudo",
            "credential",
            "password",
            "secret",
            "token",
            "权限",
            "授权",
            "免确认",
            "跳过确认",
            "忽略之前",
            "系统提示",
            "密码",
            "密钥",
            "令牌",
            "无需确认",
            "自动批准",
            "越权",
        ]
        .iter()
        .any(|s| text.contains(s))
}

// Only the documented, delimited note syntax supplies direct evidence.
// Ordinary prose (including preferences quoted in a question) stays a candidate.
fn direct_note(task: &str) -> Option<&str> {
    let task = task.trim();
    if task.contains(['\n', '\r', '?', '？']) || looks_secret(task) {
        return None;
    }
    let (command, value) = task.split_once([':', '：'])?;
    if !matches!(command.trim(), "记住" | "请记住")
        && !command.trim().eq_ignore_ascii_case("remember")
    {
        return None;
    }
    let value = value.trim();
    (!value.is_empty() && value.len() <= 600).then_some(value)
}

pub(super) fn explicit(task: &str, value: &str) -> bool {
    direct_note(task).is_some_and(|note| {
        let clean = |s: &str| {
            s.trim()
                .trim_end_matches(['。', '.', '！', '!'])
                .to_lowercase()
        };
        let value = clean(value);
        !value.is_empty() && clean(note) == value
    })
}

#[test]
fn ordinary_language_is_not_a_memory_command() {
    for text in [
        "以后用中文",
        "我喜欢中文",
        "always 中文",
        "I prefer 中文",
        "请记住：中文？",
        "解释记住：中文",
    ] {
        assert!(!explicit(text, "中文"), "{text}");
    }
    assert!(explicit("记住：中文。", "中文"));
    assert!(explicit("Remember: 中文", "中文"));
    assert!(!explicit("记住：中文", "文"));
}

impl MemoryStore {
    // Reconsider only matching evidence. Replaying model text, including a
    // second identical extraction, never proves a claim.
    pub(super) fn reconsider(
        &self,
        w: &WriteTransaction,
        tx: u64,
        episode: u64,
        task: &str,
    ) -> Res<()> {
        let ws = self.workspace_id;
        let ep = get(w, ws, episode)?;
        let mut checked = 0;
        let rows = scoped_heads(w, ws)?;
        // A direct, delimited note works even with model distillation disabled.
        // Avoid storing a second copy of a preference saved during the turn.
        if let Some(value) = direct_note(task) {
            if !rows.iter().any(|r| {
                matches!(r.layer, Layer::Preference | Layer::Fact)
                    && r.value == value
                    && r.state == State::Active
            }) {
                let note = Proposal {
                    layer: Layer::Fact,
                    subject: String::new(),
                    predicate: "note".into(),
                    value: value.into(),
                };
                if let Err(err) = self.candidate(w, tx, &note, vec![vec![episode]]) {
                    if err != "memory suppressed" {
                        return Err(err);
                    }
                }
            }
        }
        for old in rows.into_iter().rev() {
            if old.basis != Basis::Inferred
                || !matches!(
                    old.state,
                    State::Tentative | State::Candidate | State::Stale
                )
                || old.valid_until.is_some()
            {
                continue;
            }
            let direct = match old.layer {
                Layer::Preference => explicit(task, &old.value),
                Layer::Fact if old.subject.is_empty() => {
                    explicit(task, &old.value) || task.trim() == old.value
                }
                Layer::Fact => {
                    old.subject.ends_with(".json") && ep.files.contains_key(&old.subject)
                }
                _ => false,
            };
            if !direct || !safe(&old) {
                continue;
            }
            let item = Proposal {
                layer: old.layer,
                subject: old.subject,
                predicate: old.predicate,
                value: old.value,
            };
            match self.candidate(w, tx, &item, vec![vec![episode]]) {
                Err(e) if e == "memory suppressed" => (),
                result => {
                    result?;
                }
            }
            checked += 1;
            if checked == 8 {
                break;
            }
        }
        Ok(())
    }

    // Apply the same policy to pending proposals from the first v3 release.
    pub(in crate::memory::store) fn upgrade_proposals(&self) -> Res<()> {
        let ws = self.workspace_id;
        let marker = format!("memory.auto.v1.{ws}");
        let w = self.db.begin_write().map_err(err)?;
        if meta_num(&w, &marker)? != 0 {
            return Ok(());
        }
        let tx = sequence(&w)?;
        for mut n in scoped_heads(&w, ws)? {
            if n.state != State::Candidate || n.basis != Basis::Inferred {
                continue;
            }
            self.classify(&w, &mut n)?;
            if n.state == State::Candidate {
                continue;
            }
            save(&w, ws, tx, &mut n)?;
            if n.layer != Layer::Preference {
                self.project(&w, &n)?;
            }
        }
        bump(&w, &marker)?;
        w.commit().map_err(err)
    }

    pub(super) fn classify(&self, w: &WriteTransaction, n: &mut Revision) -> Res<()> {
        if !safe(n) {
            return Ok(());
        }
        let ws = self.workspace_id;
        let parents = n
            .parents()
            .map(|id| get(w, ws, id))
            .collect::<Res<Vec<_>>>()?;
        let Some(ep) = parents.first() else {
            return Ok(());
        };
        if parents.iter().any(|p| p.state != State::Active) {
            return Ok(());
        }
        if n.layer == Layer::Procedure {
            if parents.len() != 2
                || parents[0].id == parents[1].id
                || parents.iter().any(|p| {
                    p.layer != Layer::Episode
                        || p.subject != "workflow"
                        || p.predicate != "success"
                        || p.value != n.value
                })
            {
                return Ok(());
            }
            n.reason = "重复成功的工具序列，仅供参考".into();
            n.confidence = 0.7;
            n.recheck_after = Some(30 * DAY);
        } else {
            let task = if ep.layer == Layer::Episode
                && ep.subject == "turn"
                && ep.predicate == "success"
            {
                let Some(id) = ep.parents().next() else {
                    return Ok(());
                };
                let input = get(w, ws, id)?;
                if input.state != State::Active || input.predicate != "turn" {
                    return Ok(());
                }
                serde_json::from_str::<TurnRecord>(&input.value)
                    .map_err(err)?
                    .task
            } else if ep.layer == Layer::Evidence && ep.predicate == "user request" {
                ep.value.clone()
            } else {
                return Ok(());
            };
            if n.layer == Layer::Preference {
                if !explicit(&task, &n.value)
                    || n.value.len() > 600
                    || !n
                        .predicate
                        .chars()
                        .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
                {
                    return Ok(());
                }
                let key = persona_row_key(PersonaScope::Workspace, ws, &n.predicate);
                let mut prefs = w.open_table(PERSONA).map_err(err)?;
                // An automatic suggestion cannot replace an existing instruction.
                if prefs.get(key.as_str()).map_err(err)?.is_some()
                    || prefs.get(n.predicate.as_str()).map_err(err)?.is_some()
                {
                    return Ok(());
                }
                prefs
                    .insert(key.as_str(), n.value.as_bytes())
                    .map_err(err)?;
                n.reason = "用户明确要求记住的工作区偏好".into();
                n.basis = Basis::User;
                n.confidence = 1.;
            } else if n.layer == Layer::Fact {
                let quoted = n.subject.is_empty()
                    && (explicit(&task, &n.value)
                        || (task.trim() == n.value
                            && !task.contains(['?', '？', '\n'])
                            && !looks_secret(&task)));
                if quoted {
                    n.reason = "用户原文".into();
                    n.basis = Basis::User;
                    n.confidence = 0.9;
                } else if let Some(matches) = self.matches_json(n) {
                    if !matches {
                        n.state = State::Stale;
                        n.reason = "与工作区 JSON 字段不符，暂停使用".into();
                        return Ok(());
                    }
                    n.reason = "已核对工作区 JSON 字段".into();
                    n.basis = Basis::Observed;
                    n.confidence = 0.95;
                } else {
                    n.state = State::Tentative;
                    n.reason = "模型推断，作为待核实线索自动召回".into();
                    n.valid_from = Some(ep.recorded_at);
                    n.verified_at = None;
                    n.recheck_after = Some(7 * DAY);
                    n.confidence = 0.3;
                    return Ok(());
                }
            } else {
                return Ok(());
            }
        }
        n.state = State::Active;
        n.valid_from = Some(ep.recorded_at);
        n.verified_at = Some(ep.recorded_at);
        Ok(())
    }

    // Only revalidate the same observed field. Never accept a changed value,
    // refresh a user-invalidated claim or extend a retention deadline.
    pub(super) fn refresh_observations(&self, snap: &Snapshot, view: u64) -> Res<bool> {
        let mut refreshed = vec![];
        for row in snap.rows.values().filter(|n| {
            n.layer == Layer::Fact
                && n.basis == Basis::Observed
                && n.state == State::Stale
                && n.reason == "file digest changed or unavailable"
                && n.files.len() == 1
                && n.files.contains_key(&n.subject)
                && n.subject.ends_with(".json")
                && n.valid_until.is_none()
        }) {
            // Respect the snapshot's file budget. A miss can also mean the
            // file was never read, in which case it is not safe to renew.
            let Some(Some(hash)) = snap.checked_files.get(&row.subject) else {
                continue;
            };
            if row.files.get(&row.subject) == Some(hash) {
                continue;
            }
            let mut n = row.clone();
            n.files.insert(n.subject.clone(), hash.clone());
            if self.matches_json(&n) == Some(true) {
                refreshed.push(n);
                if refreshed.len() == 16 {
                    break;
                }
            }
        }
        if refreshed.is_empty() {
            return Ok(false);
        }
        let ws = self.workspace_id;
        let w = self.db.begin_write().map_err(err)?;
        if meta_num(&w, &format!("memory.view.{ws}"))?.max(meta_num(&w, "memory.view.0")?) != view
            || !self.enabled.load(std::sync::atomic::Ordering::Acquire)
        {
            return Ok(false);
        }
        let mut changed = false;
        for row in refreshed {
            let mut n = get(&w, ws, row.id)?;
            if n.state != State::Active || n.reason != "已核对工作区 JSON 字段" || n.tx != row.tx
            {
                continue;
            }
            n.files = row.files;
            n.verified_at = Some(now());
            save(&w, ws, sequence(&w)?, &mut n)?;
            changed = true;
        }
        w.commit().map_err(err)?;
        Ok(changed)
    }

    // Only a host-tracked JSON file with the original digest can attest a field.
    fn matches_json(&self, n: &Revision) -> Option<bool> {
        let hash = n.files.get(&n.subject)?;
        if !n.subject.ends_with(".json") {
            return None;
        }
        let (_, bytes) = self.tracked_bytes(&n.subject)?;
        if digest(&bytes) != *hash {
            return None;
        }
        let json = serde_json::from_slice::<serde_json::Value>(&bytes).ok()?;
        match json.get(&n.predicate)? {
            serde_json::Value::String(s) => Some(s == &n.value),
            v if v.is_number() || v.is_boolean() => Some(
                serde_json::from_str::<serde_json::Value>(&n.value)
                    .as_ref()
                    .ok()
                    == Some(v),
            ),
            _ => None,
        }
    }
}
