//! Immutable revisions and their current projections share the store's redb transaction.
//! IDs are allocated from the database counter, including evidence and episode IDs.
use super::*;
use crate::memory::distill::looks_secret;
use redb::{ReadTransaction, WriteTransaction};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

type Res<T> = Result<T, String>;
type Key = (u64, u64);
const HEAD: TableDefinition<Key, &[u8]> = TableDefinition::new("memory_head");
const LOG: TableDefinition<(u64, u64, u64), &[u8]> = TableDefinition::new("memory_revision");
const EDGES: TableDefinition<(u64, u64, u64), ()> = TableDefinition::new("memory_dependents");
const RECEIPT: TableDefinition<(u64, &str), (&str, u64)> = TableDefinition::new("memory_operation");
const DENY: TableDefinition<(u64, &str), ()> = TableDefinition::new("memory_suppressed");
const WORK: TableDefinition<Key, u64> = TableDefinition::new("memory_checks");
const GLOBAL: u64 = 0;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn encode<T: Serialize>(v: &T) -> Res<Vec<u8>> {
    serde_json::to_vec(v).map_err(err)
}
fn decode<T: serde::de::DeserializeOwned>(v: &[u8]) -> Res<T> {
    serde_json::from_slice(v).map_err(err)
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Layer {
    Evidence,
    Episode,
    Fact,
    Preference,
    Procedure,
    Assessment,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Tentative,
    Candidate,
    Active,
    Stale,
    Disputed,
    Superseded,
    Archived,
    Retracted,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Basis {
    User,
    Observed,
    Inferred,
    Legacy,
    Unknown,
}

/// Version identity is (id,tx). The proposition and its partition never change.
/// One complete support group suffices. All its entries are required.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Revision {
    pub id: u64,
    pub tx: u64,
    pub recorded_at: u64,
    pub layer: Layer,
    pub subject: String,
    pub predicate: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub files: BTreeMap<String, String>,
    pub conditions: BTreeMap<String, String>,
    pub valid_from: Option<u64>,
    pub valid_until: Option<u64>,
    pub basis: Basis,
    pub state: State,
    pub support: Vec<Vec<u64>>,
    pub contradicts: Vec<u64>,
    pub reason: String,
    #[serde(default)]
    pub replaces: Option<u64>,
    pub verified_at: Option<u64>,
    pub recheck_after: Option<u64>,
    pub retain_until: Option<u64>,
    pub importance: u8,
    pub confidence: f32,
}
impl Revision {
    fn new(
        id: u64,
        layer: Layer,
        subject: &str,
        predicate: &str,
        value: &str,
        basis: Basis,
    ) -> Self {
        let at = now();
        Self {
            id,
            tx: 0,
            recorded_at: at,
            layer,
            subject: subject.into(),
            predicate: predicate.into(),
            value: value.into(),
            files: BTreeMap::new(),
            conditions: BTreeMap::new(),
            valid_from: Some(at),
            valid_until: None,
            basis,
            state: State::Active,
            support: vec![],
            contradicts: vec![],
            replaces: None,
            reason: "observed".into(),
            verified_at: Some(at),
            recheck_after: None,
            retain_until: None,
            importance: 1,
            confidence: 1.,
        }
    }
    fn parents(&self) -> impl Iterator<Item = u64> + '_ {
        self.support.iter().flatten().copied()
    }
    pub fn text(&self) -> String {
        if self.subject.is_empty() {
            self.value.clone()
        } else {
            format!("{} · {} = {}", self.subject, self.predicate, self.value)
        }
    }
    fn slot(&self) -> bool {
        matches!(self.layer, Layer::Fact | Layer::Preference) && !self.subject.is_empty()
    }
    fn in_range(&self, at: u64) -> bool {
        self.valid_from.is_some_and(|t| t <= at) && self.valid_until.is_none_or(|t| at < t)
    }
    fn due(&self) -> Option<u64> {
        self.verified_at
            .or(self.valid_from)
            .zip(self.recheck_after)
            .map(|(t, d)| t.saturating_add(d))
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assertion {
    pub subject: String,
    pub predicate: String,
    pub value: String,
    #[serde(default)]
    pub conditions: BTreeMap<String, String>,
    pub valid_from: Option<u64>,
    pub valid_until: Option<u64>,
    pub recheck_after: Option<u64>,
}
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Confirm,
    Replace,
    Retract,
    Archive,
    Invalidate,
    Recheck,
}
#[derive(Debug, Serialize)]
pub struct Assessment {
    pub layer: Layer,
    pub next: &'static str,
    pub missing: Vec<u64>,
}
#[derive(Debug, Serialize)]
pub struct Explanation {
    pub view: String,
    pub assessment: Option<Assessment>,
    pub current: Revision,
    pub history: Vec<Revision>,
    pub inputs: Vec<Revision>,
    pub tier: &'static str,
}

fn meta_num(w: &WriteTransaction, name: &str) -> Res<u64> {
    let table = w.open_table(META).map_err(err)?;
    let val = table
        .get(name)
        .map_err(err)?
        .map(|v| v.value().try_into().map(u64::from_be_bytes).map_err(err))
        .transpose()?;
    Ok(val.unwrap_or_default())
}
fn bump(w: &WriteTransaction, name: &str) -> Res<u64> {
    let next = meta_num(w, name)?
        .checked_add(1)
        .ok_or("memory sequence exhausted")?;
    w.open_table(META)
        .map_err(err)?
        .insert(name, next.to_be_bytes().as_slice())
        .map_err(err)?;
    Ok(next)
}
fn sequence(w: &WriteTransaction) -> Res<u64> {
    bump(w, "memory.tx")
}
fn epoch(ws: u64) -> String {
    format!("memory.erase.{ws}")
}
fn get(w: &WriteTransaction, ws: u64, id: u64) -> Res<Revision> {
    let t = w.open_table(HEAD).map_err(err)?;
    let row = t.get((ws, id)).map_err(err)?.ok_or("memory unavailable")?;
    let head: Revision = decode(row.value())?;
    if head.layer != Layer::Evidence {
        return Ok(head);
    }
    let log = w.open_table(LOG).map_err(err)?;
    let raw = log
        .get((ws, id, head.tx))
        .map_err(err)?
        .ok_or("missing evidence")?;
    decode(raw.value())
}
fn dependents(w: &WriteTransaction, ws: u64, id: u64) -> Res<Vec<u64>> {
    w.open_table(EDGES)
        .map_err(err)?
        .range((ws, id, 0)..=(ws, id, u64::MAX))
        .map_err(err)?
        .map(|r| r.map(|(k, _)| k.value().2).map_err(err))
        .collect()
}
fn mark_view(w: &WriteTransaction, ws: u64, tx: u64) -> Res<()> {
    w.open_table(META)
        .map_err(err)?
        .insert(
            format!("memory.view.{ws}").as_str(),
            tx.to_be_bytes().as_slice(),
        )
        .map_err(err)?;
    Ok(())
}
fn save(w: &WriteTransaction, ws: u64, tx: u64, n: &mut Revision) -> Res<()> {
    mark_view(w, ws, tx)?;
    n.tx = tx;
    n.recorded_at = now();
    let data = encode(n)?;
    if w.open_table(LOG)
        .map_err(err)?
        .insert((ws, n.id, tx), data.as_slice())
        .map_err(err)?
        .is_some()
    {
        return Err("duplicate memory revision".into());
    }
    // Keep raw evidence off the automatic recall path.
    let data = if n.layer == Layer::Evidence {
        let mut metadata = n.clone();
        metadata.value.clear();
        encode(&metadata)?
    } else {
        data
    };
    w.open_table(HEAD)
        .map_err(err)?
        .insert((ws, n.id), data.as_slice())
        .map_err(err)?;
    for parent in n.parents() {
        if parent >= n.id && get(w, ws, parent)?.layer != Layer::Evidence {
            return Err("cyclic memory dependency".into());
        }
        w.open_table(EDGES)
            .map_err(err)?
            .insert((ws, parent, n.id), ())
            .map_err(err)?;
    }
    let mut jobs = w.open_table(WORK).map_err(err)?;
    if let Some(at) = n
        .due()
        .filter(|_| n.state == State::Active)
        .into_iter()
        .chain(n.retain_until)
        .min()
    {
        jobs.insert((ws, n.id), at).map_err(err)?;
    } else {
        jobs.remove((ws, n.id)).map_err(err)?;
    }
    for child in dependents(w, ws, n.id)? {
        jobs.insert((ws, child), 0).map_err(err)?;
    }
    Ok(())
}

fn source(
    w: &WriteTransaction,
    ws: u64,
    tx: u64,
    kind: &str,
    origin: &str,
    text: &str,
    basis: Basis,
) -> Res<u64> {
    let id = take_next_id(w)?;
    let mut n = Revision::new(id, Layer::Evidence, origin, kind, text, basis);
    if basis == Basis::Legacy {
        n.valid_from = None;
        n.verified_at = None;
    }
    save(w, ws, tx, &mut n)?;
    Ok(id)
}
fn validate(label: &str, value: &str) -> Res<()> {
    if value.trim().is_empty() || value.len() > 8192 || value.contains('\0') || looks_secret(value)
    {
        return Err(format!("invalid or sensitive memory {label}"));
    }
    Ok(())
}
fn digest(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(data))
}
fn fingerprint(n: &Revision) -> Res<String> {
    let value = n
        .value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    Ok(digest(&encode(&(
        n.layer,
        n.subject.trim().to_lowercase(),
        // A proposal cannot bypass forgetting by changing its display category.
        if n.layer == Layer::Fact
            && n.subject.is_empty()
            && matches!(n.predicate.as_str(), "decision" | "experience")
        {
            "note".to_owned()
        } else {
            n.predicate.trim().to_lowercase()
        },
        value,
        &n.conditions,
    ))?))
}

#[derive(Default)]
pub(super) struct Snapshot {
    pub(super) rows: BTreeMap<u64, Revision>,
    pub(super) usable: BTreeSet<u64>,
    suppressed_notes: BTreeSet<String>,
    checked_files: HashMap<String, Option<String>>,
}
impl Snapshot {
    fn load(r: &ReadTransaction, ws: u64, known: Option<u64>) -> Res<Self> {
        let mut s = Self::default();
        let deny = r.open_table(DENY).map_err(err)?;
        for entry in deny
            .range((ws, "page/note/")..(ws, "page/note0"))
            .map_err(err)?
        {
            s.suppressed_notes
                .insert(entry.map_err(err)?.0.value().1.to_owned());
        }
        if let Some(tx) = known {
            let log = r.open_table(LOG).map_err(err)?;
            for row in log
                .range((ws, 0, 0)..=(ws, u64::MAX, u64::MAX))
                .map_err(err)?
            {
                let (k, v) = row.map_err(err)?;
                if k.value().2 <= tx {
                    s.rows.insert(k.value().1, decode(v.value())?);
                }
            }
        } else {
            let heads = r.open_table(HEAD).map_err(err)?;
            for row in heads.range((ws, 0)..=(ws, u64::MAX)).map_err(err)? {
                let (k, v) = row.map_err(err)?;
                s.rows.insert(k.value().1, decode(v.value())?);
            }
        }
        // Retention is a present-day access restriction even for historical reads.
        let mut hidden: BTreeSet<_> = s
            .rows
            .values()
            .filter(|n| n.retain_until.is_some_and(|d| d <= now()))
            .map(|n| n.id)
            .collect();
        if !hidden.is_empty() {
            for n in s.rows.values() {
                if !n.support.is_empty()
                    && n.support
                        .iter()
                        .all(|g| g.iter().any(|p| hidden.contains(p)))
                {
                    hidden.insert(n.id);
                }
            }
            s.rows.retain(|id, _| !hidden.contains(id));
            for n in s.rows.values_mut() {
                n.support.retain(|g| !g.iter().any(|p| hidden.contains(p)));
            }
        }
        Ok(s)
    }
    // Parents have smaller IDs by construction. Propagate invalidity in one
    // topological pass, including while a repair job is still waiting.
    fn evaluate(&mut self, at: u64, clock: u64, conditions: &BTreeMap<String, String>) {
        let mut slots: BTreeMap<(Layer, String, String), Vec<u64>> = BTreeMap::new();
        let mut opposed: HashMap<u64, Vec<u64>> = HashMap::new();
        for n in self.rows.values_mut() {
            if n.state == State::Active && n.valid_until.is_some_and(|t| t <= at) {
                n.state = State::Superseded;
            }
            if matches!(n.state, State::Active | State::Tentative)
                && (n.due().is_some_and(|d| d <= clock)
                    || n.retain_until.is_some_and(|d| d <= now()))
            {
                n.state = State::Stale;
            }
            if n.state != State::Active
                || (n.layer != Layer::Evidence && !n.in_range(at))
                || !n
                    .conditions
                    .iter()
                    .all(|(key, value)| conditions.get(key) == Some(value))
            {
                continue;
            }
            if n.layer == Layer::Evidence {
                self.usable.insert(n.id);
            }
        }
        let witnesses = self.usable.clone();
        for n in self.rows.values() {
            if n.state != State::Active
                || !n.in_range(at)
                || !n
                    .conditions
                    .iter()
                    .all(|(k, v)| conditions.get(k) == Some(v))
            {
                continue;
            }
            if !n
                .support
                .iter()
                .any(|g| !g.is_empty() && g.iter().all(|p| self.usable.contains(p)))
            {
                continue;
            }
            self.usable.insert(n.id);
            if n.slot() {
                slots
                    .entry((n.layer, n.subject.clone(), n.predicate.clone()))
                    .or_default()
                    .push(n.id);
            }
        }
        self.usable = witnesses;
        for group in slots.values().filter(|v| v.len() > 1) {
            for &id in group {
                for &other in group {
                    if self.rows[&id].value != self.rows[&other].value {
                        opposed.entry(id).or_default().push(other);
                    }
                }
            }
        }
        for n in self.rows.values_mut() {
            if let Some(ids) = opposed.remove(&n.id) {
                n.state = State::Disputed;
                n.contradicts = ids;
            }
            if n.state != State::Active
                || (n.layer != Layer::Evidence && !n.in_range(at))
                || !n
                    .conditions
                    .iter()
                    .all(|(key, value)| conditions.get(key) == Some(value))
            {
                continue;
            }
            if n.layer == Layer::Evidence
                || n.support
                    .iter()
                    .any(|g| !g.is_empty() && g.iter().all(|p| self.usable.contains(p)))
            {
                self.usable.insert(n.id);
            } else {
                n.state = State::Stale;
            }
        }
    }
}
// Operation receipts carry only digests and opaque IDs. Replays cannot undo erasure.
fn receipt(w: &WriteTransaction, ws: u64, op: &str, body: &str) -> Res<Option<u64>> {
    let t = w.open_table(RECEIPT).map_err(err)?;
    let Some(v) = t.get((ws, op)).map_err(err)? else {
        return Ok(None);
    };
    let (hash, id) = v.value();
    if hash != body {
        return Err("memory operation ID reused".into());
    }
    get(w, ws, id)?;
    Ok(Some(id))
}
fn remember_op(w: &WriteTransaction, ws: u64, op: &str, body: &str, id: u64) -> Res<()> {
    w.open_table(RECEIPT)
        .map_err(err)?
        .insert((ws, op), (body, id))
        .map_err(err)?;
    Ok(())
}

fn scoped_heads(w: &WriteTransaction, ws: u64) -> Res<Vec<Revision>> {
    w.open_table(HEAD)
        .map_err(err)?
        .range((ws, 0)..=(ws, u64::MAX))
        .map_err(err)?
        .map(|item| decode(item.map_err(err)?.1.value()))
        .collect()
}

impl MemoryStore {
    pub(super) fn init_ledger(&self) -> Res<()> {
        let ws = self.workspace_id;
        if ws == GLOBAL {
            return Err("invalid workspace identity".into());
        }
        let w = self.db.begin_write().map_err(err)?;
        w.open_table(HEAD).map_err(err)?;
        w.open_table(LOG).map_err(err)?;
        w.open_table(EDGES).map_err(err)?;
        w.open_table(RECEIPT).map_err(err)?;
        w.open_table(DENY).map_err(err)?;
        w.open_table(WORK).map_err(err)?;
        w.open_table(PENDING).map_err(err)?;
        let marker = format!("memory.v3.{ws}");
        let root = self.workspace_root.as_os_str().as_encoded_bytes();
        let meta = w.open_table(META).map_err(err)?;
        if let Some(prev) = meta.get(marker.as_str()).map_err(err)? {
            if prev.value() != root {
                return Err("memory workspace identity mismatch".into());
            }
            return Ok(());
        }
        drop(meta);
        // Old rows prove only that this text was stored. Preserve it for inspection
        // without promoting an unknown speaker to an authenticated user.
        let tx = sequence(&w)?;
        for row in w.open_table(FACTS).map_err(err)?.iter().map_err(err)? {
            let (k, v) = row.map_err(err)?;
            let f: Fact = decode(v.value())?;
            if f.workspace_id != ws {
                continue;
            }
            let eid = source(&w, ws, tx, "legacy", "facts", &f.text, Basis::Legacy)?;
            let mut n = Revision::new(k.value(), Layer::Fact, "", "note", &f.text, Basis::Legacy);
            n.support = vec![vec![eid]];
            n.state = State::Candidate;
            n.valid_from = None;
            n.verified_at = None;
            n.confidence = 0.;
            n.reason = "legacy import".into();
            save(&w, ws, tx, &mut n)?;
        }
        for row in w.open_table(EPISODES).map_err(err)?.iter().map_err(err)? {
            let (k, v) = row.map_err(err)?;
            let ep: Episode = decode(v.value())?;
            if ep.workspace_id != ws {
                continue;
            }
            let mut n = Revision::new(
                k.value(),
                Layer::Episode,
                "turn",
                &ep.outcome,
                &ep.task,
                Basis::Legacy,
            );
            n.state = State::Archived;
            n.valid_from = None;
            n.verified_at = None;
            save(&w, ws, tx, &mut n)?;
        }
        let global_done = meta_num(&w, "memory.v3.global")? != 0;
        for row in w.open_table(PERSONA).map_err(err)?.iter().map_err(err)? {
            let (k, v) = row.map_err(err)?;
            let (owner, key) = parse_persona_row(k.value());
            if owner.is_some_and(|id| id != ws) || (owner.is_none() && global_done) {
                continue;
            }
            let p = owner.unwrap_or(GLOBAL);
            let value = std::str::from_utf8(v.value()).map_err(err)?;
            let eid = source(&w, p, tx, "legacy", "persona", value, Basis::Legacy)?;
            let mut n = Revision::new(
                take_next_id(&w)?,
                Layer::Preference,
                "user",
                key,
                value,
                Basis::Legacy,
            );
            n.support = vec![vec![eid]];
            n.state = State::Candidate;
            n.valid_from = None;
            n.verified_at = None;
            n.confidence = 0.;
            n.reason = "legacy import".into();
            save(&w, p, tx, &mut n)?;
        }
        if !global_done {
            bump(&w, "memory.v3.global")?;
        }
        w.open_table(META)
            .map_err(err)?
            .insert(marker.as_str(), root)
            .map_err(err)?;
        w.commit().map_err(err)
    }

    pub fn memory_epoch(&self) -> Res<u64> {
        let r = self.db.begin_read().map_err(err)?;
        let m = r.open_table(META).map_err(err)?;
        let val = m
            .get(epoch(self.workspace_id).as_str())
            .map_err(err)?
            .map(|v| v.value().try_into().map(u64::from_be_bytes).map_err(err))
            .transpose()?;
        Ok(val.unwrap_or(0))
    }
    fn project(&self, w: &WriteTransaction, n: &Revision) -> Res<()> {
        let text = n.text();
        let f = Fact {
            id: n.id,
            workspace_id: self.workspace_id,
            embedding: self.embed(&text),
            text,
            semantic: vec![],
            semantic_model: String::new(),
            confidence: n.confidence,
            created_at: n.recorded_at,
            last_used_at: 0,
            source: if n.basis == Basis::User {
                FactSource::Manual
            } else {
                FactSource::Distiller
            },
        };
        w.open_table(FACTS)
            .map_err(err)?
            .insert(n.id, encode(&f)?.as_slice())
            .map_err(err)?;
        Ok(())
    }

    /// The trusted host supplies a source. Model-facing adapters only get propose_*.
    pub fn observe(
        &self,
        operation: &str,
        origin: &str,
        text: &str,
        retain_until: Option<u64>,
    ) -> Res<u64> {
        validate("observation", text)?;
        validate("origin", origin)?;
        let ws = self.workspace_id;
        let w = self.db.begin_write().map_err(err)?;
        let op = digest(operation.as_bytes());
        let body = digest(&encode(&(origin, text, retain_until))?);
        if let Some(id) = receipt(&w, ws, &op, &body)? {
            return Ok(id);
        }
        let tx = sequence(&w)?;
        let mut n = Revision::new(
            take_next_id(&w)?,
            Layer::Evidence,
            origin,
            "observation",
            text,
            Basis::Observed,
        );
        n.retain_until = retain_until;
        save(&w, ws, tx, &mut n)?;
        remember_op(&w, ws, &op, &body, n.id)?;
        w.commit().map_err(err)?;
        Ok(n.id)
    }

    pub fn assert_supported(
        &self,
        operation: &str,
        input: Assertion,
        support: Vec<Vec<u64>>,
    ) -> Res<u64> {
        let ws = self.workspace_id;
        for v in [&input.subject, &input.predicate, &input.value] {
            validate("claim", v)?;
        }
        if input.conditions.len() > 16
            || input
                .conditions
                .iter()
                .any(|(k, v)| validate("key", k).is_err() || validate("condition", v).is_err())
            || input
                .valid_from
                .zip(input.valid_until)
                .is_some_and(|(a, b)| a >= b)
            || support.is_empty()
            || support.len() > 32
            || support.iter().any(|g| g.is_empty() || g.len() > 32)
        {
            return Err("invalid claim or support".into());
        }
        let w = self.db.begin_write().map_err(err)?;
        let op = digest(operation.as_bytes());
        let body = digest(&encode(&(&input, &support))?);
        if let Some(id) = receipt(&w, ws, &op, &body)? {
            return Ok(id);
        }
        let mut inferred = false;
        for id in support.iter().flatten() {
            let n = get(&w, ws, *id)?;
            if n.state != State::Active || n.basis == Basis::Legacy {
                return Err("unverified input".into());
            }
            inferred |= n.layer != Layer::Evidence;
        }
        let mut n = Revision::new(
            take_next_id(&w)?,
            Layer::Fact,
            &input.subject,
            &input.predicate,
            &input.value,
            if inferred {
                Basis::Inferred
            } else {
                Basis::Observed
            },
        );
        n.valid_from = input.valid_from;
        n.valid_until = input.valid_until;
        n.conditions = input.conditions;
        if w.open_table(DENY)
            .map_err(err)?
            .get((ws, fingerprint(&n)?.as_str()))
            .map_err(err)?
            .is_some()
        {
            return Err("memory suppressed".into());
        }
        n.recheck_after = input.recheck_after;
        n.support = support;
        n.reason = "checked assertion".into();
        if n.valid_from.is_none() {
            n.state = State::Candidate;
        }
        n.confidence = if inferred { 0.65 } else { 0.9 };
        let tx = sequence(&w)?;
        save(&w, ws, tx, &mut n)?;
        self.project(&w, &n)?;
        remember_op(&w, ws, &op, &body, n.id)?;
        w.commit().map_err(err)?;
        Ok(n.id)
    }
    pub(super) fn insert_note(&self, text: String, confidence: f32) -> Res<u64> {
        validate("fact", &text)?;
        if !confidence.is_finite() {
            return Err("invalid confidence".into());
        }
        let w = self.db.begin_write().map_err(err)?;
        let ws = self.workspace_id;
        let mut n = Revision::new(0, Layer::Fact, "", "note", &text, Basis::User);
        let hash = fingerprint(&n)?;
        if let Some(found) = scoped_heads(&w, ws)?.iter().find(|v| {
            v.layer == Layer::Fact
                && v.subject.is_empty()
                && v.value == text
                && v.state == State::Active
        }) {
            return Ok(found.id);
        }
        let tx = sequence(&w)?;
        let eid = source(&w, ws, tx, "note", "host", &text, Basis::User)?;
        n.id = take_next_id(&w)?;
        n.support = vec![vec![eid]];
        n.confidence = confidence.clamp(0., 1.);
        n.reason = "explicit note".into();
        w.open_table(DENY)
            .map_err(err)?
            .remove((ws, hash.as_str()))
            .map_err(err)?;
        save(&w, ws, tx, &mut n)?;
        self.project(&w, &n)?;
        w.commit().map_err(err)?;
        Ok(n.id)
    }

    pub fn propose_preference(&self, key: &str, value: &str, epoch: u64) -> Res<u64> {
        self.preference_from_turn(key, value, epoch, None)
            .map(|(id, _)| id)
    }
    pub fn preference_from_turn(
        &self,
        key: &str,
        value: &str,
        epoch: u64,
        task: Option<&str>,
    ) -> Res<(u64, bool)> {
        self.remember_from_turn("preference", key, value, epoch, task)
    }
    pub fn remember_from_turn(
        &self,
        kind: &str,
        key: &str,
        value: &str,
        epoch: u64,
        task: Option<&str>,
    ) -> Res<(u64, bool)> {
        let (layer, subject, predicate) = match kind {
            "preference" => (Layer::Preference, "user", persona_key(key)),
            "fact" => (Layer::Fact, "", "note".into()),
            "decision" | "experience" => (Layer::Fact, "", kind.to_string()),
            _ => return Err("unknown memory kind".into()),
        };
        let w = self.db.begin_write().map_err(err)?;
        self.check_epoch(&w, epoch)?;
        let tx = sequence(&w)?;

        let support =
            if let Some(task) = task.filter(|t| automatic::explicit(t, value) && t.len() <= 8192) {
                vec![vec![source(
                    &w,
                    self.workspace_id,
                    tx,
                    "user request",
                    "foreground",
                    task,
                    Basis::User,
                )?]]
            } else {
                vec![]
            };
        let evidence = support.first().map(|g| g[0]);
        let id = self.candidate(
            &w,
            tx,
            &Proposal {
                layer,
                subject: subject.into(),
                predicate,
                value: value.into(),
            },
            support,
        )?;
        let saved = get(&w, self.workspace_id, id)?;
        if let Some(eid) = evidence.filter(|eid| !saved.parents().any(|id| id == *eid)) {
            w.open_table(HEAD)
                .map_err(err)?
                .remove((self.workspace_id, eid))
                .map_err(err)?;
            w.open_table(LOG)
                .map_err(err)?
                .remove((self.workspace_id, eid, tx))
                .map_err(err)?;
        }
        w.commit().map_err(err)?;
        Ok((id, saved.state == State::Active && saved.in_range(now())))
    }
    pub(super) fn check_epoch(&self, w: &WriteTransaction, expected: u64) -> Res<()> {
        if meta_num(w, &epoch(self.workspace_id))? != expected
            || !self.enabled.load(std::sync::atomic::Ordering::Acquire)
        {
            return Err("memory capture revoked".into());
        }
        Ok(())
    }

    pub(in crate::memory) fn candidate(
        &self,
        w: &WriteTransaction,
        tx: u64,
        proposal: &Proposal,
        support: Vec<Vec<u64>>,
    ) -> Res<u64> {
        let (layer, subject, predicate, value) = (
            proposal.layer,
            proposal.subject.as_str(),
            proposal.predicate.as_str(),
            proposal.value.as_str(),
        );
        let ws = self.workspace_id;
        validate("value", value)?;
        if predicate.is_empty()
            || crate::memory::distill::has_credential_shape(predicate)
            || looks_secret(subject)
        {
            return Err("invalid memory key".into());
        }
        let mut n = Revision::new(0, layer, subject, predicate, value, Basis::Inferred);
        let key = fingerprint(&n)?;
        if w.open_table(DENY)
            .map_err(err)?
            .get((ws, key.as_str()))
            .map_err(err)?
            .is_some()
        {
            return Err("memory suppressed".into());
        }
        let existing = scoped_heads(w, ws)?.into_iter().rev().find(|item| {
            item.layer == layer
                && item.subject == subject
                && item.predicate == predicate
                && item.value == value
        });
        if let Some(item) = &existing {
            if support.is_empty()
                || item.tx == tx
                || item.valid_until.is_some()
                || item.state == State::Stale && item.reason == "source changed"
                || !matches!(
                    item.state,
                    State::Candidate | State::Tentative | State::Stale
                )
                || item.basis != Basis::Inferred
            {
                return Ok(item.id);
            }
        }
        let support = if support.is_empty() {
            vec![vec![source(
                w,
                ws,
                tx,
                "proposal",
                "remember",
                &n.text(),
                Basis::Inferred,
            )?]]
        } else {
            support
        };
        if layer == Layer::Fact {
            for &parent in support.iter().flatten() {
                let ep = get(w, ws, parent)?;
                if ep.layer == Layer::Episode {
                    for (path, hash) in ep.files {
                        if value.contains(&path) || subject == path {
                            n.files.insert(path, hash);
                        }
                    }
                }
            }
        }
        n.id = take_next_id(w)?;
        n.support = support;
        n.valid_from = None;
        n.verified_at = None;
        n.confidence = 0.;
        n.state = State::Candidate;
        n.reason = "requires confirmation".into();
        self.classify(w, &mut n)?;
        if let Some(mut old) = existing {
            // Model repetition cannot verify an inference. New direct evidence
            // can supersede it. Keep distinct identities for forward-only edges.
            if n.state != State::Active {
                return Ok(old.id);
            }
            old.state = State::Superseded;
            old.reason = "已获得新的直接证据".into();
            n.replaces = Some(old.id);
            save(w, ws, tx, &mut old)?;
        }
        save(w, ws, tx, &mut n)?;
        if layer != Layer::Preference {
            self.project(w, &n)?;
        }
        Ok(n.id)
    }

    pub(super) fn record_persona(
        &self,
        w: &WriteTransaction,
        scope: PersonaScope,
        key: &str,
        value: &str,
    ) -> Res<()> {
        let ws = if scope == PersonaScope::Global {
            GLOBAL
        } else {
            self.workspace_id
        };
        let tx = sequence(w)?;
        for mut old in scoped_heads(w, ws)? {
            if old.layer != Layer::Preference
                || old.predicate != key
                || old.valid_until.is_some()
                || !matches!(old.state, State::Active | State::Candidate)
            {
                continue;
            }
            if old.state == State::Active && old.value == value {
                return Ok(());
            }
            old.valid_until = Some(now());
            old.state = if old.valid_from == old.valid_until || old.state == State::Candidate {
                State::Superseded
            } else {
                State::Active
            };
            old.reason = "preference changed".into();
            save(w, ws, tx, &mut old)?;
        }
        let eid = source(w, ws, tx, "instruction", "user", value, Basis::User)?;
        let mut n = Revision::new(
            take_next_id(w)?,
            Layer::Preference,
            "user",
            key,
            value,
            Basis::User,
        );
        n.support = vec![vec![eid]];
        n.importance = 3;
        n.reason = "explicit instruction".into();
        save(w, ws, tx, &mut n)
    }

    pub fn confirmed_persona(&self) -> Res<Vec<Persona>> {
        let mut prefs = BTreeMap::new();
        for p in self.active_preferences()? {
            prefs.insert(p.key.clone(), p);
        }
        Ok(prefs.into_values().collect())
    }
    pub fn active_preferences(&self) -> Res<Vec<Persona>> {
        self.preferences_for(&self.snapshot()?)
    }
    fn preferences_for(&self, workspace: &Snapshot) -> Res<Vec<Persona>> {
        let r = self.db.begin_read().map_err(err)?;
        let mut global = Snapshot::load(&r, GLOBAL, None)?;
        global.evaluate(now(), now(), &BTreeMap::new());
        let mut prefs = vec![];
        for (s, scope) in [
            (&global, PersonaScope::Global),
            (workspace, PersonaScope::Workspace),
        ] {
            for n in s
                .rows
                .values()
                .filter(|n| n.layer == Layer::Preference && s.usable.contains(&n.id))
            {
                prefs.push(Persona {
                    scope,
                    key: n.predicate.clone(),
                    value: n.value.clone(),
                });
            }
        }
        Ok(prefs)
    }
    pub fn cancel_extractions(&self) -> Res<()> {
        let ws = self.workspace_id;
        let w = self.db.begin_write().map_err(err)?;
        bump(&w, &epoch(ws))?;
        w.open_table(PENDING)
            .map_err(err)?
            .retain_in((ws, 0)..=(ws, u64::MAX), |_, _| false)
            .map_err(err)?;
        w.commit().map_err(err)
    }

    pub fn revoke(&self) {
        self.enabled
            .store(false, std::sync::atomic::Ordering::Release);
    }

    pub fn review_rows(&self) -> Res<Vec<Revision>> {
        Ok(self
            .snapshot()?
            .rows
            .into_values()
            .rev()
            .filter(|n| {
                matches!(n.layer, Layer::Fact | Layer::Procedure | Layer::Assessment)
                    || (n.layer == Layer::Preference && n.state == State::Candidate)
            })
            .collect())
    }
}
// An extraction job references a captured episode. A lease limits concurrent
// processing. Its token is checked again inside the publication transaction.
const PENDING: TableDefinition<Key, (u64, u64, u64)> = TableDefinition::new("memory_pending");
use crate::memory::TurnRecord;
pub(in crate::memory) struct Extraction {
    pub id: u64,
    pub record: TurnRecord,
    pub token: u64,
    pub epoch: u64,
}
pub(in crate::memory) struct Proposal {
    pub layer: Layer,
    pub subject: String,
    pub predicate: String,
    pub value: String,
}

impl MemoryStore {
    pub(super) fn archive_ids(&self, w: &WriteTransaction, ids: &[u64]) -> Res<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let tx = sequence(w)?;
        for id in ids {
            if let Ok(mut n) = get(w, self.workspace_id, *id) {
                n.state = State::Archived;
                n.reason = "maintenance".into();
                save(w, self.workspace_id, tx, &mut n)?;
            }
        }
        Ok(())
    }
}

impl MemoryStore {
    /// Replace only a supported portion of the old validity interval. A finite
    /// correction keeps the unchanged suffix with its original sources.
    pub fn correct(
        &self,
        id: u64,
        expected: u64,
        value: &str,
        from: Option<u64>,
        until: Option<u64>,
    ) -> Res<Revision> {
        validate("correction", value)?;
        let w = self.db.begin_write().map_err(err)?;
        let ws = self.workspace_id;
        let mut old = get(&w, ws, id)?;
        if old.tx != expected {
            return Err("memory changed, reload before correcting".into());
        }
        if old.layer != Layer::Fact
            || !matches!(
                old.state,
                State::Active | State::Stale | State::Candidate | State::Tentative
            )
        {
            return Err("not an editable assertion".into());
        }
        let start = from.unwrap_or_else(now);
        let end = until.or(old.valid_until);
        if old.valid_from.is_some_and(|v| start < v)
            || end.is_some_and(|v| v <= start)
            || old.valid_until.zip(end).is_some_and(|(v, u)| u > v)
        {
            return Err("correction outside original interval".into());
        }
        let tx = sequence(&w)?;
        let eid = source(&w, ws, tx, "correction", "user", value, Basis::User)?;
        let mut next = Revision::new(
            take_next_id(&w)?,
            Layer::Fact,
            &old.subject,
            &old.predicate,
            value,
            Basis::User,
        );
        next.conditions = old.conditions.clone();
        next.valid_from = Some(start);
        next.valid_until = end;
        next.support = vec![vec![eid]];
        next.recheck_after = old.recheck_after;
        next.reason = format!("correction of #{id}@{expected}");
        next.replaces = Some(id);
        if end != old.valid_until {
            let mut suffix = old.clone();
            suffix.id = take_next_id(&w)?;
            suffix.valid_from = end;
            suffix.reason = format!("unchanged portion of #{id}");
            suffix.replaces = Some(id);
            save(&w, ws, tx, &mut suffix)?;
            self.project(&w, &suffix)?;
        }
        if old.valid_from.is_none_or(|v| v == start) {
            old.state = State::Superseded;
        }
        old.valid_until = Some(start);
        old.reason = format!("corrected by #{}", next.id);
        save(&w, ws, tx, &mut old)?;
        save(&w, ws, tx, &mut next)?;
        self.project(&w, &next)?;
        w.commit().map_err(err)?;
        Ok(next)
    }
}
mod automatic;
mod erase;
mod jobs;
mod pages;
mod query;
pub(super) use pages::PageMatches;
pub use pages::{MemoryPage, PageDraft, PageKind};
mod read;
mod review;
#[cfg(test)]
mod tests;
