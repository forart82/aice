use std::net::IpAddr;
use std::path::PathBuf;

use aice_governance::resolve_aice_home;

pub const DEFAULT_HOST: &str = "127.0.0.1";
pub const DEFAULT_PORT: u16 = 3131;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorConfig {
    pub host: String,
    pub port: u16,
    pub allow_non_loopback: bool,
    pub telemetry_dir: PathBuf,
    pub transcripts_dir: Option<PathBuf>,
}

impl MonitorConfig {
    pub fn bind_addr(&self) -> String {
        if self.host.contains(':') && !self.host.starts_with('[') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    pub fn from_env_and_args<I>(args: I) -> Result<Option<Self>, String>
    where
        I: IntoIterator<Item = String>,
    {
        Self::from_env_and_args_with(args, &|k| std::env::var(k).ok().filter(|v| !v.trim().is_empty()))
    }

    pub fn from_env_and_args_with<I>(
        args: I,
        env_fn: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Option<Self>, String>
    where
        I: IntoIterator<Item = String>,
    {
        let mut host = env_fn("AICE_MONITOR_HOST").unwrap_or_else(|| DEFAULT_HOST.to_string());
        let mut port = match env_fn("AICE_MONITOR_PORT") {
            Some(raw) => parse_port(&raw, "AICE_MONITOR_PORT")?,
            None => DEFAULT_PORT,
        };
        let mut allow_non_loopback = matches!(
            env_fn("AICE_MONITOR_ALLOW_NON_LOOPBACK").as_deref(),
            Some("1") | Some("true") | Some("TRUE") | Some("yes")
        );
        let mut telemetry_dir = resolve_default_telemetry_dir(env_fn);
        let mut transcripts_dir = env_fn("AICE_TRANSCRIPTS_DIR").map(PathBuf::from);

        let mut iter = args.into_iter();
        while let Some(arg) = iter.next() {
            match arg.as_str() {
                "-h" | "--help" => return Ok(None),
                "-V" | "--version" => {
                    println!("aice-monitor {}", env!("CARGO_PKG_VERSION"));
                    return Ok(None);
                }
                "--host" => {
                    host = take_value(&mut iter, "--host")?;
                }
                "--port" => {
                    let raw = take_value(&mut iter, "--port")?;
                    port = parse_port(&raw, "--port")?;
                }
                "--telemetry-dir" => {
                    telemetry_dir = PathBuf::from(take_value(&mut iter, "--telemetry-dir")?);
                }
                "--transcripts-dir" => {
                    transcripts_dir = Some(PathBuf::from(take_value(&mut iter, "--transcripts-dir")?));
                }
                "--allow-non-loopback" => {
                    allow_non_loopback = true;
                }
                other if other.starts_with("--host=") => {
                    host = other["--host=".len()..].to_string();
                }
                other if other.starts_with("--port=") => {
                    port = parse_port(&other["--port=".len()..], "--port")?;
                }
                other if other.starts_with("--telemetry-dir=") => {
                    telemetry_dir = PathBuf::from(&other["--telemetry-dir=".len()..]);
                }
                other if other.starts_with("--transcripts-dir=") => {
                    transcripts_dir = Some(PathBuf::from(&other["--transcripts-dir=".len()..]));
                }
                unknown => return Err(format!("unknown argument: {unknown}")),
            }
        }

        let cfg = Self {
            host: host.trim().to_string(),
            port,
            allow_non_loopback,
            telemetry_dir,
            transcripts_dir,
        };
        cfg.validate()?;
        Ok(Some(cfg))
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.host.is_empty() {
            return Err("host cannot be empty".to_string());
        }
        if !self.allow_non_loopback && !is_loopback_host(&self.host) {
            return Err(format!(
                "refusing to bind non-loopback host '{}' without --allow-non-loopback",
                self.host
            ));
        }
        Ok(())
    }
}

pub fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim();
    let unbracketed = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    if unbracketed.eq_ignore_ascii_case("localhost") {
        return true;
    }
    unbracketed
        .parse::<IpAddr>()
        .map(|ip| ip.is_loopback())
        .unwrap_or(false)
}

pub fn usage_text() -> &'static str {
    "Usage: aice-monitor [OPTIONS]\n\
     \n\
     Options:\n\
       --host <HOST>              Bind address (default: 127.0.0.1; loopback only)\n\
       --port <PORT>              Bind port (default: 3131, env: AICE_MONITOR_PORT)\n\
       --telemetry-dir <PATH>     Override telemetry dir (env: AICE_TELEMETRY_DIR)\n\
       --transcripts-dir <PATH>   Override transcripts dir (env: AICE_TRANSCRIPTS_DIR)\n\
       --allow-non-loopback       Explicitly permit binding a non-loopback host\n\
       -h, --help                 Show this help message\n\
       -V, --version              Show version\n"
}

fn take_value<I: Iterator<Item = String>>(iter: &mut I, flag: &str) -> Result<String, String> {
    let val = iter
        .next()
        .ok_or_else(|| format!("missing value for {flag}"))?;
    if val.is_empty() {
        return Err(format!("empty value for {flag}"));
    }
    Ok(val)
}

fn parse_port(raw: &str, label: &str) -> Result<u16, String> {
    raw.trim()
        .parse::<u16>()
        .map_err(|_| format!("invalid port for {label}: '{raw}'"))
}

fn resolve_default_telemetry_dir(env_fn: &dyn Fn(&str) -> Option<String>) -> PathBuf {
    if let Some(dir) = env_fn("AICE_TELEMETRY_DIR") {
        return PathBuf::from(dir);
    }
    if let Some(home) = env_fn("AICE_HOME") {
        return PathBuf::from(home).join("telemetry");
    }
    if let Some(home) = env_fn("HOME") {
        return PathBuf::from(home).join(".aice").join("telemetry");
    }
    resolve_aice_home().join("telemetry")
}
