//! One linearization point for desktop requests and already-connected editors.
//! The lock only protects counters, never a model call or an I/O operation.
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct State {
    draining: bool,
    shutdown: bool,
    sealed: bool,
    jobs: usize,
}
#[derive(Default, Clone)]
pub struct Admission(Arc<Mutex<State>>);

#[must_use]
pub struct Job(Admission);

impl Admission {
    pub fn enter(&self) -> Option<Job> {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if state.draining {
            return None;
        }
        state.jobs += 1;
        Some(Job(self.clone()))
    }
    /// Reconciliation and settlement (cancel, approval, queue removal) are
    /// counted too. The final freeze can never race an already admitted call.
    pub fn settle(&self) -> Option<Job> {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if state.sealed {
            return None;
        }
        state.jobs += 1;
        Some(Job(self.clone()))
    }
    pub fn seal(&self) -> bool {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if !state.draining || state.jobs != 0 || state.sealed {
            return false;
        }
        state.sealed = true;
        true
    }
    pub fn unseal(&self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).sealed = false;
    }
    /// Begin a reversible idle or update drain.
    pub fn drain(&self) -> bool {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if state.draining {
            return false;
        }
        state.draining = true;
        true
    }

    /// A signal is independent of an installer's reversible lease.
    pub fn shutdown(&self) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.shutdown = true;
        state.draining = true;
    }

    pub fn shutdown_requested(&self) -> bool {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).shutdown
    }

    pub fn resume(&self) -> bool {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if state.sealed || state.shutdown || !state.draining {
            return false;
        }
        state.draining = false;
        true
    }
    pub fn status(&self) -> (bool, usize) {
        let state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        (state.draining, state.jobs)
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.0 .0.lock().unwrap_or_else(|e| e.into_inner()).jobs -= 1;
    }
}

#[test]
fn drain_counts_existing_work_until_completion() {
    let gate = Admission::default();
    let existing = gate.enter().unwrap();
    let other = gate.clone();
    other.drain();
    assert!(gate.enter().is_none());
    assert_eq!(gate.status(), (true, 1));
    drop(existing);
    assert_eq!(other.status(), (true, 0));
    let settle = gate.settle().unwrap();
    assert!(!gate.seal());
    drop(settle);
    assert!(gate.seal());
    assert!(gate.settle().is_none());
    gate.resume();
    assert!(gate.enter().is_none());
    gate.unseal();
    gate.resume();
    assert!(other.enter().is_some());
}

#[test]
fn shutdown_outlives_a_cancelled_or_expired_drain() {
    let gate = Admission::default();
    assert!(gate.drain());
    assert!(!gate.drain());
    gate.shutdown();
    assert!(!gate.resume());
    assert!(gate.shutdown_requested());
    assert!(gate.enter().is_none());
    let settlement = gate.settle().unwrap();
    assert!(!gate.seal());
    drop(settlement);
    assert!(gate.seal());
    gate.unseal();
    assert!(!gate.resume());
    assert!(gate.enter().is_none());
}
