//! The journal describes the original action. Keep the newest picture and
//! coordinate binding together only in the live turn's model-facing copy.
use super::*;
use husk_device::output::hash;
use husk_llm::{types::ImageRef, ChatMessage, Role};
use std::collections::VecDeque;
use transfer::chain;

#[derive(Debug)]
struct Latest {
    claim: u64,
    app: String,
    grant: InputGrant,
    receipt: String,
    image: Option<ImageRef>,
    received: tokio::time::Instant,
}

#[derive(Debug)]
struct Replacement {
    claim: u64,
    call: String,
    original: String,
    current: String,
    // A retry may start from the journal or a previously projected copy.
    // Keep only the recent receipt digests, never old PNG buffers.
    prior: VecDeque<String>,
    image: ImageRef,
    description: String,
    shown: bool,
}

/// Last selected view of a receipt. Kept within the live session, independent
/// of the single-turn grant. No PNG data or mutable journal references.
#[derive(Clone, Debug)]
pub(super) struct Preview {
    call: String,
    original: String,
    description: String,
    image: ImageRef,
}

#[derive(Default, Debug)]
pub(super) struct Projection {
    current: Option<Latest>,
    replacements: VecDeque<Replacement>,
}

impl Projection {
    pub(super) fn before_call(&mut self, name: &str, args: &Value) {
        // A read-only app list has no window and issues no new binding.
        // Never carry a pending response across a new target or input.
        if name == "ui_snapshot" && args.get("app").is_none() {
            return;
        }
        self.current = None;
    }

    pub(super) fn matches(&self, args: &Value) -> bool {
        self.current.as_ref().is_some_and(|last| {
            args["origin"] == last.claim && args["app"] == last.app && last.grant.valid()
        })
    }

    pub(super) fn record(&mut self, pending: &Pending, out: &ToolResult) {
        if pending.request["name"] == WINDOW_UPDATE {
            return;
        }
        let Some(grant) = pending.input.as_ref().filter(|g| g.automatic) else {
            return;
        };
        let Some(app) = pending.request["args"]["app"].as_str() else {
            return;
        };
        if out.images.is_empty()
            && !chain::status(&out.content).is_some_and(|status| {
                status["content_pending"] == true
                    || status["snapshot_id"]
                        .as_u64()
                        .is_some_and(|id| id > 0 && pending.request["args"]["snapshot_id"] != id)
            })
        {
            return;
        }
        self.current = Some(Latest {
            claim: pending.request["request"].as_u64().unwrap(),
            app: app.to_owned(),
            grant: grant.clone(),
            receipt: hash(out.content.as_bytes()),
            image: out.images.first().cloned(),
            received: tokio::time::Instant::now(),
        });
    }

    pub(super) fn apply(&self, rows: &mut [ChatMessage]) {
        if self.replacements.is_empty() {
            return;
        }
        let mut applied = [false; agent_kernel::compaction::PRUNE_TOOL_IMAGES_AT];
        // Reused tool-call IDs are possible after routing retries. Match the
        // receipt as well, and apply each replacement at most once.
        for row in rows.iter_mut().rev().filter(|r| r.role == Role::Tool) {
            let (Some(call), Some(text)) = (&row.tool_call_id, row.content.as_mut()) else {
                continue;
            };
            let digest = std::cell::OnceCell::new();
            let Some((index, prior)) = self.replacements.iter().enumerate().rev().find(|(i, p)| {
                if applied[*i] || p.call != *call {
                    return false;
                }
                let key = digest.get_or_init(|| hash(text.as_bytes()));
                *key == p.original || *key == p.current || p.prior.contains(key)
            }) else {
                continue;
            };
            applied[index] = true;
            if chain::replace_observation(text, &prior.description) {
                row.images = vec![prior.image.clone()];
            }
        }
    }

    fn request(&self, rows: &[ChatMessage]) -> Option<(usize, Value, InputGrant)> {
        let last = self.current.as_ref().filter(|l| l.grant.valid())?;
        let index = rows.iter().rposition(|r| {
            r.role == Role::Tool
                && r.tool_call_id.is_some()
                && r.is_error != Some(true)
                && r.images.first() == last.image.as_ref()
                && r.content
                    .as_deref()
                    .is_some_and(|s| hash(s.as_bytes()) == last.receipt)
        })?;
        // Keep a still-loading result eligible across assistant tool
        // groups until its first usable view. A new user message always
        // ends this scope, as does any superseding desktop operation.
        let pending = last.image.is_none()
            && rows[index]
                .content
                .as_deref()
                .and_then(chain::status)
                .is_some_and(|status| status["content_pending"] == true);
        if rows[index + 1..]
            .iter()
            .any(|r| r.role == Role::User || (!pending && r.role == Role::Assistant))
        {
            return None;
        }
        let args = json!({"origin":last.claim, "app":last.app, "replace":last.image.is_some()});
        Some((index, args, last.grant.clone()))
    }

    fn replace(&mut self, args: &Value, row: &mut ChatMessage, out: ToolResult) -> bool {
        if !self.matches(args) {
            return false;
        }
        let Some(image) = out.images.into_iter().next() else {
            return false;
        };
        let Some(text) = row.content.as_mut() else {
            return false;
        };
        let Some(call) = row.tool_call_id.clone() else {
            return false;
        };
        let last = self.current.as_mut().unwrap();
        if last.receipt != hash(text.as_bytes()) || !chain::replace_observation(text, &out.content)
        {
            return false;
        }
        let (original, mut prior) = if let Some(i) = self
            .replacements
            .iter()
            .position(|r| r.claim == last.claim && r.call == call)
        {
            let previous = self.replacements.remove(i).unwrap();
            (previous.original, previous.prior)
        } else {
            (last.receipt.clone(), VecDeque::new())
        };
        if original != last.receipt {
            prior.push_back(last.receipt.clone());
            if prior.len() > agent_kernel::compaction::PRUNE_TOOL_IMAGES_AT {
                prior.pop_front();
            }
        }
        row.images = vec![image.clone()];
        last.receipt = hash(text.as_bytes());
        last.image = Some(image.clone());
        self.replacements.push_back(Replacement {
            claim: last.claim,
            call,
            original,
            current: last.receipt.clone(),
            prior,
            image,
            description: out.content,
            shown: false,
        });
        if self.replacements.len() > agent_kernel::compaction::PRUNE_TOOL_IMAGES_AT {
            self.replacements.pop_front();
        }
        true
    }
}

impl Slot {
    /// Called only after fitting the selected root request. A rejected
    /// candidate or a pruned delta must never advertise a new preview.
    pub(crate) fn publish_previews(
        &self,
        rows: &[ChatMessage],
        ui: &agent_kernel::channels::UiSink,
    ) {
        let Some(link) = self.get("screenshot") else {
            return;
        };
        let mut projection = link.projection.lock().unwrap();
        for update in projection.replacements.iter_mut().filter(|u| !u.shown) {
            let Some(index) = rows.iter().rposition(|row| {
                row.role == Role::Tool
                    && row.tool_call_id.as_ref() == Some(&update.call)
                    && row.images.as_slice() == std::slice::from_ref(&update.image)
            }) else {
                continue;
            };
            let Some(call) = rows[..index]
                .iter()
                .rev()
                .find(|r| r.role != Role::Tool)
                .and_then(|r| r.tool_calls.as_ref())
                .and_then(|calls| {
                    calls.iter().find(|c| {
                        c.id == update.call && matches!(c.name.as_str(), "screenshot" | "computer")
                    })
                })
            else {
                continue;
            };
            let mut previews = self.1.previews.lock().unwrap();
            previews.retain(|p| p.call != update.call || p.original != update.original);
            previews.push_back(Preview {
                call: update.call.clone(),
                original: update.original.clone(),
                description: update.description.clone(),
                image: update.image.clone(),
            });
            if previews.len() > agent_kernel::compaction::PRUNE_TOOL_IMAGES_AT {
                previews.pop_front();
            }
            drop(previews);
            update.shown = true;
            let _ = ui.send(agent_ipc::UiEvent::Custom {
                kind: "tool.images".into(),
                payload: json!({"call_id": call.id, "name": call.name,
                    "images": rows[index].images, "device_receipt":rows[index].content}),
            });
        }
    }

    /// Update display-only copies on reattach. Never use a reused call ID
    /// without checking the digest of the original device receipt.
    pub(crate) fn display_previews(&self, rows: &mut [Value]) {
        let previews = self.1.previews.lock().unwrap().clone();
        for preview in previews.iter().rev() {
            let Some(row) = rows.iter_mut().rev().find(|row| {
                row["tool_call_id"] == preview.call
                    && row["content"]
                        .as_str()
                        .is_some_and(|text| hash(text.as_bytes()) == preview.original)
            }) else {
                continue;
            };
            let mut text = row["content"].as_str().unwrap().to_owned();
            if chain::replace_observation(&mut text, &preview.description) {
                row["images"] = json!([preview.image]);
                row["content"] = text.into();
            }
        }
    }

    /// The only refresh point is the root model's next request. The native
    /// window may report no update. It never receives an input action here.
    pub(crate) async fn refresh_observations(&self, rows: &mut [ChatMessage]) -> bool {
        let Some(link) = self.get("screenshot") else {
            return false;
        };
        let request = link.projection.lock().unwrap().request(rows);
        let Some((index, mut args, input)) = request else {
            return false;
        };
        let repair = self.needs_request_keyframe(rows)
            || (args["replace"] == false && self.missing_update_base(rows));
        args["repair"] = json!(repair);
        let started = tokio::time::Instant::now();
        let result = link.call(WINDOW_UPDATE, args.clone(), Some(input)).await;
        let updated = {
            let mut projection = link.projection.lock().unwrap();
            let age = projection
                .current
                .as_ref()
                .map(|l| l.received.elapsed().as_millis());
            let failed = result.is_err();
            let updated = !link.is_closed()
                && result.is_ok_and(|out| projection.replace(&args, &mut rows[index], out));
            tracing::debug!(target: "husk::timing", ?age, repair, updated, failed,
                elapsed_ms=started.elapsed().as_millis(), "window projection before model request");
            updated
        };
        if updated {
            self.project_observations(rows);
        }
        updated
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_kernel::permissions::{PermissionGate, PermissionMode};
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use std::sync::RwLock;

    fn gate() -> Arc<RwLock<PermissionGate>> {
        Arc::new(RwLock::new(PermissionGate::from_mode_str(
            "bypassPermissions",
        )))
    }

    impl Slot {
        pub(crate) async fn test_pending_action(
            &self,
            root: &std::path::Path,
        ) -> (Arc<Link>, Vec<ChatMessage>) {
            clean_observations(root).unwrap();
            self.locate_images(root);
            let link = self.prepare("/computer inspect").unwrap();
            self.bind(link.clone());
            link.start();
            let args = json!({"app":"Reader","action":"left_click","snapshot_id":13});
            let grant = InputGrant::new(gate(), &args).unwrap();
            let mut call = ChatMessage::assistant("");
            call.tool_calls = Some(vec![husk_llm::ToolCall {
                id: "click".into(),
                name: "computer".into(),
                arguments: args.to_string(),
            }]);
            let status = "Computer action: effect=unverified\nClick\n\n{\"content_pending\":true}";
            let (result, _) = tokio::join!(link.call("computer", args, Some(grant)), async {
                let id = link.wait_for_request().await.unwrap()["request"]
                    .as_u64()
                    .unwrap();
                assert_eq!(link.poll(Some(id)).unwrap()["name"], "computer");
                link.reply(id, Ok(status.into())).unwrap();
            });
            (
                link,
                vec![
                    ChatMessage::system("host"),
                    ChatMessage::user("inspect"),
                    call,
                    ChatMessage::tool_result("click", result.unwrap().content),
                ],
            )
        }
    }

    #[test]
    fn only_pending_content_or_a_renewed_id_allows_an_imageless_refresh() {
        let args = json!({"app":"Reader","action":"left_click","snapshot_id":13});
        let pending = Pending {
            input: Some(InputGrant::new(gate(), &args).unwrap()),
            request: json!({"request":1,"name":"computer","args":args}),
            claimed: true,
            last_seen: tokio::time::Instant::now(),
            reply: oneshot::channel().0,
            buffer: None,
        };
        for (observation, expected) in [
            ("Observation failed: snapshot_id=13 consumed.", false),
            (r#"{"content_pending":false,"snapshot_id":0}"#, false),
            (r#"{"snapshot_id":13}"#, false),
            (r#"{"snapshot_id":"14"}"#, false),
            (r#"{"snapshot_id":14}"#, true),
            (r#"{"content_pending":true}"#, true),
        ] {
            let batch = json!({
                "steps":[{"error":"content_pending"}], "effect":"unverified",
                "next":"snapshot_id=13 consumed", "observation":observation
            });
            for text in [
                format!("Computer action: effect=unverified\nClick\n\n{observation}"),
                batch.to_string(),
            ] {
                let mut projection = Projection::default();
                projection.record(&pending, &ToolResult::text(text));
                assert_eq!(projection.current.is_some(), expected, "{observation}");
            }
        }
    }

    #[tokio::test]
    async fn request_repairs_an_orphan_once_and_replays_only_the_projection() {
        let root = tempfile::tempdir().unwrap();
        let slot = Slot::default();
        let original = slot.test_observation_chain(root.path());
        let mut request = original[6..].to_vec();
        let link = slot.prepare("/computer read").unwrap();
        slot.bind(link.clone());
        link.start();
        let grant = InputGrant::for_capture(gate(), &json!({"app":"Reader"})).unwrap();
        let row = request.last().unwrap();
        link.projection.lock().unwrap().current = Some(Latest {
            claim: 31,
            app: "Reader".into(),
            grant,
            receipt: hash(row.content.as_ref().unwrap().as_bytes()),
            image: Some(row.images[0].clone()),
            received: tokio::time::Instant::now(),
        });
        let full = "[device screenshot]\nwindow_id=\"89\". window of \"Reader\", image: 2x2. Use app=\"Reader\" and snapshot_id=4 with computer at window pixel coordinates.";
        let bytes = std::fs::read(&original[3].images[0].path).unwrap();
        let (updated, _) = tokio::join!(slot.refresh_observations(&mut request), async {
            tokio::task::yield_now().await;
            let id = link.poll(None).unwrap()["request"].as_u64().unwrap();
            let claim = link.poll(Some(id)).unwrap();
            assert_eq!(claim["name"], WINDOW_UPDATE);
            assert_eq!(
                claim["args"],
                json!({"app":"Reader","origin":31,"repair":true,"replace":true})
            );
            link.chunk(id, 0, &STANDARD.encode(&bytes)).unwrap();
            link.complete(id, Ok(full.into()), Some(&hash(&bytes)), 0, false)
                .unwrap();
        });
        assert!(updated);
        slot.remove_orphan_deltas(&mut request);
        assert_eq!(request[1].images.len(), 1);
        let receipt: Value = serde_json::from_str(request[1].content.as_ref().unwrap()).unwrap();
        assert_eq!(receipt["effect"], "unverified");
        assert_eq!(receipt["observation"], full);
        let mut next = original.clone();
        slot.project_observations(&mut next);
        assert_eq!(next[7], request[1]);
        assert_ne!(original[7].images, next[7].images);
        assert!(original[7]
            .content
            .as_ref()
            .unwrap()
            .contains("snapshot_id=3"));
        let (events, mut rx) = agent_kernel::channels::UiSink::channel();
        slot.publish_previews(&original, &events);
        assert!(rx.try_recv().is_none());
        slot.publish_previews(&next, &events);
        slot.publish_previews(&next, &events);
        let Some(agent_ipc::UiEvent::Custom { kind, payload }) = rx.try_recv() else {
            panic!("missing updated preview")
        };
        assert_eq!(kind, "tool.images");
        assert_eq!(payload["device_receipt"], json!(next[7].content));
        assert_eq!(payload["images"], json!(next[7].images));
        assert!(rx.try_recv().is_none());
        next.push(ChatMessage::user("unrelated"));
        assert!(!slot.refresh_observations(&mut next).await);
        slot.revoke();
        let mut replay = original.clone();
        slot.project_observations(&mut replay);
        assert_eq!(replay, original);
        // The live actor retains preview metadata after the grant ends.
        let mut display = json!(original);
        slot.display_previews(display.as_array_mut().unwrap());
        assert_eq!(display[7]["images"], json!(next[7].images));
        assert_eq!(display[7]["content"], json!(next[7].content));
        let mut mismatch = json!(original);
        mismatch[7]["content"] = json!("different receipt");
        slot.display_previews(mismatch.as_array_mut().unwrap());
        assert_eq!(mismatch[7]["images"], json!(original[7].images));
    }

    #[tokio::test(start_paused = true)]
    async fn pending_update_is_read_only_bounded_and_revocable() {
        for delay in [5, 15, 30] {
            let gate = gate();
            let slot = Slot::default();
            let link = slot.prepare("/computer read").unwrap();
            slot.bind(link.clone());
            link.start();
            let args = json!({"app":"Reader", "action":"left_click", "snapshot_id":13});
            let grant = InputGrant::new(gate.clone(), &args).unwrap();
            let status = "Computer action: effect=unverified\nClick\n\n{\"content_pending\":true}";
            let (result, _) = tokio::join!(link.call("computer", args, Some(grant)), async {
                tokio::task::yield_now().await;
                let id = link.poll(None).unwrap()["request"].as_u64().unwrap();
                assert_eq!(link.poll(Some(id)).unwrap()["name"], "computer");
                link.reply(id, Ok(status.into())).unwrap();
            });
            let mut wire = vec![ChatMessage::tool_result("click", result.unwrap().content)];
            tokio::time::advance(std::time::Duration::from_secs(delay)).await;
            let (updated, _) = tokio::join!(slot.refresh_observations(&mut wire), async {
                tokio::task::yield_now().await;
                let id = link.poll(None).unwrap()["request"].as_u64().unwrap();
                if delay == 30 {
                    return;
                } // a lost client never stalls inference
                let claim = link.poll(Some(id)).unwrap();
                assert_eq!(claim["name"], WINDOW_UPDATE);
                assert_eq!(claim["args"]["replace"], false);
                assert!(claim["args"].get("action").is_none());
                if delay == 15 {
                    gate.write().unwrap().set_mode(PermissionMode::Default);
                    assert!(link.poll(None).is_err());
                    assert!(link.reply(id, Ok("late".into())).is_err());
                } else {
                    link.reply(id, Ok(String::new())).unwrap();
                }
            });
            assert!(!updated);
            assert!(wire[0].images.is_empty());
            assert_eq!(wire[0].content.as_deref(), Some(status));
            assert!(link.pending.lock().unwrap().is_none());
        }
    }
    #[tokio::test(start_paused = true)]
    async fn a_late_read_does_not_end_the_input_lease() {
        let slot = Slot::default();
        let link = slot.prepare("/computer read").unwrap();
        slot.bind(link.clone());
        link.start();
        let args = json!({"app":"Reader","action":"left_click","snapshot_id":13});
        let grant = InputGrant::new(gate(), &args).unwrap();
        let status = "Computer action: effect=unverified\nClick\n\n{\"content_pending\":true}";
        let (result, _) = tokio::join!(link.call("computer", args, Some(grant)), async {
            tokio::task::yield_now().await;
            let id = link.poll(None).unwrap()["request"].as_u64().unwrap();
            link.poll(Some(id)).unwrap();
            link.reply(id, Ok(status.into())).unwrap();
        });
        let mut rows = vec![ChatMessage::tool_result("click", result.unwrap().content)];
        let (updated, _) = tokio::join!(slot.refresh_observations(&mut rows), async {
            tokio::task::yield_now().await;
            let id = link.poll(None).unwrap()["request"].as_u64().unwrap();
            assert_eq!(link.poll(Some(id)).unwrap()["name"], WINDOW_UPDATE);
            for _ in 0..30 {
                tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                let _ = link.poll(None);
            }
            assert!(link.reply(id, Ok(String::new())).is_err());
        });
        assert!(!updated);
        assert!(
            slot.get("computer").is_some(),
            "read-only refresh cut off computer despite client polls"
        );
        rows.push(ChatMessage::assistant("Review the result"));
        assert!(link.projection.lock().unwrap().request(&rows).is_some());
        rows.push(ChatMessage::user("New task"));
        assert!(link.projection.lock().unwrap().request(&rows).is_none());
        let args = json!({"app":"Reader","action":"key","text":"cmd+f","snapshot_id":14});
        let grant = InputGrant::new(gate(), &args).unwrap();
        let (result, _) = tokio::join!(link.call("computer", args, Some(grant)), async {
            tokio::task::yield_now().await;
            let id = link.poll(None).unwrap()["request"].as_u64().unwrap();
            assert_eq!(link.poll(Some(id)).unwrap()["name"], "computer");
            link.reply(id, Ok("done".into())).unwrap();
        });
        assert_eq!(result.unwrap().content, "done");
    }

    #[tokio::test(start_paused = true)]
    async fn late_transfer_is_discarded_even_after_more_read_timeouts_or_client_cancellation() {
        for abandon in [true, false] {
            let root = tempfile::tempdir().unwrap();
            let slot = Arc::new(Slot::default());
            let (link, rows) = slot.test_pending_action(root.path()).await;
            let lease = Lease::new(link.clone());
            let mut buf = std::io::Cursor::new(Vec::new());
            image::DynamicImage::new_rgb8(2, 2)
                .write_to(&mut buf, image::ImageFormat::Png)
                .unwrap();
            let png = buf.into_inner();
            let digest = hash(&png);
            let start_read = || {
                let slot = slot.clone();
                let mut view = rows.clone();
                tokio::spawn(async move { slot.refresh_observations(&mut view).await })
            };
            let refresh = start_read();
            tokio::task::yield_now().await;
            let id = lease.poll(None).unwrap()["request"].as_u64().unwrap();
            assert_eq!(lease.poll(Some(id)).unwrap()["name"], WINDOW_UPDATE);
            lease.chunk(id, 0, &STANDARD.encode(&png)).unwrap();
            assert_eq!(lease.stage_image(id, &digest).unwrap(), true);
            assert!(std::fs::read_dir(root.path().join("device-observations"))
                .unwrap()
                .all(|f| !slot.has_preview(f.unwrap().file_name().to_str().unwrap())));
            assert!(!refresh.is_finished());
            if abandon {
                refresh.abort();
                assert!(refresh.await.unwrap_err().is_cancelled());
            } else {
                tokio::time::advance(std::time::Duration::from_secs(4)).await;
                assert!(!refresh.await.unwrap());
                for _ in 0..2 {
                    let other = start_read();
                    tokio::task::yield_now().await;
                    let next = lease.poll(None).unwrap()["request"].as_u64().unwrap();
                    tokio::time::advance(std::time::Duration::from_secs(4)).await;
                    assert!(!other.await.unwrap());
                    assert_eq!(lease.poll(Some(next)).unwrap()["discard"], true);
                }
            }
            // No heartbeat between the abort and the delayed reply.
            assert_eq!(
                lease
                    .reply(id, Ok("late".into()), Some(&digest), 0, false)
                    .unwrap()["discard"],
                true
            );
            assert_eq!(lease.stage_image(id, &digest).unwrap()["discard"], true);
            assert_eq!(
                lease.chunk(id, 0, &STANDARD.encode(&png)).unwrap()["discard"],
                true
            );
            assert!(std::fs::read_dir(root.path().join("device-observations"))
                .unwrap()
                .all(|f| !slot.has_preview(f.unwrap().file_name().to_str().unwrap())));
            assert!(std::fs::read_dir(root.path().join("device-observations"))
                .unwrap()
                .next()
                .is_none());
            assert!(lease
                .reply(id + 1_000_000, Ok(String::new()), None, 0, false)
                .is_err());
            let args = json!({"app":"Reader","action":"key","text":"cmd+f","snapshot_id":14});
            let grant = InputGrant::new(gate(), &args).unwrap();
            let (result, _) = tokio::join!(link.call("computer", args, Some(grant)), async {
                let request = lease.wait_for_request().await.unwrap()["request"]
                    .as_u64()
                    .unwrap();
                assert_eq!(lease.poll(Some(request)).unwrap()["name"], "computer");
                assert_eq!(lease.verify_input(request).unwrap(), true);
                assert_eq!(
                    lease
                        .reply(request, Ok("done".into()), None, 0, false)
                        .unwrap(),
                    true
                );
            });
            assert_eq!(result.unwrap().content, "done");
            lease.close();
            assert!(lease.reply(id, Ok(String::new()), None, 0, false).is_err());
        }
    }

    #[test]
    fn a_reused_call_id_cannot_replace_an_earlier_screenshot() {
        let root = tempfile::tempdir().unwrap();
        let slot = Slot::default();
        let rows = slot.test_observation_chain(root.path());
        let mut view = vec![rows[3].clone(), rows[3].clone()];
        let mut projection = Projection::default();
        for (index, row) in view.iter_mut().enumerate() {
            let old = row.content.as_mut().unwrap();
            *old = old.replace("snapshot_id=1", &format!("snapshot_id={}", 10 + index));
            let mut input = row.clone();
            let claim = index as u64 + 1;
            projection.current = Some(Latest {
                claim,
                app: "Reader".into(),
                grant: InputGrant::for_capture(gate(), &json!({"app":"Reader"})).unwrap(),
                receipt: hash(input.content.as_ref().unwrap().as_bytes()),
                image: input.images.first().cloned(),
                received: tokio::time::Instant::now(),
            });
            let mut update = ToolResult::text(format!(
                "[device screenshot]\nwindow of Reader and snapshot_id={} with computer.",
                index + 20
            ));
            update.images = rows[5 + index * 2].images.clone();
            assert!(projection.replace(
                &json!({"app":"Reader","origin":claim}),
                &mut input,
                update
            ));
        }
        projection.apply(&mut view);
        assert_eq!(view[0].images, rows[5].images);
        assert_eq!(view[1].images, rows[7].images);
        assert!(view[0]
            .content
            .as_deref()
            .unwrap()
            .contains("snapshot_id=20"));
        assert!(view[1]
            .content
            .as_deref()
            .unwrap()
            .contains("snapshot_id=21"));
    }

    #[tokio::test]
    async fn retries_project_the_latest_image_and_snapshot_together() {
        let root = tempfile::tempdir().unwrap();
        let slot = Slot::default();
        let original = slot.test_observation_chain(root.path());
        let link = slot.prepare("/computer read").unwrap();
        slot.bind(link.clone());
        link.start();
        let bytes = std::fs::read(&original[3].images[0].path).unwrap();
        link.projection.lock().unwrap().current = Some(Latest {
            claim: 31,
            app: "Reader".into(),
            grant: InputGrant::for_capture(gate(), &json!({"app":"Reader"})).unwrap(),
            receipt: hash(original[7].content.as_ref().unwrap().as_bytes()),
            image: Some(original[7].images[0].clone()),
            received: tokio::time::Instant::now(),
        });
        for id in [4, 5, 6] {
            let mut projected = original.clone();
            slot.project_observations(&mut projected);
            assert!(projected[7]
                .content
                .as_ref()
                .unwrap()
                .contains(&format!("snapshot_id={}", id - 1)));
            let mut chosen = projected.clone();
            let (updated, _) = tokio::join!(slot.refresh_observations(&mut chosen), async {
                tokio::task::yield_now().await;
                let r = link.poll(None).unwrap()["request"].as_u64().unwrap();
                let m = link.poll(Some(r)).unwrap();
                assert_eq!(m["name"], WINDOW_UPDATE);
                assert_eq!(m["args"]["replace"], true);
                let msg=format!("[device screenshot]\nwindow of \"Reader\", image: 2x2. Use app=\"Reader\" and snapshot_id={id} with computer at window pixel coordinates.");
                link.chunk(r, 0, &STANDARD.encode(&bytes)).unwrap();
                link.complete(r, Ok(msg), Some(&hash(&bytes)), 0, false)
                    .unwrap();
            });
            assert!(updated);
            assert!(chosen[7]
                .content
                .as_ref()
                .unwrap()
                .contains(&format!("snapshot_id={id}")));
            assert_ne!(chosen[7].images, projected[7].images);
            slot.project_observations(&mut projected);
            assert!(
                projected[7]
                    .content
                    .as_ref()
                    .unwrap()
                    .contains(&format!("snapshot_id={id}")),
                "reprojecting after refresh {id} kept the previous ID"
            );
            assert_eq!(projected[7].images, chosen[7].images);
        }
    }
}
