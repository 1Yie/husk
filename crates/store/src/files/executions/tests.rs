use super::*;
use crate::SessionMeta;
use serde_json::json;
use std::sync::{Arc, Barrier};

fn store() -> (tempfile::TempDir, Arc<SessionStore>) {
    let dir = tempfile::tempdir().unwrap();
    let store = SessionStore::open_at(dir.path(), &dir.path().join("database")).unwrap();
    for id in [1, 2] {
        store
            .upsert_meta(SessionMeta {
                id,
                ..SessionMeta::default()
            })
            .unwrap();
    }
    (dir, Arc::new(store))
}

fn scope(id: &str) -> ExecutionScope<'_> {
    ExecutionScope {
        session_id: 1,
        agent_id: "agent:one",
        execution_id: id,
    }
}

fn begin(store: &SessionStore, id: &str) {
    store
        .begin_execution(scope(id), &ExecutionLimits::default())
        .unwrap();
}

fn log(store: &SessionStore, id: &str) -> PathBuf {
    store.execution_root(1).join(hex(id)).join("audit.bin")
}

#[test]
fn durable_start_events_terminal_and_cold_pagination() {
    let (dir, store) = store();
    begin(&store, "exec-1");
    let event =
        json!({"tool": "arbitrary", "args": {"session_id": "opaque"}, "result": [1, false]});
    assert_eq!(
        store
            .append_execution_event(scope("exec-1"), &event)
            .unwrap(),
        1
    );
    assert_eq!(
        store
            .append_execution_event(scope("exec-1"), &Value::Null)
            .unwrap(),
        2
    );
    let finished = store
        .finish_execution(scope("exec-1"), ExecutionStatus::Completed, Some(&event))
        .unwrap();
    assert_eq!(finished.status, ExecutionStatus::Completed);
    assert_eq!(finished.event_count, 4);
    assert_eq!(
        store
            .finish_execution(scope("exec-1"), ExecutionStatus::Completed, Some(&event))
            .unwrap(),
        finished
    );
    assert!(matches!(
        store.finish_execution(scope("exec-1"), ExecutionStatus::Failed, None),
        Err(ExecutionError::Terminal(ExecutionStatus::Completed))
    ));
    assert!(matches!(
        store.finish_execution(scope("exec-1"), ExecutionStatus::Completed, None),
        Err(ExecutionError::Terminal(_))
    ));
    assert!(matches!(
        store.append_execution_event(scope("exec-1"), &event),
        Err(ExecutionError::Terminal(_))
    ));
    assert!(matches!(
        store.retain_execution_output(scope("exec-1"), "text/plain", b"late"),
        Err(ExecutionError::Terminal(_))
    ));
    assert!(matches!(
        store.begin_execution(scope("exec-1"), &ExecutionLimits::default()),
        Err(ExecutionError::AlreadyExists)
    ));

    let cold = SessionStore::open_at(dir.path(), &dir.path().join("database")).unwrap();
    assert_eq!(cold.execution_info(scope("exec-1")).unwrap(), finished);
    let first = cold.execution_events(scope("exec-1"), 0, 2, 4096).unwrap();
    assert_eq!(first.events.len(), 2);
    assert_eq!(first.next_sequence, 2);
    assert!(!first.complete);
    assert_eq!(first.events[1].record, ExecutionEventKind::Event { event });
    let second = cold
        .execution_events(scope("exec-1"), first.next_sequence, 2, 4096)
        .unwrap();
    assert_eq!(
        second.events.iter().map(|e| e.sequence).collect::<Vec<_>>(),
        [2, 3]
    );
    assert!(second.complete);
    assert!(
        cold.execution_events(scope("exec-1"), 4, 1, 4096)
            .unwrap()
            .complete
    );
    assert!(matches!(
        cold.execution_events(scope("exec-1"), 5, 1, 4096),
        Err(ExecutionError::Invalid(_))
    ));
}

#[test]
fn trusted_owner_and_session_check_every_public_operation() {
    let (_dir, store) = store();
    begin(&store, "owned");
    let output = store
        .retain_execution_output(scope("owned"), "text/plain", b"secret")
        .unwrap();
    let wrong = ExecutionScope {
        agent_id: "agent:two",
        ..scope("owned")
    };
    assert!(matches!(
        store.begin_execution(wrong, &ExecutionLimits::default()),
        Err(ExecutionError::OwnerMismatch)
    ));
    assert!(matches!(
        store.execution_info(wrong),
        Err(ExecutionError::OwnerMismatch)
    ));
    assert!(matches!(
        store.execution_events(wrong, 0, 1, 4096),
        Err(ExecutionError::OwnerMismatch)
    ));
    assert!(matches!(
        store.append_execution_event(wrong, &Value::Null),
        Err(ExecutionError::OwnerMismatch)
    ));
    assert!(matches!(
        store.finish_execution(wrong, ExecutionStatus::Completed, None),
        Err(ExecutionError::OwnerMismatch)
    ));
    assert!(matches!(
        store.mark_execution_interrupted(wrong, None),
        Err(ExecutionError::OwnerMismatch)
    ));
    assert!(matches!(
        store.retain_execution_output(wrong, "text/plain", b"x"),
        Err(ExecutionError::OwnerMismatch)
    ));
    assert!(matches!(
        store.execution_output(wrong, &output.output_id, 0, 1),
        Err(ExecutionError::OwnerMismatch)
    ));
    let other_session = ExecutionScope {
        session_id: 2,
        ..scope("owned")
    };
    assert!(matches!(
        store.execution_info(other_session),
        Err(ExecutionError::NotFound)
    ));
    store
        .begin_execution(other_session, &ExecutionLimits::default())
        .unwrap();
    assert!(matches!(
        store.execution_output(other_session, &output.output_id, 0, 1),
        Err(ExecutionError::NotFound)
    ));
    let target = store.execution_root(2).join(hex("owned")).join("audit.bin");
    fs::copy(log(&store, "owned"), target).unwrap();
    assert!(matches!(
        store.execution_info(other_session),
        Err(ExecutionError::Corrupt(_))
    ));
}

#[test]
fn identifiers_and_missing_sessions_cannot_create_or_escape_state() {
    let (_dir, store) = store();
    for id in [
        "",
        ".",
        "..",
        "../escape",
        "/tmp",
        "a/b",
        "a\\b",
        "a\n",
        "日本語",
    ] {
        assert!(matches!(
            store.begin_execution(scope(id), &ExecutionLimits::default()),
            Err(ExecutionError::Invalid(_))
        ));
    }
    let long = "x".repeat(129);
    assert!(matches!(
        store.begin_execution(scope(&long), &ExecutionLimits::default()),
        Err(ExecutionError::Invalid(_))
    ));
    let missing = ExecutionScope {
        session_id: 999,
        ..scope("missing")
    };
    assert!(matches!(
        store.begin_execution(missing, &ExecutionLimits::default()),
        Err(ExecutionError::NotFound)
    ));
    assert!(!store.execution_root(999).exists());
    let maximum = "x".repeat(MAX_ID_BYTES);
    store
        .begin_execution(scope(&maximum), &ExecutionLimits::default())
        .unwrap();
    assert_eq!(
        store.execution_info(scope(&maximum)).unwrap().status,
        ExecutionStatus::Running
    );
    let too_long = "x".repeat(MAX_ID_BYTES + 1);
    assert!(matches!(
        store.begin_execution(scope(&too_long), &ExecutionLimits::default()),
        Err(ExecutionError::Invalid(_))
    ));
    begin(&store, "ok");
    for output_id in ["../data", "", "/etc/passwd", "o.."] {
        assert!(matches!(
            store.execution_output(scope("ok"), output_id, 0, 1),
            Err(ExecutionError::Invalid(_))
        ));
    }
}

#[test]
fn session_delete_serializes_with_writers_and_never_resurrects_state() {
    let (_dir, store) = store();
    begin(&store, "delete-race");
    let barrier = Arc::new(Barrier::new(9));
    std::thread::scope(|threads| {
        let mut writers = Vec::new();
        for _ in 0..8 {
            let barrier = barrier.clone();
            let store = store.clone();
            writers.push(threads.spawn(move || {
                barrier.wait();
                store.append_execution_event(scope("delete-race"), &Value::Null)
            }));
        }
        barrier.wait();
        store.remove(1).unwrap();
        for writer in writers {
            match writer.join().unwrap() {
                Ok(_) | Err(ExecutionError::NotFound) => {}
                other => panic!("unexpected deletion race result: {other:?}"),
            }
        }
    });
    assert!(!store.execution_root(1).parent().unwrap().exists());
    assert!(matches!(
        store.begin_execution(scope("new"), &ExecutionLimits::default()),
        Err(ExecutionError::NotFound)
    ));
    assert!(matches!(
        store.execution_info(scope("delete-race")),
        Err(ExecutionError::NotFound)
    ));
    assert!(matches!(
        store.append_execution_event(scope("delete-race"), &Value::Null),
        Err(ExecutionError::NotFound)
    ));
    assert!(matches!(
        store.retain_execution_output(scope("delete-race"), "text/plain", b"x"),
        Err(ExecutionError::NotFound)
    ));
    assert!(!store.execution_root(1).parent().unwrap().exists());
}

#[test]
fn raw_outputs_preserve_large_binary_and_multibyte_chunks_exactly() {
    let (dir, store) = store();
    begin(&store, "bytes");
    let bytes = [
        b"\xff\xfe".as_slice(),
        "a🦀日本語".as_bytes(),
        &vec![b'z'; 700_000],
    ]
    .concat();
    let output = store
        .retain_execution_output(scope("bytes"), "application/octet-stream", &bytes)
        .unwrap();
    let path = store
        .execution_root(1)
        .join(hex("bytes"))
        .join("outputs")
        .join(&output.output_id);
    assert_eq!(
        fs::metadata(path.join("data")).unwrap().len(),
        bytes.len() as u64
    );
    assert_eq!(fs::read(path.join("data")).unwrap(), bytes);
    let same = store
        .retain_execution_output(scope("bytes"), "application/octet-stream", b"second")
        .unwrap();
    assert_ne!(same.output_id, output.output_id);
    let cold = SessionStore::open_at(dir.path(), &dir.path().join("database")).unwrap();
    let mut reconstructed = Vec::new();
    let mut offset = 0;
    loop {
        let chunk = cold
            .execution_output(scope("bytes"), &output.output_id, offset, 256 * 1024)
            .unwrap();
        assert_eq!(chunk.offset, offset);
        assert_eq!(chunk.output, output);
        assert_eq!(chunk.next_offset, offset + chunk.bytes.len() as u64);
        reconstructed.extend_from_slice(&chunk.bytes);
        offset = chunk.next_offset;
        if chunk.complete {
            break;
        }
    }
    assert_eq!(reconstructed, bytes);
    let split = cold
        .execution_output(scope("bytes"), &output.output_id, 4, 2)
        .unwrap();
    assert_eq!(split.bytes, bytes[4..6]);
    assert!(std::str::from_utf8(&split.bytes).is_err());
    let end = cold
        .execution_output(scope("bytes"), &output.output_id, bytes.len() as u64, 1)
        .unwrap();
    assert!(end.complete && end.bytes.is_empty());
    assert!(matches!(
        cold.execution_output(scope("bytes"), &output.output_id, bytes.len() as u64 + 1, 1),
        Err(ExecutionError::Invalid(_))
    ));
    assert!(matches!(
        cold.execution_output(scope("bytes"), &output.output_id, 0, 0),
        Err(ExecutionError::Invalid(_))
    ));
    assert!(matches!(
        cold.execution_output(scope("bytes"), &output.output_id, 0, u64::MAX),
        Err(ExecutionError::Limit { .. })
    ));
}

#[test]
fn concurrent_event_quota_reserves_a_terminal_record() {
    let (_dir, store) = store();
    let limits = ExecutionLimits {
        execution_event_count: 5,
        session_event_count: 5,
        ..ExecutionLimits::default()
    };
    store.begin_execution(scope("events"), &limits).unwrap();
    let successes = std::thread::scope(|threads| {
        let mut writers = Vec::new();
        for _ in 0..12 {
            let store = store.clone();
            writers.push(
                threads.spawn(move || store.append_execution_event(scope("events"), &Value::Null)),
            );
        }
        writers
            .into_iter()
            .filter_map(|writer| match writer.join().unwrap() {
                Ok(sequence) => Some(sequence),
                Err(ExecutionError::Limit { .. }) => None,
                other => panic!("unexpected quota result: {other:?}"),
            })
            .collect::<Vec<_>>()
    });
    let mut sequences = successes;
    sequences.sort();
    assert_eq!(sequences, [1, 2, 3]);
    let finish = store
        .finish_execution(
            scope("events"),
            ExecutionStatus::Failed,
            Some(&json!({"error": "quota"})),
        )
        .unwrap();
    assert_eq!(finish.event_count, 5);
    assert!(matches!(
        store.begin_execution(scope("extra"), &limits),
        Err(ExecutionError::Limit {
            resource: "session_event_count",
            ..
        })
    ));
}

#[test]
fn artifact_budgets_serialize_concurrent_writes_and_reject_before_publish() {
    let (_dir, store) = store();
    let limits = ExecutionLimits {
        execution_artifact_bytes: 10,
        session_artifact_bytes: 15,
        execution_artifact_count: 8,
        session_artifact_count: 8,
        ..ExecutionLimits::default()
    };
    store.begin_execution(scope("outputs"), &limits).unwrap();
    let success = std::thread::scope(|threads| {
        let mut writers = Vec::new();
        for _ in 0..8 {
            let store = store.clone();
            writers.push(threads.spawn(move || {
                store.retain_execution_output(scope("outputs"), "text/plain", b"1234")
            }));
        }
        writers
            .into_iter()
            .filter_map(|writer| match writer.join().unwrap() {
                Ok(output) => Some(output),
                Err(ExecutionError::Limit {
                    actual: 12,
                    allowed: 10,
                    ..
                }) => None,
                other => panic!("unexpected artifact quota result: {other:?}"),
            })
            .count()
    });
    assert_eq!(success, 2);
    let info = store.execution_info(scope("outputs")).unwrap();
    assert_eq!((info.artifact_count, info.artifact_bytes), (2, 8));
    store.begin_execution(scope("other"), &limits).unwrap();
    assert!(matches!(
        store.retain_execution_output(scope("other"), "text/plain", b"12345678"),
        Err(ExecutionError::Limit {
            resource: "session_artifact_bytes",
            actual: 16,
            allowed: 15
        })
    ));
    assert_eq!(
        store.execution_info(scope("other")).unwrap().artifact_count,
        0
    );
    let outputs = store.execution_root(1).join(hex("other")).join("outputs");
    assert_eq!(fs::read_dir(outputs).unwrap().count(), 0);
}

#[test]
fn byte_audit_quota_and_frame_limits_leave_terminal_capacity() {
    let (_dir, store) = store();
    let limits = ExecutionLimits {
        execution_audit_bytes: 8192,
        session_audit_bytes: 8192,
        page_bytes: 4096,
        ..ExecutionLimits::default()
    };
    store
        .begin_execution(scope("audit-bytes"), &limits)
        .unwrap();
    let event = Value::String("x".repeat(3000));
    store
        .append_execution_event(scope("audit-bytes"), &event)
        .unwrap();
    let before = fs::read(log(&store, "audit-bytes")).unwrap();
    assert!(matches!(
        store.append_execution_event(scope("audit-bytes"), &event),
        Err(ExecutionError::Limit {
            resource: "execution_audit_bytes",
            ..
        })
    ));
    assert_eq!(fs::read(log(&store, "audit-bytes")).unwrap(), before);
    assert!(
        matches!(store.append_execution_event(scope("audit-bytes"), &Value::String("x".repeat(20_000))), Err(ExecutionError::Limit { resource: "event_frame_bytes", actual, allowed: 4096 }) if actual > 20_000)
    );
    assert_eq!(fs::read(log(&store, "audit-bytes")).unwrap(), before);
    assert!(matches!(
        store.finish_execution(
            scope("audit-bytes"),
            ExecutionStatus::Failed,
            Some(&Value::String("x".repeat(5000)))
        ),
        Err(ExecutionError::Limit { .. })
    ));
    let info = store
        .finish_execution(
            scope("audit-bytes"),
            ExecutionStatus::Failed,
            Some(&json!({"error": "audit budget"})),
        )
        .unwrap();
    assert!(info.audit_bytes <= limits.execution_audit_bytes);
}

#[test]
fn execution_and_artifact_count_limits_are_explicit() {
    let (_dir, store) = store();
    let limits = ExecutionLimits {
        execution_count: 1,
        execution_artifact_count: 1,
        session_artifact_count: 1,
        ..ExecutionLimits::default()
    };
    store.begin_execution(scope("one"), &limits).unwrap();
    assert!(matches!(
        store.begin_execution(scope("two"), &limits),
        Err(ExecutionError::Limit {
            resource: "execution_count",
            actual: 2,
            allowed: 1
        })
    ));
    store
        .retain_execution_output(scope("one"), "text/plain", b"")
        .unwrap();
    assert!(matches!(
        store.retain_execution_output(scope("one"), "text/plain", b""),
        Err(ExecutionError::Limit {
            resource: "execution_artifact_count",
            actual: 2,
            allowed: 1
        })
    ));
}

#[test]
fn partial_tail_checksum_and_huge_frame_errors_preserve_evidence() {
    for damage in 0..4 {
        let (dir, store) = store();
        begin(&store, "damaged");
        store
            .append_execution_event(scope("damaged"), &json!({"event": true}))
            .unwrap();
        let path = log(&store, "damaged");
        let mut bytes = fs::read(&path).unwrap();
        match damage {
            0 => bytes.extend_from_slice(&[1, 2, 3]),
            1 => {
                bytes.pop();
            }
            2 => {
                let last = bytes.len() - 1;
                bytes[last] ^= 1;
            }
            3 => bytes[..8].copy_from_slice(&u64::MAX.to_le_bytes()),
            _ => unreachable!(),
        }
        fs::write(&path, &bytes).unwrap();
        let cold = SessionStore::open_at(dir.path(), &dir.path().join("database")).unwrap();
        assert!(matches!(
            cold.execution_info(scope("damaged")),
            Err(ExecutionError::Corrupt(_))
        ));
        assert!(matches!(
            cold.execution_events(scope("damaged"), 0, 10, 4096),
            Err(ExecutionError::Corrupt(_))
        ));
        assert!(matches!(
            cold.append_execution_event(scope("damaged"), &Value::Null),
            Err(ExecutionError::Corrupt(_))
        ));
        assert!(matches!(
            cold.mark_execution_interrupted(scope("damaged"), None),
            Err(ExecutionError::Corrupt(_))
        ));
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
}

#[test]
fn output_metadata_and_content_corruption_are_bounded_errors() {
    for damage in 0..3 {
        let (_dir, store) = store();
        begin(&store, "output-damage");
        let output = store
            .retain_execution_output(scope("output-damage"), "application/json", b"{\"a\":1}")
            .unwrap();
        let directory = store
            .execution_root(1)
            .join(hex("output-damage"))
            .join("outputs")
            .join(&output.output_id);
        match damage {
            0 => fs::write(directory.join("data"), b"{\"a\":2}").unwrap(),
            1 => fs::write(
                directory.join("metadata.json"),
                vec![b' '; METADATA_LIMIT as usize + 1],
            )
            .unwrap(),
            2 => {
                let mut metadata: OutputMetadata =
                    read_metadata(&directory.join("metadata.json")).unwrap();
                metadata.output.total_bytes = u64::MAX;
                atomic_json(&directory.join("metadata.json"), &metadata).unwrap();
            }
            _ => unreachable!(),
        }
        assert!(matches!(
            store.execution_output(scope("output-damage"), &output.output_id, 0, 10),
            Err(ExecutionError::Corrupt(_))
        ));
    }
}

#[test]
fn interrupted_is_an_explicit_terminal_transition_and_reads_keep_running() {
    let (dir, store) = store();
    begin(&store, "interrupted");
    let cold = SessionStore::open_at(dir.path(), &dir.path().join("database")).unwrap();
    assert_eq!(
        cold.execution_info(scope("interrupted")).unwrap().status,
        ExecutionStatus::Running
    );
    assert_eq!(
        cold.execution_events(scope("interrupted"), 0, 10, 4096)
            .unwrap()
            .execution
            .status,
        ExecutionStatus::Running
    );
    let info = cold
        .mark_execution_interrupted(
            scope("interrupted"),
            Some(&json!({"reason": "host confirmed process exit"})),
        )
        .unwrap();
    assert_eq!(info.status, ExecutionStatus::Interrupted);
    assert!(matches!(
        store.append_execution_event(scope("interrupted"), &Value::Null),
        Err(ExecutionError::Terminal(ExecutionStatus::Interrupted))
    ));
}

#[test]
fn limits_are_validated_frozen_and_metadata_reads_are_capped() {
    let (_dir, store) = store();
    let defaults = ExecutionLimits::default();
    for limits in [
        ExecutionLimits {
            page_bytes: 0,
            ..defaults.clone()
        },
        ExecutionLimits {
            page_bytes: u64::MAX,
            ..defaults.clone()
        },
        ExecutionLimits {
            execution_event_count: 1,
            ..defaults.clone()
        },
        ExecutionLimits {
            session_audit_bytes: 1,
            ..defaults.clone()
        },
        ExecutionLimits {
            execution_artifact_bytes: 0,
            ..defaults.clone()
        },
        ExecutionLimits {
            execution_artifact_count: 131,
            ..defaults.clone()
        },
        ExecutionLimits {
            execution_count: u64::MAX,
            ..defaults.clone()
        },
    ] {
        assert!(matches!(
            store.begin_execution(scope("bad"), &limits),
            Err(ExecutionError::Invalid(_))
        ));
    }
    assert!(!store.execution_root(1).exists());
    begin(&store, "good");
    let changed = ExecutionLimits {
        execution_count: 32,
        ..defaults
    };
    assert!(matches!(
        store.begin_execution(scope("new"), &changed),
        Err(ExecutionError::LimitsMismatch)
    ));
    let config = store.execution_root(1).join("config.json");
    let file = OpenOptions::new().write(true).open(config).unwrap();
    file.set_len(METADATA_LIMIT + 1).unwrap();
    assert!(matches!(
        store.execution_info(scope("good")),
        Err(ExecutionError::Corrupt(_))
    ));
}

#[test]
fn legacy_default_artifact_limits_expand_without_losing_audit_data() {
    let (_dir, store) = store();
    let legacy = ExecutionLimits {
        execution_count: 64,
        execution_artifact_count: 32,
        session_artifact_count: 128,
        ..ExecutionLimits::default()
    };
    store.begin_execution(scope("legacy"), &legacy).unwrap();
    let output = store
        .retain_execution_output(scope("legacy"), "text/plain", b"retained")
        .unwrap();
    store
        .finish_execution(scope("legacy"), ExecutionStatus::Completed, None)
        .unwrap();

    let expanded = ExecutionLimits::default();
    store.begin_execution(scope("next"), &expanded).unwrap();
    assert_eq!(
        store
            .execution_output(scope("legacy"), &output.output_id, 0, 64)
            .unwrap()
            .bytes,
        b"retained"
    );

    let custom = ExecutionLimits {
        execution_artifact_count: 16,
        session_artifact_count: 64,
        ..legacy
    };
    let other_session_scope = ExecutionScope {
        session_id: 2,
        ..scope("custom")
    };
    store.begin_execution(other_session_scope, &custom).unwrap();
    assert!(matches!(
        store.begin_execution(
            ExecutionScope {
                session_id: 2,
                ..scope("custom-next")
            },
            &expanded
        ),
        Err(ExecutionError::LimitsMismatch)
    ));
}

#[test]
fn unreadable_json_is_rejected_before_append() {
    let (_dir, store) = store();
    begin(&store, "deep-json");
    let before = fs::read(log(&store, "deep-json")).unwrap();
    let mut event = Value::Null;
    for _ in 0..140 {
        event = Value::Array(vec![event]);
    }
    assert!(matches!(
        store.append_execution_event(scope("deep-json"), &event),
        Err(ExecutionError::Invalid(_))
    ));
    assert!(matches!(
        store.finish_execution(scope("deep-json"), ExecutionStatus::Failed, Some(&event)),
        Err(ExecutionError::Invalid(_))
    ));
    assert_eq!(fs::read(log(&store, "deep-json")).unwrap(), before);
    assert_eq!(
        store
            .execution_info(scope("deep-json"))
            .unwrap()
            .next_sequence,
        1
    );
    store
        .finish_execution(scope("deep-json"), ExecutionStatus::Failed, None)
        .unwrap();
}

#[test]
fn io_failures_and_nonclobber_publication_return_errors() {
    let (_dir, store) = store();
    begin(&store, "io");
    let path = log(&store, "io");
    let before = fs::read(&path).unwrap();
    let mut read_only = File::open(&path).unwrap();
    assert!(write_and_sync(&mut read_only, b"uncommitted").is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
    assert!(matches!(
        create_bytes(&path, b"replacement"),
        Err(ExecutionError::Io(_))
    ));
    assert_eq!(fs::read(&path).unwrap(), before);
    assert!(matches!(
        create_bytes(
            &store.execution_root(1).join("missing-parent/data"),
            b"bytes"
        ),
        Err(ExecutionError::Io(_))
    ));
    assert!(!store.execution_root(1).join("missing-parent").exists());
    assert_eq!(store.execution_info(scope("io")).unwrap().event_count, 1);
    #[cfg(unix)]
    {
        let mut no_sync = OpenOptions::new().write(true).open("/dev/null").unwrap();
        no_sync.write_all(b"complete write").unwrap();
        let expected = no_sync.sync_all().unwrap_err();
        let actual = write_and_sync(&mut no_sync, b"complete write").unwrap_err();
        assert_eq!(actual.raw_os_error(), expected.raw_os_error());
    }
}

#[test]
fn pages_are_contiguous_and_too_small_pages_report_required_bytes() {
    let (_dir, store) = store();
    begin(&store, "page");
    store
        .append_execution_event(scope("page"), &Value::String("x".repeat(3000)))
        .unwrap();
    store
        .append_execution_event(scope("page"), &Value::Null)
        .unwrap();
    let first = store.execution_events(scope("page"), 0, 100, 1024).unwrap();
    assert_eq!(first.events.len(), 1);
    assert_eq!(first.next_sequence, 1);
    assert!(
        matches!(store.execution_events(scope("page"), 1, 100, 1024), Err(ExecutionError::Limit { resource: "page_bytes", actual, allowed: 1024 }) if actual > 3000)
    );
    let second = store.execution_events(scope("page"), 1, 100, 4096).unwrap();
    assert_eq!(
        second.events.iter().map(|e| e.sequence).collect::<Vec<_>>(),
        [1, 2]
    );
    assert!(second.complete);
    assert!(matches!(
        store.execution_events(scope("page"), 0, 0, 4096),
        Err(ExecutionError::Invalid(_))
    ));
}

#[cfg(unix)]
#[test]
fn symlinks_and_hardlinks_cannot_cross_physical_boundaries() {
    use std::os::unix::fs::symlink;
    for layer in [
        "state",
        "root",
        "execution",
        "audit",
        "output",
        "metadata",
        "data",
        "hardlink",
    ] {
        let (dir, store) = store();
        begin(&store, "links");
        let output = store
            .retain_execution_output(scope("links"), "text/plain", b"private")
            .unwrap();
        let root = store.execution_root(1);
        let execution = root.join(hex("links"));
        let output_dir = execution.join("outputs").join(&output.output_id);
        let target = match layer {
            "state" => root.parent().unwrap().to_path_buf(),
            "root" => root.clone(),
            "execution" => execution.clone(),
            "audit" | "hardlink" => execution.join("audit.bin"),
            "output" => output_dir.clone(),
            "metadata" => output_dir.join("metadata.json"),
            "data" => output_dir.join("data"),
            _ => unreachable!(),
        };
        let saved = dir.path().join("saved");
        fs::rename(&target, &saved).unwrap();
        if layer == "hardlink" {
            fs::hard_link(&saved, &target).unwrap();
        } else {
            symlink(&saved, &target).unwrap();
        }
        let before = if saved.is_file() {
            Some(fs::read(&saved).unwrap())
        } else {
            None
        };
        assert!(
            store.execution_info(scope("links")).is_err(),
            "layer: {layer}"
        );
        assert!(
            store
                .append_execution_event(scope("links"), &Value::Null)
                .is_err(),
            "layer: {layer}"
        );
        assert!(
            store
                .execution_output(scope("links"), &output.output_id, 0, 1)
                .is_err(),
            "layer: {layer}"
        );
        if let Some(before) = before {
            assert_eq!(fs::read(saved).unwrap(), before);
        }
    }
}

#[test]
fn pending_crash_evidence_is_never_deleted_or_silently_ignored() {
    let (_dir, store) = store();
    begin(&store, "pending");
    let pending = store.execution_root(1).join(".pending-crashed");
    fs::create_dir(&pending).unwrap();
    fs::write(pending.join("partial"), b"evidence").unwrap();
    assert!(matches!(
        store.execution_info(scope("pending")),
        Err(ExecutionError::Corrupt(_))
    ));
    assert_eq!(fs::read(pending.join("partial")).unwrap(), b"evidence");
}

#[test]
fn windows_volume_policy_requires_verified_local_ntfs() {
    let ntfs: Vec<u16> = "NTFS\0".encode_utf16().collect();
    for kind in [2, 3] {
        windows_storage::validate_volume(kind, &ntfs).unwrap();
    }
    for kind in [0, 1, 4, 5, 6, 7, u32::MAX] {
        assert_eq!(
            windows_storage::validate_volume(kind, &ntfs)
                .unwrap_err()
                .kind(),
            io::ErrorKind::Unsupported
        );
    }
    for name in ["ReFS\0", "FAT32\0", "exFAT\0", "\0", "NTFS", "NTFS-extra\0"] {
        let name: Vec<u16> = name.encode_utf16().collect();
        assert_eq!(
            windows_storage::validate_volume(3, &name)
                .unwrap_err()
                .kind(),
            io::ErrorKind::Unsupported
        );
    }
    assert!(windows_storage::validate_volume(3, &[0xd800, 0]).is_err());
    windows_storage::validate_volume(3, &"ntfs\0".encode_utf16().collect::<Vec<_>>()).unwrap();
}

#[test]
fn windows_volume_identity_requires_a_handle_resolved_guid_path() {
    let guid = r"\\?\Volume{01234567-89ab-cdef-0123-456789abcdef}\";
    let path: Vec<u16> = format!("{guid}storage\\session.state")
        .encode_utf16()
        .collect();
    let expected: Vec<u16> = format!("{guid}\0").encode_utf16().collect();
    assert_eq!(windows_storage::volume_root(&path).unwrap(), expected);
    for path in [
        r"C:\storage",
        r"\\server\share\storage",
        r"\\?\UNC\server\share\storage",
        r"\\?\Volume{not-a-guid}\storage",
        r"\\?\Volume{01234567-89ab-cdef-0123-456789abcdeg}\storage",
    ] {
        let path: Vec<u16> = path.encode_utf16().collect();
        assert_eq!(
            windows_storage::volume_root(&path).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
    }
    for length in 0..guid.len() {
        assert!(windows_storage::volume_root(&path[..length]).is_err());
    }
}

#[cfg(windows)]
#[test]
fn windows_preflight_flushes_real_local_ntfs_and_preserves_os_errors() {
    let (dir, store) = store();
    windows_storage::preflight(&store.directory()).unwrap();
    begin(&store, "windows-durable");
    store
        .append_execution_event(scope("windows-durable"), &Value::Null)
        .unwrap();
    store
        .retain_execution_output(
            scope("windows-durable"),
            "application/octet-stream",
            b"\xff",
        )
        .unwrap();
    store
        .mark_execution_interrupted(scope("windows-durable"), None)
        .unwrap();
    let cold = SessionStore::open_at(dir.path(), &dir.path().join("database")).unwrap();
    assert_eq!(
        cold.execution_info(scope("windows-durable"))
            .unwrap()
            .status,
        ExecutionStatus::Interrupted
    );
    assert_eq!(
        windows_storage::check_handle(std::ptr::null_mut())
            .unwrap_err()
            .raw_os_error(),
        Some(6)
    );
    let missing = dir.path().join("missing");
    let expected = windows_storage::open_directory(&missing).unwrap_err();
    assert!(expected.raw_os_error().is_some());
    assert_eq!(
        windows_storage::preflight(&missing)
            .unwrap_err()
            .raw_os_error(),
        expected.raw_os_error()
    );
    match sync_directory(&missing).unwrap_err() {
        ExecutionError::Io(error) => assert_eq!(error.raw_os_error(), expected.raw_os_error()),
        other => panic!("unexpected sync error: {other}"),
    }
}

#[test]
fn default_session_crosses_previous_64_program_ceiling() {
    let (_dir, store) = store();
    let limits = ExecutionLimits::default();
    for i in 0..65 {
        let id = format!("run-{i}");
        store.begin_execution(scope(&id), &limits).unwrap();
        store
            .finish_execution(scope(&id), ExecutionStatus::Completed, None)
            .unwrap();
    }
    let capacity = store
        .execution_capacity(scope("x").session_id, &limits)
        .unwrap();
    assert_eq!(capacity.executions, limits.execution_count - 65);
    assert_eq!(capacity.events, limits.session_event_count - 130);
}
