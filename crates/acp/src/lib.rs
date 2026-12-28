mod config;
mod events;
mod session;

use acp::{
    v1::{schema::*, ConnectionTo},
    Agent, Client,
};
use agent_client_protocol as acp;
use config::Config;
use session::Session;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};

fn invalid(msg: &str) -> acp::Error {
    acp::Error::new(-32602, msg)
}
/// The owner supplies a reader for its pinned policy. No RPC can turn a
/// client-supplied path into a file read in the daemon.
pub type GrantReader =
    Arc<dyn Fn() -> anyhow::Result<HashMap<String, serde_json::Value>> + Send + Sync>;
struct Server {
    grants: Option<GrantReader>,
    root: std::path::PathBuf,
    paths: agent_paths::AppPaths,
    gate: husk_host::admission::Admission,
    ready: AtomicBool,
    capacity: Arc<tokio::sync::Semaphore>,
    sessions: Mutex<HashMap<SessionId, Arc<Session>>>,
}
impl Server {
    fn enter(&self) -> acp::Result<husk_host::admission::Job> {
        self.gate
            .enter()
            .ok_or_else(|| acp::Error::new(-32000, "Husk Core is draining"))
    }
    fn get(&self, id: &SessionId) -> acp::Result<Arc<Session>> {
        self.sessions
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or_else(|| acp::Error::new(-32002, "Session not found"))
    }
    async fn load_config(&self) -> acp::Result<Config> {
        let (root, paths) = (self.root.clone(), self.paths.clone());
        tokio::task::spawn_blocking(move || Config::from_paths(root, paths, false))
            .await
            .map_err(|_| acp::Error::internal_error())?
            .map_err(|_| invalid("Cannot load Husk model configuration"))
    }

    async fn new_session(&self, r: NewSessionRequest) -> acp::Result<NewSessionResponse> {
        let _job = self.enter()?;
        if !self.ready.load(Ordering::Acquire) {
            return Err(invalid("Initialize first"));
        }
        let grants = if r.mcp_servers.is_empty() {
            HashMap::new()
        } else {
            let read = self
                .grants
                .clone()
                .ok_or_else(|| invalid("No editor MCP grant for this workspace"))?;
            tokio::task::spawn_blocking(move||read()).await.ok().and_then(Result::ok)
                .ok_or_else(||invalid("Editor grants changed or unavailable. Restart the core before opening MCP."))?
        };
        let config = self.load_config().await?;
        let entries = config.validate(r, &grants)?;
        // Reserve before launching any subprocess, including concurrent opens.
        let permit = self
            .capacity
            .clone()
            .try_acquire_owned()
            .map_err(|_| acp::Error::new(-32000, "Close an unused session first"))?;
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(|_| acp::Error::internal_error())?;
        let id = SessionId::new(format!("husk-{:032x}", u128::from_le_bytes(random)));
        let (session, response) = Session::create(config, id.clone(), entries, permit).await?;
        let mut sessions = self.sessions.lock().unwrap();
        sessions.insert(id, Arc::new(session));
        Ok(response)
    }
}
pub async fn editor(
    stream: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    root: std::path::PathBuf,
    paths: agent_paths::AppPaths,
    grants: Option<GrantReader>,
    gate: husk_host::admission::Admission,
) -> anyhow::Result<()> {
    use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};
    let (read, write) = tokio::io::split(stream);
    serve(
        root,
        paths,
        grants,
        gate,
        acp::ByteStreams::new(write.compat_write(), read.compat()),
    )
    .await
}

async fn serve(
    root: std::path::PathBuf,
    paths: agent_paths::AppPaths,
    grants: Option<GrantReader>,
    gate: husk_host::admission::Admission,
    transport: impl acp::ConnectTo<Agent> + 'static,
) -> anyhow::Result<()> {
    let server = Arc::new(Server {
        root,
        paths,
        grants,
        gate,
        ready: false.into(),
        capacity: Arc::new(tokio::sync::Semaphore::new(64)),
        sessions: Mutex::default(),
    });
    let init = server.clone();
    let create = server.clone();
    let prompt = server.clone();
    let cancel = server.clone();
    let mode = server.clone();
    let config = server.clone();
    let connections = server.clone();
    let result = Agent
        .v1()
        .name("husk")
        .on_receive_request(
            async move |_: InitializeRequest, out, _| {
                init.ready.store(true, Ordering::Release);
                out.respond(
                    InitializeResponse::new(acp::schema::ProtocolVersion::V1)
                        .agent_info(Implementation::new("husk", env!("CARGO_PKG_VERSION")))
                        .agent_capabilities(AgentCapabilities::new().session_capabilities(
                            SessionCapabilities::new().close(SessionCloseCapabilities::new()),
                        )),
                )
            },
            acp::on_receive_request!(),
        )
        .on_receive_request(
            async move |r: NewSessionRequest, out, cx| {
                let server = create.clone();
                cx.spawn(async move { out.respond_with_result(server.new_session(r).await) })
            },
            acp::on_receive_request!(),
        )
        .on_receive_request(
            async move |r: PromptRequest, out, cx: ConnectionTo<Client>| {
                let job = match prompt.enter() {
                    Ok(job) => job,
                    Err(e) => return out.respond_with_result(Err(e)),
                };
                let turn = match prompt.get(&r.session_id).and_then(|s| s.begin()) {
                    Ok(t) => t,
                    Err(e) => return out.respond_with_result(Err(e)),
                };
                let client = cx.clone();
                cx.spawn(async move {
                    let job = Arc::new(job);
                    out.respond_with_result(turn.run(r, client, job.clone()).await)
                })
            },
            acp::on_receive_request!(),
        )
        .on_receive_notification(
            async move |r: CancelNotification, _| {
                if let Ok(s) = cancel.get(&r.session_id) {
                    s.cancel()
                }
                Ok(())
            },
            acp::on_receive_notification!(),
        )
        .on_receive_request(
            async move |r: SetSessionModeRequest, out, _| {
                let _job = match mode.enter() {
                    Ok(job) => job,
                    Err(e) => return out.respond_with_result(Err(e)),
                };
                out.respond_with_result(
                    mode.get(&r.session_id)
                        .and_then(|s| s.change(None, "mode", &r.mode_id.0))
                        .map(|_| SetSessionModeResponse::new()),
                )
            },
            acp::on_receive_request!(),
        )
        .on_receive_request(
            async move |r: SetSessionConfigOptionRequest, out, _| {
                let _job = match config.enter() {
                    Ok(job) => job,
                    Err(e) => return out.respond_with_result(Err(e)),
                };
                let latest = if matches!(r.config_id.0.as_ref(), "model" | "speed") {
                    match config.load_config().await {
                        Ok(cfg) => Some(cfg),
                        Err(e) => return out.respond_with_result(Err(e)),
                    }
                } else {
                    None
                };
                out.respond_with_result(
                    config
                        .get(&r.session_id)
                        .and_then(|s| {
                            s.change(
                                latest,
                                &r.config_id.0,
                                &r.value
                                    .as_value_id()
                                    .ok_or_else(acp::Error::invalid_params)?
                                    .0,
                            )
                        })
                        .map(SetSessionConfigOptionResponse::new),
                )
            },
            acp::on_receive_request!(),
        )
        .on_receive_request(
            async move |r: CloseSessionRequest, out, cx| {
                let session = server.sessions.lock().unwrap().remove(&r.session_id);
                let Some(s) = session else {
                    return out
                        .respond_with_result(Err(acp::Error::new(-32002, "Session not found")));
                };
                s.cancel();
                cx.spawn(async move {
                    s.closed().await;
                    drop(s);
                    out.respond(CloseSessionResponse::new())
                })
            },
            acp::on_receive_request!(),
        )
        .connect_to(transport)
        .await;
    let sessions = std::mem::take(&mut *connections.sessions.lock().unwrap());
    for session in sessions.values() {
        session.cancel();
    }
    for session in sessions.into_values() {
        session.closed().await;
    }
    result?;
    Ok(())
}
