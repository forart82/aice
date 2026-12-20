use std::net::TcpListener;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use aice_monitor::api::MonitorContext;
use aice_monitor::config::{MonitorConfig, usage_text};
use aice_monitor::server::run_server;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        print!("{}", usage_text());
        return ExitCode::SUCCESS;
    }

    let config = match MonitorConfig::from_env_and_args(args) {
        Ok(Some(cfg)) => cfg,
        Ok(None) => return ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("aice-monitor error: {err}");
            return ExitCode::from(2);
        }
    };

    let addr = config.bind_addr();
    let listener = match TcpListener::bind(&addr) {
        Ok(l) => l,
        Err(err) => {
            eprintln!("aice-monitor failed to bind {addr}: {err}");
            return ExitCode::from(1);
        }
    };
    let bound = listener
        .local_addr()
        .map(|a| a.to_string())
        .unwrap_or_else(|_| addr.clone());

    eprintln!(
        "aice-monitor {} listening on http://{} (telemetryDir={})",
        env!("CARGO_PKG_VERSION"),
        bound,
        config.telemetry_dir.display()
    );

    let ctx = Arc::new(MonitorContext::new(config, bound));
    let shutdown = Arc::new(AtomicBool::new(false));
    if let Err(err) = run_server(listener, ctx, shutdown) {
        eprintln!("aice-monitor server error: {err}");
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}
