//! The managed owner has no terminal or desktop subscriber. Only admit the
//! dedicated timing target. Provider and SDK logs can contain whole requests.
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};
use tracing_subscriber::{filter::filter_fn, layer::SubscriberExt};

const MAX_BYTES: u64 = 4 * 1024 * 1024;

struct Log {
    path: PathBuf,
    file: File,
    bytes: u64,
}

impl Log {
    fn open(data: &Path) -> anyhow::Result<Self> {
        let dir = data.join("logs");
        husk_private_fs::private_dir(&dir)?;
        let path = dir.join("timing.log");
        let mut options = File::options();
        options.append(true).create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // FILE_FLAG_OPEN_REPARSE_POINT, with the opened handle checked below.
            options.custom_flags(0x00200000);
        }
        let file = options.open(&path)?;
        let bytes = husk_private_fs::check_file(&file)?.len();
        Ok(Self { path, file, bytes })
    }
}

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.bytes + bytes.len() as u64 > MAX_BYTES {
            let next = tempfile::NamedTempFile::new_in(self.path.parent().unwrap())?;
            fs::rename(&self.path, self.path.with_extension("log.1"))?;
            self.file = next.persist_noclobber(&self.path)?;
            self.bytes = 0;
        }
        let written = self.file.write(bytes)?;
        self.bytes += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

fn subscriber(log: Log) -> impl tracing::Subscriber + Send + Sync {
    tracing_subscriber::registry()
        .with(filter_fn(|meta| {
            meta.target() == "husk::timing" && *meta.level() <= tracing::Level::INFO
        }))
        .with(
            tracing_subscriber::fmt::layer()
                .with_target(false)
                .with_ansi(false)
                .with_writer(Mutex::new(log)),
        )
}

pub(super) fn init(data: &Path) {
    // Diagnostics must never prevent the storage owner from starting.
    if let Ok(log) = Log::open(data) {
        let _ = tracing::subscriber::set_global_default(subscriber(log));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timing_is_bounded_and_excludes_unrelated_events_and_spans() {
        let data = tempfile::tempdir().unwrap();
        let mut log = Log::open(data.path()).unwrap();
        log.write_all(b"earlier run").unwrap();
        log.bytes = MAX_BYTES;
        let path = log.path.clone();
        tracing::subscriber::with_default(subscriber(log), || {
            let _unrelated = tracing::info_span!("unrelated", secret = "private").entered();
            tracing::warn!("unrelated warning");
            let _request =
                tracing::info_span!(target: "husk::timing", "request", seq = 7).entered();
            tracing::info!(target: "husk::timing", total_ms = 45, "completed");
        });
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("seq=7") && text.contains("total_ms=45"));
        assert!(!text.contains("unrelated") && !text.contains("private"));
        assert_eq!(
            fs::read(path.with_extension("log.1")).unwrap(),
            b"earlier run"
        );
    }

    #[cfg(unix)]
    #[test]
    fn rejects_redirected_logs() {
        let data = tempfile::tempdir().unwrap();
        let path = Log::open(data.path()).unwrap().path;
        let other = data.path().join("other");
        fs::hard_link(&path, &other).unwrap();
        assert!(Log::open(data.path()).is_err());
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(other, &path).unwrap();
        assert!(Log::open(data.path()).is_err());
    }
}
