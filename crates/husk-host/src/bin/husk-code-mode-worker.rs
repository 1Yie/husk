fn main() {
    let run = if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--tools-only"))
    {
        agent_code_mode::tools_only_worker_main
    } else {
        agent_code_mode::worker_main
    };
    if run().is_err() {
        std::process::exit(1);
    }
}
