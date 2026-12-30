//! A client never opens profile storage or falls back to embedded operation.
#[cfg(windows)]
pub mod windows;
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
#[cfg(unix)]
pub use std::os::unix::net::UnixStream as LocalStream;
#[cfg(windows)]
pub use windows::Pipe as LocalStream;
pub mod appearance;
pub mod command;
pub mod execution;
pub mod locks;
pub mod managed;
pub mod protocol;
pub mod window;
use anyhow::{ensure, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Deserialize)]
struct Ticket {
    #[cfg(windows)]
    pid: u32,
    socket: PathBuf,
    version: u32,
    generation: String,
    token: [u8; 32],
    role: String,
    profile: Option<String>,
    grants: Option<PathBuf>,
}

pub fn editor(path: &Path) -> Result<LocalStream> {
    handshake(read_ticket(path)?, "editor", None)
}

#[cfg(windows)]
fn read_ticket(path: &Path) -> Result<Ticket> {
    let file = windows::private_file(path)?;
    Ok(serde_json::from_reader(file.take(4096))?)
}

#[cfg(unix)]
fn read_ticket(path: &Path) -> Result<Ticket> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    ensure!(
        meta.is_file() && meta.uid() == uid && meta.mode() & 0o077 == 0 && meta.nlink() == 1,
        "Expected a private core ticket"
    );
    let ticket: Ticket = serde_json::from_reader(file.take(4096))?;
    Ok(ticket)
}

fn handshake(ticket: Ticket, role: &str, root: Option<&Path>) -> Result<LocalStream> {
    handshake_with_grants(ticket, role, root, None)
}
fn handshake_with_grants(
    ticket: Ticket,
    role: &str,
    root: Option<&Path>,
    grants: Option<&Path>,
) -> Result<LocalStream> {
    ensure!(
        ticket.role == (if role == "window" { "desktop" } else { role })
            && ticket.version == protocol::VERSION,
        "Wrong core capability or protocol version"
    );
    #[cfg(windows)]
    let mut stream = LocalStream::connect(&ticket.socket, ticket.pid, &ticket.generation)?;
    #[cfg(unix)]
    let mut stream = {
        // SAFETY: geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() };

        let parent = ticket
            .socket
            .parent()
            .ok_or_else(|| anyhow::anyhow!("Invalid endpoint"))?
            .symlink_metadata()?;
        ensure!(
            parent.is_dir() && parent.uid() == uid && parent.mode() & 0o077 == 0,
            "Unsafe socket directory"
        );
        LocalStream::connect(&ticket.socket)?
    };
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    stream.write_all(&ticket.token)?;
    let mut offer = protocol::Hello::new(ticket.generation, root.map(Path::to_owned), role);
    offer.editor_grants = grants.map(Path::to_owned);
    writeln!(stream, "{}", serde_json::to_string(&offer)?)?;
    let mut line = String::new();
    BufReader::new((&mut stream).take(1024)).read_line(&mut line)?;
    let hello: Value = serde_json::from_str(&line)?;
    ensure!(
        offer.accepts(&hello),
        "Core build lacks the required protocol, storage format or capabilities"
    );
    stream.set_read_timeout(None)?;
    Ok(stream)
}

pub struct Desktop {
    stream: BufReader<LocalStream>,
    workspace: Option<PathBuf>,
    disconnected: bool,
    stable: bool,
}
impl Desktop {
    pub fn managed(root: &Path) -> Result<Self> {
        Self::open(root, false)
    }
    pub fn connect_stable(root: &Path) -> Result<Self> {
        Self::open(root, true)
    }
    fn open(root: &Path, stable: bool) -> Result<Self> {
        let root = root.canonicalize()?;
        let stream = if stable {
            managed::connect_stable(&root, "desktop")?
        } else {
            managed::open(&root, "desktop")?
        };
        stream.set_read_timeout(Some(Duration::from_secs(30)))?;
        Ok(Self {
            stream: BufReader::new(stream),
            workspace: Some(root),
            stable,
            disconnected: false,
        })
    }
    pub fn from_launcher(input: impl Read) -> Result<Self> {
        let ticket: Ticket = serde_json::from_reader(input.take(4096))?;
        let socket = handshake(ticket, "desktop", None)?;
        socket.set_read_timeout(Some(Duration::from_secs(30)))?;
        Ok(Self {
            stream: BufReader::new(socket),
            workspace: None,
            stable: false,
            disconnected: false,
        })
    }
    fn request(&mut self, request: &Value) -> Result<Value> {
        let mut bytes = serde_json::to_vec(request)?;
        ensure!(bytes.len() < protocol::LINE_LIMIT, "Core request too large");
        bytes.push(b'\n');
        let reply = self.exchange(&bytes).inspect_err(|_| {
            // Never treat a late response as the next command's reply.
            self.disconnected = true;
            let _ = self.stream.get_ref().shutdown(std::net::Shutdown::Both);
        })?;
        if let Some(error) = reply["error"].as_str() {
            anyhow::bail!("{error}")
        }
        reply
            .get("result")
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("Invalid core response"))
    }
    fn exchange(&mut self, bytes: &[u8]) -> Result<Value> {
        self.stream.get_mut().write_all(bytes)?;
        let mut line = Vec::new();
        (&mut self.stream)
            .take(protocol::DESKTOP_REPLY_LIMIT as u64)
            .read_until(b'\n', &mut line)?;
        ensure!(
            line.last() == Some(&b'\n'),
            "Core disconnected or response too large"
        );
        Ok(serde_json::from_slice(&line)?)
    }
}

/// The webview never holds a ticket. Expose only named operations with explicit targets.
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Info,
    Connectors,
    ChangeConnector {
        generation: String,
        epoch: u64,
        source: String,
        revision: String,
        action: String,
    },
    Tick,
    Draft {
        id: i64,
    },
    List,
    Create,
    Inspect {
        id: i64,
        before: Option<usize>,
    },
    Memory,
    Recall {
        query: String,
    },
    ReplaceNote {
        scope: String,
        key: String,
        expected: String,
        text: String,
    },
    Remember {
        text: String,
    },
    Prompt {
        request_id: String,
        generation: String,
        id: i64,
        text: String,
    },
    Session {
        id: i64,
        generation: String,
        command: SessionCommand,
    },
    Cancel {
        generation: String,
        id: i64,
        instance: u64,
    },
    Decide {
        generation: String,
        id: i64,
        instance: u64,
        request_id: u64,
        approved: bool,
    },
}

#[derive(Deserialize, serde::Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum SessionCommand {
    Options,
    Edit {
        action: String,
        value: String,
    },
    Configure {
        key: String,
        value: String,
        provider: Option<String>,
    },
    Execution,
    Strategy {
        strategy: String,
    },
    Resolve {
        view_id: String,
        revision: u64,
        decision: String,
    },
    Enqueue {
        request_id: String,
        text: String,
    },
    Queue {
        expected: Vec<String>,
        items: Vec<String>,
        revision: u64,
    },
    Answer {
        request_id: u64,
        answer: String,
        #[serde(skip_serializing)]
        instance: u64,
    },
}

impl Desktop {
    pub fn execute(&mut self, action: Action) -> Result<Value> {
        use Action::*;
        if self.disconnected {
            // Reconnect only on a fresh read. Never replay unacknowledged mutations.
            ensure!(
                matches!(
                    action,
                    Info | Connectors | Tick | List | Inspect { .. } | Memory
                ),
                "Refresh after disconnection"
            );
            let root = self
                .workspace
                .clone()
                .ok_or_else(|| anyhow::anyhow!("Pilot disconnected"))?;
            *self = Self::open(&root, self.stable)?;
        }
        let request = match action {
            Info => json!({"op":"info"}),
            Connectors => json!({"op":"connectors"}),
            ChangeConnector {
                generation,
                epoch,
                source,
                revision,
                action,
            } => {
                json!({"op":"change_connector","generation":generation,"epoch":epoch,"source":source,"revision":revision,"action":action})
            }
            Draft { id } => json!({"op":"draft","id":id}),
            Tick => json!({"op":"tick"}),
            List => json!({"op":"list"}),
            Create => json!({"op":"create"}),
            Inspect { id, before } => json!({"op":"inspect","id":id,"before":before}),
            Memory => json!({"op":"memory"}),
            Recall { query } => json!({"op":"recall","query":query}),
            ReplaceNote {
                scope,
                key,
                expected,
                text,
            } => {
                json!({"op":"replace_note","scope":scope,"key":key,"expected":expected,"text":text})
            }
            Remember { text } => json!({"op":"remember","text":text}),
            Prompt {
                request_id,
                id,
                text,
                generation,
            } => {
                ensure!(!text.trim().is_empty(), "Empty prompt");
                let view = self.request(&json!({"op":"attach","id":id}))?;
                ensure!(
                    view["generation"] == generation,
                    "Core restarted; refresh before submitting"
                );
                json!({"op":"prompt","text":text,"request_id":request_id})
            }
            Session {
                id,
                generation,
                command,
            } => {
                let view = self.request(&json!({"op":"attach","id":id}))?;
                ensure!(
                    view["generation"] == generation,
                    "Core restarted; refresh the session"
                );
                if let SessionCommand::Answer { instance, .. } = &command {
                    ensure!(view["instance"] == *instance, "Session instance changed");
                }
                serde_json::to_value(command)?
            }
            Cancel {
                id,
                instance,
                generation,
            } => {
                self.bind_live(id, instance, &generation)?;
                json!({"op":"cancel"})
            }
            Decide {
                generation,
                id,
                instance,
                request_id,
                approved,
            } => {
                self.bind_live(id, instance, &generation)?;
                json!({"op":"decide","request_id":request_id,"approved":approved})
            }
        };
        self.request(&request)
    }
    // Native-only channel. Never accept a webview-supplied tool payload or result.
    pub fn device_prompt(
        &mut self,
        id: i64,
        generation: &str,
        text: &str,
        request_id: &str,
    ) -> Result<Value> {
        let view = self.request(&json!({"op":"attach","id":id}))?;
        ensure!(view["generation"] == generation, "Core restarted");
        self.stream
            .get_ref()
            .set_read_timeout(Some(Duration::from_secs(1)))?;
        self.stream
            .get_ref()
            .set_write_timeout(Some(Duration::from_secs(1)))?;
        self.request(&json!({"op":"device_prompt","text":text,"request_id":request_id}))
    }
    pub fn device_poll(&mut self, claim: Option<u64>) -> Result<Value> {
        self.request(&json!({"op":"device_poll","claim":claim}))
    }
    /// Only the dedicated window driver waits, and only when no validated
    /// action or reply can be contending for this connection.
    pub fn device_wait(&mut self) -> Result<Value> {
        self.request(&json!({"op":"device_poll","claim":null,"wait":true}))
    }

    pub fn device_check(&mut self, request: u64) -> Result<bool> {
        Ok(self.request(&json!({"op":"device_check","request":request}))? == true)
    }

    /// Validate the PNG first. A slow decode must never publish a receipt
    /// that the native side has already abandoned on its one-second timeout.
    pub fn device_stage(&mut self, request: u64, digest: &str) -> Result<Value> {
        self.stream
            .get_ref()
            .set_read_timeout(Some(Duration::from_secs(8)))?;
        let result = self.request(&json!({"op":"device_stage","request":request,"digest":digest}));
        self.stream
            .get_ref()
            .set_read_timeout(Some(Duration::from_secs(1)))?;
        result
    }

    pub fn device_chunk(&mut self, request: u64, offset: usize, data: String) -> Result<Value> {
        self.request(&json!({"op":"device_chunk","request":request,"offset":offset,"data":data}))
    }
    pub fn device_reply(
        &mut self,
        request: u64,
        result: Result<String, String>,
        digest: Option<String>,
    ) -> Result<Value> {
        // A valid page or UI tree can exceed one frame after JSON escaping.
        // Keep even six-byte escapes below LINE_LIMIT and never split a scalar.
        let mut offset = 0;
        let mut remaining = result.as_deref().unwrap_or_default();
        const PART: usize = 8 * 1024;
        while remaining.len() > PART {
            let (piece, tail) = remaining.split_at(remaining.floor_char_boundary(PART));
            let ack = self.request(&json!({"op":"device_reply","request":request,
                "result":{"Ok":piece},"offset":offset,"more":true}))?;
            if ack["discard"] == true {
                return Ok(ack);
            }
            ensure!(ack == true, "Invalid device chunk acknowledgement");
            offset += piece.len();
            remaining = tail;
        }
        let result = match result.as_ref() {
            Ok(_) => Ok(remaining),
            Err(msg) if msg.len() > PART => {
                Err("Device error too large. Verify the action before retrying.")
            }
            Err(msg) => Err(msg.as_str()),
        };
        self.request(
            &json!({"op":"device_reply","request":request,"offset":offset,
            "result":result,"digest":digest}),
        )
    }
    fn bind_live(&mut self, id: i64, instance: u64, generation: &str) -> Result<()> {
        let view = self.request(&json!({"op":"attach","id":id}))?;
        ensure!(
            view["instance"] == instance && view["generation"] == generation,
            "Session instance changed"
        );
        Ok(())
    }
}

#[cfg(all(test, unix))]
#[test]
fn delayed_png_validation_does_not_time_out_or_acknowledge_the_next_call() {
    let (client, peer) = LocalStream::pair().unwrap();
    for socket in [&client, &peer] {
        socket
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_secs(1)))
            .unwrap();
    }
    let mut desktop = Desktop {
        stream: BufReader::new(client),
        workspace: None,
        stable: false,
        disconnected: false,
    };
    let server = std::thread::spawn(move || {
        let mut peer = BufReader::new(peer);
        for (op, id, reply) in [
            ("device_stage", 11, json!(true)),
            ("device_reply", 11, json!({"discard":true})),
            ("device_check", 12, json!(false)),
            ("device_check", 13, json!(true)),
        ] {
            let mut line = String::new();
            peer.read_line(&mut line).unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(request["op"], op);
            assert_eq!(request["request"], id);
            if op == "device_stage" {
                std::thread::sleep(Duration::from_millis(1150));
            }
            if op == "device_reply" {
                assert_eq!(request["more"], true);
            }
            writeln!(peer.get_mut(), "{}", json!({"result":reply})).unwrap();
        }
    });
    assert_eq!(desktop.device_stage(11, "digest").unwrap(), true);
    assert_eq!(
        desktop.stream.get_ref().read_timeout().unwrap(),
        Some(Duration::from_secs(1))
    );
    let ack = desktop
        .device_reply(11, Ok("x".repeat(32768)), Some("digest".into()))
        .unwrap();
    assert_eq!(ack["discard"], true);
    assert!(!desktop.device_check(12).unwrap());
    assert!(desktop.device_check(13).unwrap());
    server.join().unwrap();
}

#[cfg(all(test, unix))]
#[test]
fn device_replies_preserve_utf8_offsets_and_stay_within_the_escaped_wire_budget() {
    let (client, peer) = LocalStream::pair().unwrap();
    for socket in [&client, &peer] {
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
    }
    let mut desktop = Desktop {
        stream: BufReader::new(client),
        workspace: None,
        stable: false,
        disconnected: false,
    };
    let read = std::thread::spawn(move || {
        let mut peer = BufReader::new(peer);
        let mut output = String::new();
        for expected in [7, 8] {
            loop {
                let mut line = String::new();
                let bytes = peer.read_line(&mut line).unwrap();
                assert!((1..=protocol::LINE_LIMIT).contains(&bytes));
                let frame: Value = serde_json::from_str(&line).unwrap();
                assert_eq!(frame["op"], "device_reply");
                assert_eq!(frame["request"], expected);
                let more = frame["more"] == true;
                if expected == 7 {
                    assert_eq!(frame["offset"], output.len());
                    let chunk = frame["result"]["Ok"].as_str().unwrap();
                    assert!(!chunk.is_empty());
                    output.push_str(chunk);
                    assert_eq!(
                        frame["digest"],
                        if more { Value::Null } else { json!("final") }
                    );
                } else {
                    assert_eq!(frame["offset"], 0);
                    assert!(
                        !more
                            && frame["result"]["Err"]
                                .as_str()
                                .unwrap()
                                .contains("too large")
                    );
                }
                peer.get_mut().write_all(b"{\"result\":true}\n").unwrap();
                if !more {
                    break;
                }
            }
        }
        output
    });
    // A multi-byte scalar crosses the first boundary, and a control character
    // consumes six bytes when escaped. Exercise both at the full result limit.
    let mut text = "\0".repeat(8191) + "按钮🖥";
    text.push_str(&"\u{1f}".repeat(512 * 1024 - text.len()));
    desktop
        .device_reply(7, Ok(text.clone()), Some("final".into()))
        .unwrap();
    desktop
        .device_reply(8, Err("x".repeat(100_000)), None)
        .unwrap();
    assert_eq!(read.join().unwrap(), text);
}
