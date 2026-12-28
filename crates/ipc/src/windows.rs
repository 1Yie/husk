//! Current-user-only, local named pipes. No network or TCP fallback.
use super::*;
use std::{
    io,
    os::windows::io::AsRawHandle,
    ptr,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, LazyLock,
    },
    time::Instant,
};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};
use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;

pub use husk_private_fs::read_file;
pub use husk_private_fs::windows::{check_path, private_file, protect_new};

pub fn endpoint(generation: &str) -> PathBuf {
    format!(r"\\.\pipe\husk-core-{generation}").into()
}
static IO: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_io()
        .build()
        .expect("core pipe runtime")
});
#[derive(Clone)]
pub struct Pipe {
    inner: Arc<NamedPipeClient>,
    read_closed: Arc<AtomicBool>,
    write_closed: Arc<AtomicBool>,
    timeout: std::cell::Cell<Option<Duration>>,
    write_timeout: std::cell::Cell<Option<Duration>>,
}
impl Pipe {
    pub fn connect(path: &Path, pid: u32, generation: &str) -> Result<Self> {
        ensure!(
            generation.len() == 32
                && generation.bytes().all(|b| b.is_ascii_hexdigit())
                && path == endpoint(generation),
            "Unexpected pipe endpoint"
        );
        let _guard = IO.enter();
        // A burst of clients can arrive before accept() installs the next
        // instance. Retry only PIPE_BUSY, before sending any credentials.
        let start = Instant::now();
        let client = loop {
            match ClientOptions::new().security_qos_flags(0x10000).open(path) {
                Ok(pipe) => break pipe,
                Err(e)
                    if e.raw_os_error() == Some(231)
                        && start.elapsed() < Duration::from_secs(4) =>
                {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => return Err(e.into()),
            }
        };
        let mut server = 0;
        // SAFETY: client owns this pipe handle for the duration of the call.
        ensure!(
            unsafe { GetNamedPipeServerProcessId(client.as_raw_handle(), &mut server) } != 0
                && server == pid,
            "Wrong named pipe server"
        );
        Ok(Self {
            inner: Arc::new(client),
            read_closed: Default::default(),
            write_closed: Default::default(),
            timeout: std::cell::Cell::new(None),
            write_timeout: std::cell::Cell::new(Some(Duration::from_secs(5))),
        })
    }
    pub fn set_read_timeout(&self, t: Option<Duration>) -> io::Result<()> {
        self.timeout.set(t);
        Ok(())
    }
    pub fn set_write_timeout(&self, t: Option<Duration>) -> io::Result<()> {
        self.write_timeout.set(t);
        Ok(())
    }
    pub fn try_clone(&self) -> io::Result<Self> {
        Ok(self.clone())
    }
    pub fn shutdown(&self, direction: std::net::Shutdown) -> io::Result<()> {
        if direction != std::net::Shutdown::Write {
            self.read_closed.store(true, Ordering::Release);
        }
        if direction != std::net::Shutdown::Read {
            self.write_closed.store(true, Ordering::Release);
        }
        Ok(())
    }
    fn wait(
        &self,
        closed: &AtomicBool,
        timeout: Option<Duration>,
        mut f: impl FnMut() -> io::Result<usize>,
    ) -> io::Result<usize> {
        let start = Instant::now();
        loop {
            if closed.load(Ordering::Acquire) {
                return Ok(0);
            }
            match f() {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if timeout.is_some_and(|t| start.elapsed() >= t) {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                    std::thread::sleep(Duration::from_millis(8));
                }
                result => return result,
            }
        }
    }
}
impl Read for Pipe {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.wait(&self.read_closed, self.timeout.get(), || {
            self.inner.try_read(buf)
        }) {
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(0),
            other => other,
        }
    }
}
impl Write for Pipe {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.wait(&self.write_closed, self.write_timeout.get(), || {
            self.inner.try_write(buf)
        })
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Start a trusted NSIS binary suspended, transfer the exclusive file object
/// and only then allow any package changes. File sharing restrictions apply
/// to the file object until the *last* remote handle closes.
pub(super) fn launch_with_fence(command: &std::process::Command, fence: &fs::File) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::{
        Foundation::{CloseHandle, DuplicateHandle, DUPLICATE_SAME_ACCESS},
        System::Threading::{
            CreateProcessW, GetCurrentProcess, ResumeThread, TerminateProcess, CREATE_SUSPENDED,
            PROCESS_INFORMATION, STARTUPINFOW,
        },
    };
    let path = Path::new(command.get_program());
    ensure!(
        path.is_absolute()
            && path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("exe")),
        "Expected an absolute installer executable"
    );
    check_path(path)?;
    let mut program = path.as_os_str().encode_wide().collect::<Vec<_>>();
    ensure!(
        !program.contains(&0) && !program.contains(&34),
        "Invalid installer path"
    );
    let mut line = vec![34];
    line.extend_from_slice(&program);
    line.push(34);
    program.push(0);
    for arg in command.get_args() {
        let arg = arg
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("Invalid installer switch"))?;
        ensure!(
            !arg.is_empty()
                && arg
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'-')),
            "Invalid installer switch"
        );
        line.push(32);
        line.extend(arg.encode_utf16());
    }
    line.push(0);
    let info = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut process = PROCESS_INFORMATION::default();
    // SAFETY: program and writable command line are NUL terminated. The
    // process cannot run before ResumeThread. Both local handles are closed
    // exactly once, including when duplicating the fence fails.
    unsafe {
        if CreateProcessW(
            program.as_ptr(),
            line.as_mut_ptr(),
            ptr::null(),
            ptr::null(),
            0,
            CREATE_SUSPENDED,
            ptr::null(),
            ptr::null(),
            &info,
            &mut process,
        ) == 0
        {
            return Err(io::Error::last_os_error().into());
        }
        let mut remote = ptr::null_mut();
        let transferred = DuplicateHandle(
            GetCurrentProcess(),
            fence.as_raw_handle(),
            process.hProcess,
            &mut remote,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        ) != 0;
        let result = if !transferred || ResumeThread(process.hThread) == u32::MAX {
            let failed = io::Error::last_os_error();
            TerminateProcess(process.hProcess, 1);
            Err(failed.into())
        } else {
            Ok(())
        };
        CloseHandle(process.hThread);
        CloseHandle(process.hProcess);
        result
    }
}
