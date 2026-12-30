//! Validate dependencies on the final request copy. History projection runs
//! earlier and cannot see the result of token fitting or per-model image caps.
use super::*;
use agent_tools_computer::screenshot::ATTACHED;

fn batch(text: &str) -> Option<Value> {
    let receipt: Value = serde_json::from_str(text).ok()?;
    (receipt["steps"].is_array() && receipt["effect"].is_string()).then_some(receipt)
}

/// Read only the device's status field. Recovery instructions and rejected
/// step summaries can mention a consumed snapshot without issuing a new one.
pub(in crate::device) fn status(text: &str) -> Option<Value> {
    let receipt;
    let observation = if text.starts_with('{') {
        receipt = batch(text)?;
        receipt["observation"].as_str()?
    } else {
        text.strip_prefix("Computer action: effect=")?
            .split_once("\n\n")?
            .1
    };
    serde_json::from_str(observation).ok()
}

fn single(text: &str) -> Option<&str> {
    let observation = if text.starts_with("Computer action: effect=") {
        text.split_once("\n\n")?.1
    } else {
        text
    };
    (observation.lines().next() == Some(ATTACHED)).then_some(observation)
}

/// Replace the entire mapping, including the old snapshot ID and crop hints.
/// Leave the commands, their effects and any input errors intact.
pub(in crate::device) fn replace_observation(text: &mut String, replacement: &str) -> bool {
    if text.starts_with('{') {
        let Some(mut receipt) = batch(text) else {
            return false;
        };
        if replacement.starts_with(ATTACHED) && receipt.get("observationError").is_some() {
            receipt["observationError"] = Value::Null;
        }
        receipt["observation"] = json!(replacement);
        *text = receipt.to_string();
    } else if text.starts_with("Computer action: effect=") {
        if let Some(index) = text.find("\n\n") {
            text.truncate(index);
        }
        text.push_str("\n\n");
        text.push_str(replacement);
    } else if single(text).is_some() {
        *text = replacement.into();
    } else {
        return false;
    }
    true
}

#[derive(Debug)]
pub(in crate::device) struct Frame {
    window: Option<u64>,
    scope: String,
    grid: Option<[u32; 2]>,
    pub(super) delta: bool,
    snapshot: Option<u64>,
    base: Option<u64>,
    dimensions: Option<[u32; 2]>,
}

impl Frame {
    pub(super) fn follows(&self, previous: &Self) -> bool {
        self.scope == previous.scope
            && self.grid == previous.grid
            && if self.grid.is_some() {
                self.window == previous.window
            } else {
                self.window.zip(previous.window).is_none_or(|(a, b)| a == b)
            }
            && self.base.is_none_or(|id| previous.snapshot == Some(id))
    }

    pub(super) fn matches_app(&self, app: &Value) -> bool {
        self.grid.is_none()
            || app
                .as_str()
                .is_some_and(|app| self.scope.eq_ignore_ascii_case(app.trim()))
    }

    pub(super) fn has_base(&self) -> bool {
        self.base.is_some()
    }

    pub(super) fn fits(&self, dimensions: [u32; 2]) -> bool {
        self.dimensions.is_none_or(|size| size == dimensions)
    }

    fn structured(value: &Value) -> Option<Self> {
        if value["window_frame"] != 1 {
            return None;
        }
        let app = value["app"].as_str()?.trim();
        if app.is_empty() {
            return None;
        }
        let snapshot = value["snapshot_id"].as_u64().filter(|id| *id != 0)?;
        let window = match value.get("window_id")? {
            Value::Null => None,
            id => Some(id.as_u64().filter(|id| *id > 0)?),
        };
        let [width, height]: [u32; 2] = serde_json::from_value(value["grid"].clone()).ok()?;
        if width == 0 || height == 0 {
            return None;
        }
        let mut frame = Self {
            window,
            scope: app.to_owned(),
            grid: Some([width, height]),
            delta: false,
            snapshot: Some(snapshot),
            base: None,
            dimensions: Some([width, height]),
        };
        match value["view"].as_str()? {
            "full" if value["base_snapshot_id"].is_null() => {
                if let Some(regions) = value.get("changed_regions") {
                    match regions.as_array()?.as_slice() {
                        [] => {}
                        [region]
                            if region["context"] == json!([0, 0, width, height])
                                && region["image_y"] == 0 => {}
                        _ => return None,
                    }
                }
                Some(frame)
            }
            "delta" => {
                frame.window?;
                frame.delta = true;
                frame.base = Some(
                    value["base_snapshot_id"]
                        .as_u64()
                        .filter(|id| *id > 0 && *id != snapshot)?,
                );
                let regions = value["changed_regions"].as_array()?;
                if !(1..=8).contains(&regions.len()) {
                    return None;
                }
                let (mut w, mut h) = (0u32, 0u32);
                for (i, r) in regions.iter().enumerate() {
                    let [x, y, rw, rh]: [u32; 4] =
                        serde_json::from_value(r["context"].clone()).ok()?;
                    if i != 0 {
                        h = h.checked_add(4)?;
                    }
                    if rw == 0
                        || rh == 0
                        || x.checked_add(rw)? > width
                        || y.checked_add(rh)? > height
                        || r["image_y"].as_u64() != Some(u64::from(h))
                    {
                        return None;
                    }
                    w = w.max(rw);
                    h = h.checked_add(rh)?;
                }
                frame.dimensions = Some([w, h]);
                Some(frame)
            }
            _ => None,
        }
    }
}

const INVALID: &str = "窗口画面映射无效，需重新同步";

// Only the attachment section can issue an image. JSON inside a command,
// a window title or an action error cannot replace the frame descriptor.
pub(super) fn frame(text: &str) -> Result<Option<Frame>, &'static str> {
    let receipt;
    let observation = if text.trim_start().starts_with('{') {
        let Some(value) = batch(text) else {
            return Ok(None);
        };
        receipt = value;
        let Some(note) = receipt["observation"].as_str() else {
            return Ok(None);
        };
        note
    } else {
        text
    };
    let Some(observation) = single(observation) else {
        return Ok(None);
    };
    let mut lines = observation.lines().skip(1);
    let info = lines.next().unwrap_or_default().trim();
    let mut mapping = None;
    for line in std::iter::once(info).chain(lines).map(str::trim) {
        if !line.starts_with('{') {
            continue;
        }
        let value: Value = serde_json::from_str(line).map_err(|_| INVALID)?;
        if !value.is_object() || mapping.replace(value).is_some() {
            return Err(INVALID);
        }
    }
    if let Some(value) = &mapping {
        if value.get("window_frame").is_some() {
            return Frame::structured(value).map(Some).ok_or(INVALID);
        }
        // Losing a version field must never turn a scoped delta into an
        // unversioned, implicitly adjacent image.
        if ["base_snapshot_id", "snapshot_id", "window_id", "app"]
            .iter()
            .any(|key| value.get(key).is_some())
        {
            return Err(INVALID);
        }
    }

    // Older clients send an English heading and no version. Retain their
    // scoped, sequential dependency rule, with no fallback for unknown crops.
    let (window, info) = match info.strip_prefix("window_id=\"") {
        Some(value) => {
            let (id, rest) = value.split_once("\". ").ok_or(INVALID)?;
            (Some(id.parse().map_err(|_| INVALID)?), rest)
        }
        None => (None, info),
    };
    let Some((scope, id)) = info
        .strip_prefix("window of ")
        .or_else(|| info.strip_prefix("Window of "))
        .and_then(|s| s.rsplit_once(" and snapshot_id="))
    else {
        return if mapping.is_some() || observation.contains("Crops are stacked") {
            Err(INVALID)
        } else {
            Ok(None)
        };
    };
    let delta = match mapping.as_ref().and_then(|m| m["view"].as_str()) {
        Some("delta") => true,
        Some("full") => false,
        None if !observation.contains("Crops are stacked")
            && mapping
                .as_ref()
                .is_none_or(|m| m.get("changed_regions").is_none()) =>
        {
            false
        }
        _ => return Err(INVALID),
    };
    Ok(Some(Frame {
        window,
        scope: scope.into(),
        grid: None,
        snapshot: Some(
            id.split_whitespace()
                .next()
                .and_then(|s| s.parse().ok())
                .filter(|id| *id > 0)
                .ok_or(INVALID)?,
        ),
        base: None,
        delta,
        dimensions: None,
    }))
}

#[cfg(test)]
fn is_delta(text: &str) -> bool {
    frame(text).ok().flatten().is_some_and(|image| image.delta)
}

impl Slot {
    /// The ordered descriptor cache records even the images omitted from this
    /// request. An older full view is insufficient if a middle delta is gone.
    fn orphan_deltas(&self, wire: &[ChatMessage]) -> (bool, Vec<usize>) {
        // Copy at most six paths. Do not hold the delivery/preview lock
        // while traversing history or decoding a batch receipt.
        let files: Vec<_> = self
            .1
            .files
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|file| file.path().to_owned())
            .collect();
        if files.is_empty() {
            return (false, Vec::new());
        }
        let mut previous: Option<(usize, Frame)> = None;
        let mut latest = false;
        let mut orphans = Vec::new();
        for (index, row) in wire.iter().enumerate() {
            let [image] = row.images.as_slice() else {
                continue;
            };
            if row.role != Role::Tool {
                continue;
            }
            let Some(position) = files.iter().position(|path| path == &image.path) else {
                continue;
            };
            let mut current = match frame(row.content.as_deref().unwrap_or_default()) {
                Ok(Some(current)) => current,
                Ok(None) => continue,
                Err(_) => {
                    previous = None;
                    latest |= position + 1 == files.len();
                    orphans.push(index);
                    continue;
                }
            };
            if current.delta {
                let Some((_, base)) = previous
                    .take()
                    .filter(|(last, base)| *last + 1 == position && current.follows(base))
                else {
                    latest |= position + 1 == files.len();
                    orphans.push(index);
                    continue;
                };
                // Auto observations omit an unchanged ID, while refresh
                // describes that same window explicitly.
                current.window = current.window.or(base.window);
            }
            previous = Some((position, current));
        }
        (latest, orphans)
    }

    /// Fitting may remove the only reference even if the current tool
    /// returned only "loading" and there is no orphan image to find yet.
    pub(in crate::device) fn missing_update_base(&self, wire: &[ChatMessage]) -> bool {
        let paths = {
            let files = self.1.files.lock().unwrap_or_else(|e| e.into_inner());
            let count = self.1.chain.load(Ordering::Acquire);
            if count == 0 {
                return false;
            }
            if files.len() < count {
                return true;
            }
            files
                .iter()
                .rev()
                .take(count)
                .map(|f| f.path().to_owned())
                .collect::<Vec<_>>()
        };
        let mut images = wire
            .iter()
            .rev()
            .filter(|m| m.role == Role::Tool)
            .flat_map(|m| m.images.iter().rev());
        paths
            .iter()
            .any(|file| !images.any(|image| image.path == *file))
    }

    pub(crate) fn needs_request_keyframe(&self, wire: &[ChatMessage]) -> bool {
        self.orphan_deltas(wire).0
    }

    pub(crate) fn remove_orphan_deltas(&self, wire: &mut [ChatMessage]) {
        let (latest, orphans) = self.orphan_deltas(wire);
        if latest {
            self.1.refresh.store(true, Ordering::Release);
        }
        for index in orphans {
            let row = &mut wire[index];
            row.images.clear();
            if let Some(text) = &mut row.content {
                replace_observation(text, "[device screenshot expired]");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACTION: &str = "Computer action: effect=verified\nRequested a click.";
    const FULL: &str = "[device screenshot]\nwindow_id=\"89\". window of \"Reader\", image: 2x2. Use app=\"Reader\" and snapshot_id=1 with computer at window pixel coordinates.";
    const DELTA: &str = "[device screenshot]\nwindow of \"Reader\", image: 2x2. Use app=\"Reader\" and snapshot_id=2 with computer at window pixel coordinates.\n{\"grid\":[2,2],\"changed_regions\":[{}],\"view\":\"delta\"}\nCrops are stacked.";

    impl Slot {
        pub(crate) fn test_observation_chain(&self, root: &Path) -> Vec<ChatMessage> {
            clean_observations(root).unwrap();
            self.locate_images(root);
            let mut bytes = std::io::Cursor::new(Vec::new());
            image::DynamicImage::new_rgb8(2, 2)
                .write_to(&mut bytes, image::ImageFormat::Png)
                .unwrap();
            let mut history = vec![ChatMessage::system("host"), ChatMessage::user("inspect")];
            let receipts = [
                FULL.to_owned(),
                format!("{ACTION}\n\n{DELTA}"),
                json!({
                    "steps":[{"status":"ok"}],"effect":"unverified",
                    "observation": DELTA.replace("snapshot_id=2", "snapshot_id=3")
                })
                .to_string(),
            ];
            for (i, text) in receipts.into_iter().enumerate() {
                let (image, file, _) = self.1.stage(bytes.get_ref()).unwrap();
                self.1.files.lock().unwrap().push_back(file);
                let mut ask = ChatMessage::assistant("");
                ask.tool_calls = Some(vec![husk_llm::ToolCall {
                    id: i.to_string(),
                    name: if i == 0 { "screenshot" } else { "computer" }.into(),
                    arguments: "{}".into(),
                }]);
                history.push(ask);
                history.push(
                    ChatMessage::tool_result(i.to_string(), text)
                        .tool_result_with_images(vec![image]),
                );
            }
            self.1.chain.store(3, Ordering::Release);
            history
        }
    }

    #[test]
    fn fit_can_drop_the_base_after_live_projection() {
        use agent_kernel::compaction::{estimate_tokens, fit_request};
        let root = tempfile::tempdir().unwrap();
        let slot = Slot::default();
        let history = slot.test_observation_chain(root.path());
        let mut wire = history.clone();
        slot.project_observations(&mut wire);
        assert!(!slot.needs_request_keyframe(&wire));
        let budget = estimate_tokens(&wire[..2]) + estimate_tokens(&wire[6..]);
        fit_request(&mut wire, budget, true, |_| false).unwrap();
        assert_eq!(wire.iter().flat_map(|row| &row.images).count(), 1);
        assert!(slot.needs_request_keyframe(&wire));
        slot.remove_orphan_deltas(&mut wire);
        let row = wire.last().unwrap();
        let receipt: Value = serde_json::from_str(row.content.as_deref().unwrap()).unwrap();
        assert!(row.images.is_empty());
        assert_eq!(receipt["steps"][0]["status"], "ok");
        assert_eq!(receipt["observation"], "[device screenshot expired]");
        assert!(slot.1.needs_keyframe());
        assert_eq!(history.last().unwrap().images.len(), 1);
    }

    #[test]
    fn a_pending_text_row_cannot_anchor_a_new_delta_after_fitting_drops_the_base() {
        let root = tempfile::tempdir().unwrap();
        let slot = Slot::default();
        let mut wire = slot.test_observation_chain(root.path());
        wire.push(ChatMessage::tool_result("waiting", "content pending"));
        assert!(!slot.missing_update_base(&wire));
        assert!(!slot.needs_request_keyframe(&wire[8..]));
        assert!(slot.missing_update_base(&wire[8..]));
        wire[3].images.clear();
        assert!(slot.missing_update_base(&wire));
    }

    #[test]
    fn missing_middle_is_detected_and_a_later_full_frame_starts_over() {
        let root = tempfile::tempdir().unwrap();
        let slot = Slot::default();
        let mut wire = slot.test_observation_chain(root.path());
        wire[5].images.clear();
        assert!(slot.needs_request_keyframe(&wire));
        let full = format!("{FULL}\n{{\"view\":\"full\"}}");
        assert!(replace_observation(
            wire[7].content.as_mut().unwrap(),
            &full
        ));
        assert!(!slot.needs_request_keyframe(&wire));
        slot.remove_orphan_deltas(&mut wire);
        assert_eq!(wire[7].images.len(), 1);
        assert!(!wire[7].content.as_ref().unwrap().contains("Crops"));
    }

    #[test]
    fn refresh_can_name_the_window_omitted_from_an_auto_view() {
        let root = tempfile::tempdir().unwrap();
        let slot = Slot::default();
        let mut rows = slot.test_observation_chain(root.path());
        let full = FULL.replace("window_id=\"89\". ", "");
        assert!(replace_observation(
            rows[5].content.as_mut().unwrap(),
            &full
        ));
        let refresh = DELTA.replace("window of", "window_id=\"89\". window of");
        assert!(replace_observation(
            rows[7].content.as_mut().unwrap(),
            &refresh
        ));
        assert!(!slot.needs_request_keyframe(&rows[4..]));
        let different = full.replace("window of", "window_id=\"90\". window of");
        assert!(replace_observation(
            rows[5].content.as_mut().unwrap(),
            &different
        ));
        assert!(slot.needs_request_keyframe(&rows[4..]));
    }

    #[test]
    fn unrelated_window_or_evicted_base_cannot_anchor_a_delta() {
        let root = tempfile::tempdir().unwrap();
        let slot = Slot::default();
        let mut rows = slot.test_observation_chain(root.path());
        rows[3].content = Some(FULL.replace("Reader", "Writer"));
        assert!(slot.needs_request_keyframe(&rows));
        rows[3].content = Some(FULL.into());
        slot.1.files.lock().unwrap().pop_front();
        slot.project_observations(&mut rows);
        assert!(rows[3].images.is_empty());
        assert!(slot.needs_request_keyframe(&rows));
        slot.remove_orphan_deltas(&mut rows);
        assert!(rows.iter().all(|row| row.images.is_empty()));
    }

    #[test]
    fn only_delivered_tool_frames_can_form_a_chain() {
        let root = tempfile::tempdir().unwrap();
        let slot = Slot::default();
        let mut wire = slot.test_observation_chain(root.path());
        wire[3].role = Role::User;
        let image = ImageRef::for_path("/tmp/image.png".into()).unwrap();
        let other = ChatMessage::tool_result("other", FULL).tool_result_with_images(vec![image]);
        wire.insert(4, other.clone());
        assert!(slot.needs_request_keyframe(&wire));
        slot.remove_orphan_deltas(&mut wire);
        assert_eq!(wire[3].images.len(), 1);
        assert_eq!(wire[4], other);
        assert_eq!(
            wire[6].content.as_deref(),
            Some(format!("{ACTION}\n\n[device screenshot expired]").as_str())
        );
        assert!(wire[6].images.is_empty() && wire[8].images.is_empty());
        assert!(!slot.needs_request_keyframe(&wire));
    }

    #[test]
    fn versioned_frame_validates_dependencies_and_atlas_without_reading_prose() {
        let desc = |value: &Value| format!("{ATTACHED}\n窗口内容\n  {value}\n");
        let mut m = json!({"window_frame":1, "app":"Reader", "window_id":5,
            "snapshot_id":3, "grid":[240,160], "view":"full"});
        let base = frame(&desc(&m)).unwrap().unwrap();
        assert!(base.fits([240, 160]));
        let mut incomplete = m.clone();
        incomplete.as_object_mut().unwrap().remove("window_id");
        assert!(frame(&desc(&incomplete)).is_err());
        incomplete["window_id"] = Value::Null;
        assert!(frame(&desc(&incomplete)).unwrap().is_some());
        assert!(frame(&format!("{}{}", desc(&m), m)).is_err());
        incomplete["changed_regions"] = json!([{"context":[0,10,240,120],"image_y":0}]);
        assert!(frame(&desc(&incomplete)).is_err());
        m["view"] = json!("delta");
        m["base_snapshot_id"] = json!(3);
        m["snapshot_id"] = json!(4);
        m["changed_regions"] = json!([
            {"context":[10,12,32,25],"image_y":0},
            {"context":[90,100,25,40],"image_y":29}
        ]);
        let delta = frame(&desc(&m)).unwrap().unwrap();
        assert!(delta.follows(&base) && delta.fits([32, 69]));
        assert!(!delta.fits([240, 160]));
        for (key, value) in [
            ("base_snapshot_id", json!(1)),
            ("window_id", json!(7)),
            ("app", json!("Other")),
        ] {
            let mut invalid = m.clone();
            invalid[key] = value;
            assert!(!frame(&desc(&invalid)).unwrap().unwrap().follows(&base));
        }
        for key in [
            "window_frame",
            "app",
            "base_snapshot_id",
            "window_id",
            "view",
            "changed_regions",
            "snapshot_id",
            "grid",
        ] {
            let mut invalid = m.clone();
            invalid.as_object_mut().unwrap().remove(key);
            assert!(frame(&desc(&invalid)).is_err(), "{key}");
        }
        m["changed_regions"][0]["context"] = json!([220, 0, 32, 25]);
        assert!(frame(&desc(&m)).is_err());
        assert!(is_delta(
            &DELTA
                .replace("window of ", "Window of ")
                .replace("\n{", "\n  {")
        ));
        assert!(frame(&DELTA.replace("delta", "unknown")).is_err());
    }

    #[test]
    fn receipt_updates_preserve_dispatch_and_do_not_duplicate_observations() {
        for mut single in [ACTION.into(), format!("{ACTION}\n\nstatus")] {
            assert!(replace_observation(&mut single, DELTA));
            assert!(is_delta(&single));
            assert!(replace_observation(&mut single, FULL));
            assert_eq!(single, format!("{ACTION}\n\n{FULL}"));
        }
        let mut receipt = json!({
            "effect":"unverified", "steps":[{"error":DELTA}],
            "next":"do not replay", "observation":null, "observationError":"no image"
        })
        .to_string();
        assert!(!is_delta(&receipt));
        assert!(replace_observation(&mut receipt, FULL));
        assert!(!is_delta(&receipt));
        let receipt: Value = serde_json::from_str(&receipt).unwrap();
        assert_eq!(receipt["observation"], FULL);
        assert!(receipt["observationError"].is_null());
        assert_eq!(receipt["steps"][0]["error"], DELTA);
        assert_eq!(receipt["next"], "do not replay");
        assert!(!is_delta(&format!("Unrelated content\n\n{DELTA}")));
    }
}
