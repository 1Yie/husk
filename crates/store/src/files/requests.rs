//! Request identity is local to a workspace journal, session and client. Keep
//! the transition on the same Commit line as the history or queue it describes.
//! The index is only a cache. Replaying a journal never re-runs an operation.
use super::*;
use std::collections::HashSet;

// The Core is the sole owner of a profile. A generation can outlive an
// individual actor or a failed save. Track only work which can still finish.
type TurnKey = (String, i64, String);
pub(super) type ActiveRequests = Arc<Mutex<HashSet<TurnKey>>>;

#[derive(Debug)]
#[must_use]
pub struct RequestLease {
    active: ActiveRequests,
    key: TurnKey,
}

impl Drop for RequestLease {
    fn drop(&mut self) {
        self.active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.key);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestState {
    Accepted,
    Queued,
    /// A live control was delivered to the engine's input channel. This is
    /// not a commitment that the surrounding turn has finished.
    Dispatched,
    Completed,
    Cancelled,
    Failed,
    Interrupted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub client_id: String,
    pub request_id: String,
    pub fingerprint: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub operation: String,
    pub generation: String,
    pub turn: String,
    pub state: RequestState,
    /// Retained until the result and any history are committed or reviewed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
}

impl Receipt {
    pub(super) fn key(&self) -> String {
        key(&self.client_id, &self.request_id)
    }
    pub fn finish(&self, state: RequestState) -> Self {
        Self {
            state,
            input: None,
            ..self.clone()
        }
    }
}

fn key(client: &str, request: &str) -> String {
    format!("{}:{client}{request}", client.len())
}

impl JournalWriter {
    pub(super) fn transition(&mut self, next: Option<Receipt>) -> std::io::Result<()> {
        let Some(next) = next else { return Ok(()) };
        let key = next.key();
        match (self.index.requests.get(&key), next.state) {
            (None, RequestState::Accepted | RequestState::Queued) => {}
            (
                Some(existing),
                RequestState::Dispatched
                | RequestState::Completed
                | RequestState::Cancelled
                | RequestState::Failed
                | RequestState::Interrupted,
            ) if existing.state == RequestState::Accepted
                && existing.finish(next.state) == next => {}
            _ => return Err(io_err("Request conflict or already committed")),
        }
        self.index.requests.insert(key, next.clone());
        self.receipt = Some(next);
        Ok(())
    }
}

impl SessionStore {
    /// Register before publishing Accepted. A queue promotion publishes its
    /// admission in the same commit as the removal, so it reserves this lease
    /// without writing a separate admission record.
    pub fn reserve_request(
        &self,
        id: i64,
        receipt: &Receipt,
    ) -> std::io::Result<Arc<RequestLease>> {
        if receipt.state != RequestState::Accepted {
            return Err(io_err("Expected an accepted request"));
        }
        let key = (self.ws.clone(), id, receipt.turn.clone());
        let active = self.db.active_requests.clone();
        if !active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key.clone())
        {
            return Err(io_err("Turn is already active"));
        }
        Ok(Arc::new(RequestLease { active, key }))
    }

    pub fn admit_request(&self, id: i64, receipt: Receipt) -> std::io::Result<Arc<RequestLease>> {
        let lease = self.reserve_request(id, &receipt)?;
        self.write(id, |w| w.transition(Some(receipt)))?;
        Ok(lease)
    }

    fn needs_review(&self, id: i64, row: &Receipt) -> bool {
        row.state == RequestState::Accepted
            && !self
                .db
                .active_requests
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&(self.ws.clone(), id, row.turn.clone()))
    }

    pub fn receipt(
        &self,
        id: i64,
        client: &str,
        request: &str,
    ) -> std::io::Result<Option<Receipt>> {
        let key = key(client, request);
        let row = self.read_index(id)?.requests.remove(&key);
        if !row.as_ref().is_some_and(|r| self.needs_review(id, r)) {
            return Ok(row);
        }
        // An actor could commit and drop its lease between the index read
        // and the ownership check. A turn cannot regain ownership. Only
        // project it as interrupted if the same admission is still pending
        // on a fresh read. A status reader never takes the writer's lock.
        let mut current = self.read_index(id)?.requests.remove(&key);
        if let (Some(before), Some(after)) = (row, &mut current) {
            if before.turn == after.turn && after.state == RequestState::Accepted {
                after.state = RequestState::Interrupted;
            }
        }
        Ok(current)
    }

    pub fn interrupted(&self, id: i64) -> std::io::Result<Vec<Receipt>> {
        let pending: Vec<_> = self
            .read_index(id)?
            .requests
            .into_values()
            .filter(|r| self.needs_review(id, r))
            .collect();
        if pending.is_empty() {
            return Ok(pending);
        }
        // Same read / ownership / recheck order as receipt(), with one
        // recheck for the entire batch, including concurrent acknowledgements.
        let current = self.read_index(id)?;
        Ok(pending
            .into_iter()
            .filter(|r| current.requests.get(&r.key()) == Some(r))
            .map(|mut r| {
                r.state = RequestState::Interrupted;
                r
            })
            .collect())
    }

    /// Settle a user-reviewed uncertain outcome without executing it again.
    /// Only the exact admission whose executor is gone can be acknowledged.
    pub fn acknowledge_request(
        &self,
        id: i64,
        client: &str,
        request: &str,
        turn: &str,
    ) -> std::io::Result<()> {
        self.write(id, |w| {
            let row = w
                .index
                .requests
                .get(&key(client, request))
                .filter(|r| r.turn == turn && self.needs_review(id, r))
                .ok_or_else(|| io_err("No matching interrupted request"))?;
            w.transition(Some(row.finish(RequestState::Interrupted)))
        })
    }

    /// Only pre-start cancellation and delivery of a live steer have no
    /// associated history. Model outcomes must go through commit_turn_with_request.
    pub fn record_control_result(&self, id: i64, receipt: Receipt) -> std::io::Result<()> {
        if !matches!(
            receipt.state,
            RequestState::Cancelled | RequestState::Dispatched
        ) {
            return Err(io_err("A turn result must be committed with its history"));
        }
        self.write(id, |w| w.transition(Some(receipt)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn active_queue_claim_is_never_an_interruption_on_another_handle() {
        let db = SessionDatabase::memory().unwrap();
        let open = || SessionStore::open_with(Path::new("/queue-lock"), db.clone()).unwrap();
        let worker = open();
        let reader = open();
        worker
            .edit_queue(1, QueueEdit::Append("once".into()))
            .unwrap();
        let lease = worker
            .edit_queue(1, QueueEdit::Claim { history: 0 })
            .unwrap()
            .lease
            .unwrap();
        let claim = lease.claim.clone();
        assert_eq!(reader.interrupted_queue(1).unwrap(), None);
        let error = reader.acknowledge_interrupted(1, claim.id).unwrap_err();
        assert!(lock_contended(&error), "{error}");
        drop(lease);
        assert_eq!(reader.interrupted_queue(1).unwrap(), Some(claim.clone()));
        assert!(reader.acknowledge_interrupted(1, claim.id + 1).is_err());
        reader.acknowledge_interrupted(1, claim.id).unwrap();
        assert_eq!(worker.interrupted_queue(1).unwrap(), None);
        assert!(reader.acknowledge_interrupted(1, claim.id).is_err());
    }

    #[test]
    fn index_write_failure_cannot_turn_a_committed_receipt_into_a_rejection() {
        let store =
            SessionStore::open_with(Path::new("/index-fail"), SessionDatabase::memory().unwrap())
                .unwrap();
        // A directory at the cache name forces atomic replacement to fail
        // without affecting the journal or depending on host disk capacity.
        std::fs::create_dir(store.index(1)).unwrap();
        let start = Receipt {
            client_id: "window".into(),
            request_id: "attempt".into(),
            operation: "prompt".into(),
            fingerprint: "same".into(),
            generation: "owner".into(),
            turn: "first".into(),
            state: RequestState::Accepted,
            input: Some("one".into()),
        };
        let _live = store.admit_request(1, start.clone()).unwrap();
        assert_eq!(
            store.receipt(1, "window", "attempt").unwrap().unwrap(),
            start
        );
        let end = start.finish(RequestState::Completed);
        store
            .commit_turn_with_request(
                &[ChatMessage::user("one")],
                empty_meta(1),
                0,
                Some(end.clone()),
            )
            .unwrap();
        assert!(store.admit_request(1, start).is_err());
        std::fs::remove_dir(store.index(1)).unwrap();
        assert_eq!(store.receipt(1, "window", "attempt").unwrap(), Some(end));
        assert_eq!(store.load_history_checked(1).unwrap().unwrap().len(), 1);
        assert!(store.index(1).is_file());
    }

    #[test]
    fn rebuilding_many_receipts_rejects_a_torn_delete_after_the_last_commit() {
        let store = SessionStore::open_with(
            Path::new("/receipt-rebuild"),
            SessionDatabase::memory().unwrap(),
        )
        .unwrap();
        store
            .commit_turn(&[ChatMessage::user("keep")], empty_meta(1))
            .unwrap();
        let mut file = BufWriter::new(
            OpenOptions::new()
                .append(true)
                .open(store.journal(1))
                .unwrap(),
        );
        for n in 0..5000 {
            let row = Receipt {
                client_id: "window".into(),
                request_id: n.to_string(),
                operation: "prompt".into(),
                fingerprint: "hash".into(),
                generation: "owner".into(),
                turn: format!("{n:032x}"),
                state: RequestState::Accepted,
                input: Some("do work".into()),
            };
            for receipt in [row.clone(), row.finish(RequestState::Completed)] {
                serde_json::to_writer(
                    &mut file,
                    &Record::Commit {
                        receipt: Some(receipt),
                        has_history: true,
                        history_generation: 1,
                    },
                )
                .unwrap();
                file.write_all(b"\n").unwrap();
            }
        }
        file.write_all(b"{\"type\":\"deleted\"}\n{\"type\":\"commit\"")
            .unwrap();
        file.flush().unwrap();
        drop(file);
        // Exercise a stale cache, a complete cache followed by the same tail,
        // and a full rebuild with no cache.
        for remove_cache in [false, false, true] {
            if remove_cache {
                std::fs::remove_file(store.index(1)).unwrap();
            }
            let restored = store.read_index(1).unwrap();
            assert!(!restored.deleted);
            assert_eq!(restored.messages.len(), 1);
            assert_eq!(restored.meta.unwrap().id, 1);
            assert_eq!(restored.requests.len(), 5000);
            for n in [0, 2500, 4999] {
                let row = &restored.requests[&key("window", &n.to_string())];
                assert_eq!(row.state, RequestState::Completed);
                assert_eq!(row.turn, format!("{n:032x}"));
                assert_eq!(row.input, None);
            }
        }
    }

    #[test]
    fn duplicate_and_changed_payloads_cannot_overwrite_durable_receipts() {
        let store = SessionStore::open_with(
            Path::new("/receipt-test"),
            SessionDatabase::memory().unwrap(),
        )
        .unwrap();
        let request = Receipt {
            client_id: "c".into(),
            request_id: "r".into(),
            generation: "g".into(),
            turn: "t".into(),
            operation: "prompt".into(),
            fingerprint: "f".into(),
            state: RequestState::Accepted,
            input: Some("do work".into()),
        };
        let live = store.admit_request(1, request.clone()).unwrap();
        assert!(store.admit_request(1, request.clone()).is_err());
        assert!(store
            .record_control_result(1, request.finish(RequestState::Failed))
            .is_err());
        let mut conflict = request.finish(RequestState::Cancelled);
        conflict.fingerprint = "another".into();
        assert!(store.record_control_result(1, conflict).is_err());
        assert!(store.interrupted(1).unwrap().is_empty());
        let mut other = request.clone();
        other.request_id = "second".into();
        other.turn = "t2".into();
        let second = store.admit_request(1, other.clone()).unwrap();
        assert!(store
            .acknowledge_request(1, "c", "second", "wrong")
            .is_err());
        assert!(store.acknowledge_request(1, "c", "second", "t2").is_err());
        drop(second);
        let pending = store.interrupted(1).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].input.as_deref(), Some("do work"));
        assert_eq!(pending[0].state, RequestState::Interrupted);
        assert_eq!(
            store.receipt(1, "c", "second").unwrap().as_ref(),
            pending.first()
        );
        assert!(store.acknowledge_request(1, "c", "second", "t").is_err());
        store.acknowledge_request(1, "c", "second", "t2").unwrap();
        assert!(store.interrupted(1).unwrap().is_empty());
        assert_eq!(
            store.receipt(1, "c", "second").unwrap().unwrap(),
            other.finish(RequestState::Interrupted)
        );
        assert!(store.admit_request(1, other).is_err());
        let done = request.finish(RequestState::Completed);
        store
            .commit_turn_with_request(
                &[ChatMessage::user("do work")],
                empty_meta(1),
                0,
                Some(done.clone()),
            )
            .unwrap();
        drop(live);
        std::fs::remove_file(store.index(1)).unwrap();
        assert_eq!(store.receipt(1, "c", "r").unwrap(), Some(done));
        assert!(store.receipt(1, "d", "r").unwrap().is_none());
        assert!(store.receipt(2, "c", "r").unwrap().is_none());
        assert!(store.interrupted(1).unwrap().is_empty());
        assert!(store.admit_request(1, request).is_err());
    }
}
