//! Executable examples for the proposed contract, isolated from real session data.
//! The database fixture models one single-valued slot per workspace. Its caller
//! supplies already-authorized edits with synthetic, immutable evidence IDs.

use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Barrier;

type Workspace = u64;
type Tx = u64;
type Evidence = u32;
const TIMELINES: TableDefinition<(Workspace, Tx), &[u8]> = TableDefinition::new("timelines");
const RECEIPTS: TableDefinition<(Workspace, u64), &[u8]> = TableDefinition::new("receipts");
const DENIED: TableDefinition<(Workspace, Evidence), ()> = TableDefinition::new("denied");
const CLOCK: TableDefinition<u8, Tx> = TableDefinition::new("clock");

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
struct Span {
    start: u32,
    // None here is an explicit "until changed". Unknown dates are not admitted.
    end: Option<u32>,
    command: String,
    evidence: Evidence,
}

fn span(start: u32, end: Option<u32>, command: &str, evidence: Evidence) -> Span {
    Span {
        start,
        end,
        command: command.into(),
        evidence,
    }
}

impl Span {
    fn contains(&self, day: u32) -> bool {
        self.start <= day && self.end.is_none_or(|end| day < end)
    }
}

// Each edit is a change or an authoritative correction, never a mere suggestion.
fn replace_range(old: Vec<Span>, new: Span) -> Vec<Span> {
    let mut out = Vec::new();
    for item in old {
        if item.end.is_some_and(|end| end <= new.start)
            || new.end.is_some_and(|end| end <= item.start)
        {
            out.push(item);
            continue;
        }
        if item.start < new.start {
            out.push(Span {
                end: Some(new.start),
                ..item.clone()
            });
        }
        if let Some(end) = new.end.filter(|&day| item.contains(day)) {
            out.push(Span { start: end, ..item });
        }
    }
    out.push(new);
    out.sort_by_key(|s| s.start);
    out
}

#[derive(Debug, Eq, PartialEq)]
enum Error {
    Conflict,
    KeyReused,
    Erased,
    Invalid,
}

// Transactions dropped before commit roll back, including this sequence number.
fn next_tx(write: &redb::WriteTransaction) -> Tx {
    let mut clock = write.open_table(CLOCK).unwrap();
    let next = clock.get(0).unwrap().map_or(1, |t| t.value() + 1);
    clock.insert(0, next).unwrap();
    next
}

fn revise(db: &Database, ws: Workspace, op: u64, expected: Tx, change: Span) -> Result<Tx, Error> {
    let write = db.begin_write().unwrap();
    let tx = next_tx(&write);
    {
        let denied = write.open_table(DENIED).unwrap();
        if denied.get((ws, change.evidence)).unwrap().is_some() {
            return Err(Error::Erased);
        }
        let mut receipts = write.open_table(RECEIPTS).unwrap();
        if let Some(previous) = receipts.get((ws, op)).unwrap() {
            let (head, body, result): (Tx, Span, Tx) =
                serde_json::from_slice(previous.value()).unwrap();
            return if (head, body) == (expected, change) {
                Ok(result)
            } else {
                Err(Error::KeyReused)
            };
        }
        if change.end.is_some_and(|end| end <= change.start) || change.evidence == 0 {
            return Err(Error::Invalid);
        }
        let mut history = write.open_table(TIMELINES).unwrap();
        let (head, old) = history
            .range((ws, 0)..=(ws, Tx::MAX))
            .unwrap()
            .next_back()
            .map(|row| {
                let (k, v) = row.unwrap();
                (
                    k.value().1,
                    serde_json::from_slice::<Vec<Span>>(v.value()).unwrap(),
                )
            })
            .unwrap_or_default();
        if expected != head {
            return Err(Error::Conflict);
        }
        let receipt = serde_json::to_vec(&(head, &change, tx)).unwrap();
        let timeline = replace_range(old, change);
        let data = serde_json::to_vec(&timeline).unwrap();
        history.insert((ws, tx), data.as_slice()).unwrap();
        receipts.insert((ws, op), receipt.as_slice()).unwrap();
    }
    write.commit().unwrap();
    Ok(tx)
}

// Select the transaction first. A gap in that timeline cannot fall through to an
// earlier snapshot. The deletion barrier uses today's policy, even for a past view.
fn view(db: &Database, ws: Workspace, day: u32, known: Tx) -> Option<Span> {
    let read = db.begin_read().unwrap();
    let history = read.open_table(TIMELINES).unwrap();
    let (_, row) = history
        .range((ws, 0)..=(ws, known))
        .unwrap()
        .next_back()?
        .unwrap();
    let recorded: Vec<Span> = serde_json::from_slice(row.value()).unwrap();
    let item = recorded.into_iter().find(|s| s.contains(day))?;
    let denied = read.open_table(DENIED).unwrap();
    if denied.get((ws, item.evidence)).unwrap().is_some() {
        return None;
    }
    Some(item)
}

#[test]
fn late_correction_preserves_old_beliefs_and_both_interval_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fixture.redb");
    let db = Database::create(&path).unwrap();
    let first = span(1, None, "make test", 1);
    assert_eq!(revise(&db, 7, 11, 0, first.clone()), Ok(1));
    assert_eq!(revise(&db, 7, 12, 1, span(10, None, "just test", 2)), Ok(2));
    assert_eq!(revise(&db, 7, 13, 2, span(8, None, "just test", 3)), Ok(3));
    drop(db);

    let db = Database::open(path).unwrap();
    assert_eq!(view(&db, 7, 1, 0), None);
    assert_eq!(view(&db, 7, 0, 3), None);
    assert_eq!(view(&db, 7, 12, 1), Some(first.clone()));
    assert_eq!(view(&db, 7, 9, 2), Some(span(1, Some(10), "make test", 1)));
    assert_eq!(view(&db, 7, 10, 2), Some(span(10, None, "just test", 2)));
    assert_eq!(view(&db, 7, 7, 3), Some(span(1, Some(8), "make test", 1)));
    assert_eq!(view(&db, 7, 8, 3), Some(span(8, None, "just test", 3)));
    assert_eq!(view(&db, 7, 9, 3), Some(span(8, None, "just test", 3)));
    assert_eq!(view(&db, 8, 9, 3), None);
    // The original receipt remains idempotent after later revisions and restart.
    assert_eq!(revise(&db, 7, 11, 0, first), Ok(1));
    assert_eq!(
        revise(&db, 7, 11, 0, span(1, None, "changed", 1)),
        Err(Error::KeyReused)
    );
    assert_eq!(
        revise(&db, 7, 14, 3, span(5, Some(5), "empty", 4)),
        Err(Error::Invalid)
    );
    assert_eq!(
        revise(&db, 7, 15, 3, span(5, None, "unsupported", 0)),
        Err(Error::Invalid)
    );
    assert_eq!(
        revise(&db, 7, 16, 3, span(6, Some(11), "temporary", 4)),
        Ok(4)
    );
    assert_eq!(view(&db, 7, 5, 4), Some(span(1, Some(6), "make test", 1)));
    assert_eq!(view(&db, 7, 9, 4), Some(span(6, Some(11), "temporary", 4)));
    assert_eq!(view(&db, 7, 11, 4), Some(span(11, None, "just test", 3)));
}

#[test]
fn concurrent_confirmations_cannot_overwrite_each_other() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::create(dir.path().join("fixture.redb")).unwrap();
    let start = Barrier::new(2);
    std::thread::scope(|s| {
        let submit = |op, command| {
            start.wait();
            revise(&db, 1, op, 0, span(1, None, command, op as u32))
        };
        let a = s.spawn(move || submit(1, "make test"));
        let b = s.spawn(move || submit(2, "just test"));
        let winner = match (a.join().unwrap(), b.join().unwrap()) {
            (Ok(1), Err(Error::Conflict)) => "make test",
            (Err(Error::Conflict), Ok(1)) => "just test",
            result => panic!("unexpected commits: {result:?}"),
        };
        assert_eq!(view(&db, 1, 1, Tx::MAX).unwrap().command, winner);
    });
}

#[test]
fn erasure_barrier_overrides_history_replay_and_late_writes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fixture.redb");
    let db = Database::create(&path).unwrap();
    let old = span(1, None, "forget this", 44);
    assert_eq!(revise(&db, 1, 10, 0, old.clone()), Ok(1));
    assert_eq!(revise(&db, 2, 10, 0, span(1, None, "other", 44)), Ok(2));
    assert_eq!(revise(&db, 1, 11, 1, span(3, None, "keep", 45)), Ok(3));
    // First stage of erasure only. Content cleanup is intentionally not simulated.
    let write = db.begin_write().unwrap();
    next_tx(&write);
    write
        .open_table(DENIED)
        .unwrap()
        .insert((1, 44), ())
        .unwrap();
    write.commit().unwrap();
    drop(db);
    let db = Database::open(path).unwrap();
    assert_eq!(view(&db, 1, 1, 1), None);
    assert_eq!(view(&db, 1, 1, Tx::MAX), None);
    assert_eq!(revise(&db, 1, 10, 0, old.clone()), Err(Error::Erased));
    assert_eq!(revise(&db, 1, 12, 3, old), Err(Error::Erased));
    assert_eq!(view(&db, 1, 3, Tx::MAX).unwrap().command, "keep");
    assert_eq!(view(&db, 2, 1, Tx::MAX).unwrap().command, "other");
}

#[test]
fn bounded_corrections_match_a_day_by_day_oracle_across_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fixture.redb");
    let mut db = Database::create(&path).unwrap();
    let mut days = [None; 64];
    let mut oracle = Vec::new();
    for i in 1..=128_u32 {
        let start = (i * 37) % 64;
        let end = (start + 1 + i % 11).min(64);
        let change = span(start, Some(end), "fixture", i);
        let tx = u64::from(i);
        assert_eq!(revise(&db, 1, tx, tx - 1, change), Ok(tx));
        days[start as usize..end as usize].fill(Some(i));
        oracle.push(days);
        if i % 16 == 0 {
            drop(db);
            db = Database::open(&path).unwrap();
        }
    }
    for (offset, expected) in oracle.iter().enumerate() {
        for (day, value) in expected.iter().enumerate() {
            let actual = view(&db, 1, day as u32, offset as u64 + 1);
            assert_eq!(
                actual.map(|s| s.evidence),
                *value,
                "revision {}, day {day}",
                offset + 1
            );
        }
    }
}

// Independent deterministic read model for a single authorized scope and time.
// Each group needs every input. One whole group suffices for a witness.
type Id = &'static str;
type Ids = BTreeSet<Id>;

#[derive(Default)]
struct Proofs {
    sources: Ids,
    disputed: Ids,
    groups: BTreeMap<Id, Vec<Vec<Id>>>,
    dependents: BTreeMap<Id, Ids>,
}

impl Proofs {
    fn add(&mut self, child: Id, groups: Vec<Vec<Id>>) {
        assert!(!self.sources.contains(child) && !self.groups.contains_key(child));
        for &parent in groups.iter().flatten() {
            self.dependents.entry(parent).or_default().insert(child);
        }
        self.groups.insert(child, groups);
    }

    fn affected(&self, root: Id) -> Ids {
        let mut found = Ids::new();
        let mut pending = vec![root];
        while let Some(parent) = pending.pop() {
            if found.insert(parent) {
                pending.extend(self.dependents.get(parent).into_iter().flatten().copied());
            }
        }
        found.remove(root);
        found
    }

    fn witness(&self, id: Id) -> Option<Ids> {
        self.visit(id, &mut Ids::new())
    }

    fn visit(&self, id: Id, path: &mut Ids) -> Option<Ids> {
        if self.disputed.contains(id) || path.contains(id) {
            return None;
        }
        if self.sources.contains(id) {
            return Some(Ids::from([id]));
        }
        let alternatives = self.groups.get(id)?;
        path.insert(id);
        let result = alternatives
            .iter()
            .filter(|g| !g.is_empty())
            .find_map(|group| {
                let mut all = Ids::new();
                for parent in group {
                    all.extend(self.visit(parent, path)?);
                }
                Some(all)
            });
        path.remove(id);
        result
    }
}

#[test]
fn a_lost_input_blocks_only_conclusions_without_an_independent_witness() {
    let mut p = Proofs::default();
    p.sources
        .extend(["rule", "manifest", "fixture run", "user"]);
    p.add("command", vec![vec!["rule"], vec!["manifest"]]);
    p.add("prepare", vec![vec!["fixture run"]]);
    p.add("procedure", vec![vec!["command", "prepare"]]);
    p.add("note", vec![vec!["command", "procedure"]]);
    p.add("preference", vec![vec!["user"]]);
    assert_eq!(
        p.affected("rule"),
        Ids::from(["command", "procedure", "note"])
    );
    assert_eq!(p.witness("note"), Some(Ids::from(["rule", "fixture run"])));
    p.sources.remove("rule");
    assert_eq!(
        p.witness("note"),
        Some(Ids::from(["manifest", "fixture run"]))
    );
    // No repair pass ran between invalidating a leaf and reading the note.
    p.sources.remove("fixture run");
    assert_eq!(p.witness("note"), None);
    assert_eq!(p.witness("procedure"), None);
    assert_eq!(p.witness("command"), Some(Ids::from(["manifest"])));
    assert_eq!(p.witness("preference"), Some(Ids::from(["user"])));
}

#[test]
fn contested_inputs_block_consumers_and_repetition_cannot_create_proof() {
    let mut p = Proofs::default();
    p.sources.extend(["document", "other document"]);
    p.add("first", vec![vec!["document"]]);
    p.add("second", vec![vec!["other document"]]);
    p.add("procedure", vec![vec!["first"]]);
    // Simulate a host conflict decision for one overlapping interval.
    p.disputed.extend(["first", "second"]);
    for id in ["first", "second", "procedure"] {
        assert_eq!(p.witness(id), None);
    }
    p.add("repetition", vec![vec!["absent"; 100]]);
    p.add("empty", vec![vec![]]);
    p.add("cycle", vec![vec!["cycle"]]);
    for id in ["repetition", "empty", "cycle"] {
        assert_eq!(p.witness(id), None);
    }
    p.add("quoted", vec![vec!["document"]]);
    p.add("echoes", vec![vec!["document", "quoted", "document"]]);
    assert_eq!(p.witness("echoes"), Some(Ids::from(["document"])));
}

// A disposable request view for one slot. Simulate a compactor retaining only
// the query reference, and two destinations with different disclosure limits.
#[derive(Serialize, Deserialize)]
struct RecallRef {
    workspace: Workspace,
    day: u32,
}

impl RecallRef {
    fn render(&self, db: &Database, allowed: Workspace, budget_bytes: usize) -> Option<Vec<u8>> {
        if self.workspace != allowed {
            return None;
        }
        let span = view(db, allowed, self.day, Tx::MAX)?;
        let encoded = serde_json::to_vec(&span).unwrap();
        (encoded.len() <= budget_bytes).then_some(encoded)
    }
}

#[test]
fn a_compacted_reference_resolves_again_under_each_destination_policy() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::create(dir.path().join("fixture.redb")).unwrap();
    let before = span(1, None, "make test", 1);
    let after = span(8, None, "just test", 3);
    assert_eq!(revise(&db, 7, 1, 0, before.clone()), Ok(1));
    let mut manifest = serde_json::to_vec(&RecallRef {
        workspace: 7,
        day: 9,
    })
    .unwrap();
    for round in 0..24 {
        if round == 12 {
            assert_eq!(revise(&db, 7, 2, 1, after.clone()), Ok(2));
        }
        let reference: RecallRef = serde_json::from_slice(&manifest).unwrap();
        let expected = if round < 12 { &before } else { &after };
        let full = reference.render(&db, 7, 512).unwrap();
        assert_eq!(serde_json::from_slice::<Span>(&full).unwrap(), *expected);
        // Switching destinations cannot leak across workspaces or truncate proof.
        assert_eq!(reference.render(&db, 8, 512), None);
        assert_eq!(reference.render(&db, 7, full.len() - 1), None);
        assert_eq!(reference.render(&db, 7, full.len()), Some(full));
        manifest = serde_json::to_vec(&reference).unwrap();
        assert!(!std::str::from_utf8(&manifest).unwrap().contains("test"));
    }
    assert_eq!(view(&db, 7, 9, 1), Some(before));
    assert_eq!(view(&db, 7, 9, 2), Some(after));
    assert_eq!(
        db.begin_read()
            .unwrap()
            .open_table(CLOCK)
            .unwrap()
            .get(0)
            .unwrap()
            .unwrap()
            .value(),
        2
    );
}
