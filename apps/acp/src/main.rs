//! Thin stdio adapter. Only husk-core links the model engine and storage.
use anyhow::{ensure, Context};
use husk_ipc::managed;
use std::path::PathBuf;

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let mut workspace = None;
    let mut config = None;
    let mut grants = None;
    let mut ticket = None;
    let mut stable = false;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--help" | "-h") => {
                println!("husk-acp [--workspace DIR | --core-workspace DIR] [--config-dir DIR] [--mcp-config FILE]\nhusk-acp --connect-stable DIR | --core-ticket FILE\nACP v1 over stdio through Husk Core. Workspace defaults to the launch directory.");
                return Ok(());
            }
            Some("--version" | "-V") => {
                println!("husk-acp {}", husk_ipc::protocol::BUILD);
                return Ok(());
            }
            Some("--workspace" | "--core-workspace" | "--connect-stable")
                if workspace.is_none() =>
            {
                stable = arg == "--connect-stable";
                workspace = Some(PathBuf::from(args.next().context("Missing workspace")?));
            }
            Some("--config-dir") if config.is_none() => {
                config = Some(PathBuf::from(
                    args.next().context("Missing config directory")?,
                ))
            }
            Some("--mcp-config") if grants.is_none() => {
                grants = Some(PathBuf::from(
                    args.next().context("Missing MCP grants file")?,
                ))
            }
            Some("--core-ticket") if ticket.is_none() => {
                ticket = Some(PathBuf::from(args.next().context("Missing ticket")?))
            }
            _ => anyhow::bail!("Unknown or duplicate argument. Run husk-acp --help"),
        }
    }
    if let Some(path) = ticket {
        ensure!(
            workspace.is_none() && config.is_none() && grants.is_none(),
            "Use --core-ticket alone"
        );
        return relay(husk_ipc::editor(&path)?);
    }
    let root = workspace
        .unwrap_or(std::env::current_dir()?)
        .canonicalize()?;
    if stable {
        ensure!(
            config.is_none() && grants.is_none(),
            "Use --connect-stable alone"
        );
        return relay(managed::connect_stable(&root, "editor")?);
    }
    relay(managed::open_editor(
        &root,
        config.as_deref(),
        grants.as_deref(),
    )?)
}

// On Linux io::copy can select splice between a Unix socket and a pipe.
// That path can stall a bidirectional ACP exchange with both peers still
// open. Forward each available chunk immediately, without waiting for EOF.
fn forward(mut input: impl std::io::Read, mut output: impl std::io::Write) -> std::io::Result<()> {
    let mut buffer = [0; 16384];
    loop {
        match input.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(n) => {
                output.write_all(&buffer[..n])?;
                output.flush()?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
}

fn relay(mut stream: husk_ipc::LocalStream) -> anyhow::Result<()> {
    use std::io;

    let mut upstream = stream.try_clone()?;
    // A blocking stdin reader must not pin the runtime when the core goes away.
    std::thread::spawn(move || {
        use std::io::{Read, Write};
        let mut input = io::stdin().lock();
        let mut buffer = [0; 16384];
        loop {
            match input.read(&mut buffer) {
                Ok(n) => {
                    if upstream.write_all(&(n as u32).to_be_bytes()).is_err()
                        || upstream.write_all(&buffer[..n]).is_err()
                        || n == 0
                    {
                        break;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        let _ = upstream.shutdown(std::net::Shutdown::Write);
    });
    forward(&mut stream, io::stdout().lock())?;
    Ok(())
}
