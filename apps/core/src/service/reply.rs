//! Enforce the receiving client's limit, including metadata and the newline,
//! before writing any part of a frame. A failed one-shot read must not break
//! a persistent subscription or desynchronize the next diagnostic request.
use super::*;
use husk_ipc::protocol::{DESKTOP_REPLY_LIMIT, WINDOW_REPLY_LIMIT};
use std::io::{self, Write};

pub(super) enum Channel {
    Desktop,
    Window,
    Events,
}

struct Line {
    bytes: Vec<u8>,
    limit: usize,
}

impl Write for Line {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.bytes.len() + data.len() >= self.limit {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.bytes.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Channel {
    fn encode(&self, value: &Value, limit: usize) -> Result<Vec<u8>> {
        let mut line = Line {
            bytes: Vec::new(),
            limit,
        };
        if let Err(error) = serde_json::to_writer(&mut line, value) {
            if error.io_error_kind() != Some(io::ErrorKind::FileTooLarge) {
                return Err(error.into());
            }
            // A single atomic tool group may exceed the page target. Never
            // return a partial result or imply that a mutation did not run.
            line.bytes.clear();
            let fallback = match self {
                Self::Events => json!({"control":"resync"}),
                _ => {
                    json!({"code":"outcome_unknown","error":"内容过大，无法完整显示。请先核对会话记录。"})
                }
            };
            serde_json::to_writer(&mut line, &fallback)?;
        }
        line.bytes.push(b'\n');
        Ok(line.bytes)
    }

    pub(super) async fn send(&self, input: &mut BufReader<Stream>, value: Value) -> Result<()> {
        let limit = match self {
            Self::Desktop => DESKTOP_REPLY_LIMIT,
            Self::Window | Self::Events => WINDOW_REPLY_LIMIT,
        };
        let bytes = self.encode(&value, limit)?;
        timeout(Duration::from_secs(5), input.get_mut().write_all(&bytes)).await??;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reply_limit_counts_the_envelope_escapes_and_line_ending() {
        let value = json!({"result": "\n好".repeat(100), "selection":{"active":1}});
        let mut expected = serde_json::to_vec(&value).unwrap();
        expected.push(b'\n');
        for channel in [Channel::Desktop, Channel::Window, Channel::Events] {
            assert_eq!(channel.encode(&value, expected.len()).unwrap(), expected);
            let short = channel.encode(&value, expected.len() - 1).unwrap();
            assert!(short.len() < expected.len());
            assert_eq!(short.last(), Some(&b'\n'));
            let decoded: Value = serde_json::from_slice(&short).unwrap();
            match channel {
                Channel::Events => assert_eq!(decoded, json!({"control":"resync"})),
                _ => {
                    assert!(decoded["error"].as_str().unwrap().contains("无法完整显示"));
                    assert_eq!(decoded["code"], "outcome_unknown");
                }
            }
        }
    }
}
