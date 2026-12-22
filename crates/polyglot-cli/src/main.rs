//! Polyglot CLI binary entrypoint.

#[tokio::main]
async fn main() -> std::process::ExitCode {
    polyglot_cli::init_tracing();
    polyglot_cli::run_from_iter(std::env::args_os()).await
}
