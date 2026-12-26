// Prevents an extra console window on Windows in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#![forbid(unsafe_code)]

fn main() -> std::process::ExitCode {
    // Started through a link named `knowzip` (Settings > Command line): act as the command line tool.
    if knowzip_desktop::cli_install::started_as_command(std::env::args_os().next().as_deref()) {
        return knowzip_cli::main();
    }
    knowzip_desktop::run();
    std::process::ExitCode::SUCCESS
}
