mod format;
mod home;
mod offline;
mod service;

fn main() -> anyhow::Result<()> {
    use husk_ipc::protocol::{BUILD, FORMAT, VERSION};
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    // Release smoke checks run inside the package, with no profile side effects.
    if args.len() == 1 {
        match args[0].to_str() {
            Some("--version" | "-V") => {
                println!("husk-core {BUILD}");
                return Ok(());
            }
            Some("--help" | "-h") => {
                println!(
                    "Husk Core {BUILD} (protocol {VERSION}, storage {FORMAT})
husk-core --managed [--editor-mcp]
husk-core --config-dir DIR
husk-core --migrate-home | --migrate-legacy | --init-empty
husk-core --backup DIR | --restore DIR
husk-core --snapshot-legacy OLD_DATA [OLD_CONFIG] DIR

Close clients and stop the owner before offline maintenance.
Snapshots may contain private settings and credentials."
                );
                return Ok(());
            }
            _ => {}
        }
    }
    husk_llm::factory::set_client_user_agent(format!("husk/{BUILD}"));
    match args.first().and_then(|arg| arg.to_str()) {
        Some(
            "--backup" | "--restore" | "--snapshot-legacy" | "--init-empty" | "--migrate-legacy"
            | "--migrate-home",
        ) => offline::run(&args),
        _ => service::run(),
    }
}
