#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // This portable build must never run the upstream installer's operations.
    #[cfg(windows)]
    {
        let portable = std::env::current_exe()
            .ok()
            .is_some_and(|path| path.with_file_name("portable.flag").is_file());
        let arg = std::env::args_os().nth(1);
        match arg.as_deref().and_then(std::ffi::OsStr::to_str) {
            Some("--purge-user-data" | "--register-cli-path" | "--unregister-cli-path") => {
                std::process::exit(2);
            }
            _ if !portable => std::process::exit(3),
            Some("--check-portable") => return,
            _ => {}
        }
    }
    sotto_lib::run();
}
