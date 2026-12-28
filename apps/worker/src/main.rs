fn main() {
    // Reject launches from old hosts expecting native workspace access.
    if std::env::args_os().nth(1).as_deref() != Some(std::ffi::OsStr::new("--tools-only"))
        || agent_code_mode::tools_only_worker_main().is_err()
    {
        std::process::exit(1);
    }
}
