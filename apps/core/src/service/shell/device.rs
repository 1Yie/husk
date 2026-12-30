//! Dedicated, non-reconnectable native device connection. No window or
//! session handles are accepted after admission, even for a control reply.
use super::*;
use husk_host::device::Lease;

#[derive(Default)]
pub(super) struct Channel {
    waiting: Option<(String, Arc<Lease>)>,
    active: Weak<Lease>,
}

impl Channel {
    fn clear(&mut self) {
        self.waiting.take();
        if let Some(lease) = std::mem::take(&mut self.active).upgrade() {
            lease.close();
        }
    }
}

impl Window {
    pub(super) fn revoke_device(&self) {
        self.device.lock().unwrap().clear();
    }

    /// The caller holds navigation through admission and publication. No
    /// socket, watcher or native driver exists for a plain conversation.
    pub(super) fn foreground(
        &self,
        core: &Service,
        view: &SessionView,
        cmd: UiCommand,
        key: &str,
        available: device_settings::Capabilities,
    ) -> Result<Value, String> {
        let mut channel = self.device.lock().unwrap();
        if !core.windows.entries.lock().unwrap().contains_key(&self.key) {
            return Err("窗口已断开".into());
        }
        let ticket = identity().map_err(|e| e.to_string())?;
        let receipt =
            view.foreground_request(cmd, key, &core.generation, self.key.clone(), |link| {
                core.offer_devices(link, available, ticket.clone(), self.device_ready.clone());
                Ok(())
            })?;
        if let Some(lease) = view.take_device() {
            channel.clear();
            channel.waiting = Some((ticket, Arc::new(lease)));
        }
        Ok(receipt)
    }

    /// A private, single-use ticket never leaves the native event stream.
    /// A stale attachment cannot consume another turn's pending operation.
    pub(super) fn attach_device(
        &self,
        ticket: &str,
        revision: u64,
        instance: u64,
    ) -> Result<Arc<Lease>, String> {
        let _nav = self.navigation.lock().map_err(|e| e.to_string())?;
        let selected = self.selection.lock().unwrap().clone();
        if selected.revision != revision
            || selected.view.as_ref().map(|v| v.instance()) != Some(instance)
        {
            return Err("窗口已切换".into());
        }
        let mut channel = self.device.lock().unwrap();
        let (_, lease) = channel
            .waiting
            .as_ref()
            .filter(|(token, _)| token == ticket)
            .ok_or("设备连接已失效")?;
        if lease.poll(None)?.is_null() {
            return Err("没有待执行的设备操作".into());
        }
        let lease = lease.clone();
        channel.waiting.take();
        channel.active = Arc::downgrade(&lease);
        Ok(lease)
    }

    pub(super) fn device(
        &self,
        core: &Service,
        root: &Path,
        id: i64,
        instance: u64,
        revision: u64,
        text: String,
        key: &str,
        retry: bool,
    ) -> Result<(Value, Option<Arc<Lease>>), String> {
        let _nav = self.navigation.lock().map_err(|e| e.to_string())?;
        let selected = self.selection.lock().unwrap().clone();
        if selected.revision != revision {
            return Err("窗口已切换".into());
        }
        let view = selected.check(root.to_str(), Some(id), Some(instance))?;
        let mut active = self.device.lock().unwrap();
        if !core.windows.entries.lock().unwrap().contains_key(&self.key) {
            return Err("窗口已断开".into());
        }
        let receipt =
            core.submit_device(view, text, "window", key, Some(self.key.clone()), retry)?;
        // A repeated request recovers only the receipt. It cannot recover an
        // old channel or claim the next operation on an existing one.
        let lease = view.take_device().map(Arc::new);
        if let Some(new) = &lease {
            active.clear();
            active.active = Arc::downgrade(new);
        }
        Ok((receipt, lease))
    }
}

pub(super) async fn serve(
    core: &Service,
    mut input: BufReader<Stream>,
    lease: Arc<Lease>,
) -> Result<()> {
    loop {
        let bytes = tokio::select! {
            _=core.upgrade.closed()=>return Ok(()),
            value=timeout(Duration::from_secs(5),frame(&mut input))=>value??,
        };
        let Some(_guard) = core.gate.settle() else {
            return Ok(());
        };
        let result = match serde_json::from_slice::<Request>(&bytes) {
            Ok(Request::DevicePoll {
                claim: None,
                wait: true,
            }) => lease.wait_for_request().await,
            Ok(Request::DevicePoll { claim, .. }) => lease.poll(claim),
            Ok(Request::DeviceCheck { request }) => lease.verify_input(request),
            Ok(Request::DeviceStage { request, digest }) => {
                let owner = lease.clone();
                tokio::task::spawn_blocking(move || owner.stage_image(request, &digest)).await?
            }
            Ok(Request::DeviceChunk {
                request,
                offset,
                data,
            }) => lease.chunk(request, offset, &data),
            Ok(Request::DeviceReply {
                request,
                result,
                digest,
                offset,
                more,
            }) => lease.reply(request, result, digest.as_deref(), offset, more),
            _ => Err("Invalid device request".into()),
        };
        let reply = match result {
            Ok(v) => json!({"result":v}),
            Err(e) => json!({"error":e}),
        };
        respond(&mut input, reply).await?;
    }
}
