use std::io::ErrorKind;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use crate::api::MonitorContext;
use crate::http::read_request;
use crate::router::route_request;

const WORKER_COUNT: usize = 16;
const QUEUE_CAPACITY: usize = 64;
const SOCKET_TIMEOUT: Duration = Duration::from_secs(10);
const WAKE_CONNECT_TIMEOUT: Duration = Duration::from_millis(250);

#[derive(Clone, Debug)]
pub struct ShutdownHandle {
    flag: Arc<AtomicBool>,
    bound_addr: SocketAddr,
}

impl ShutdownHandle {
    pub fn new(flag: Arc<AtomicBool>, bound_addr: SocketAddr) -> Self {
        Self { flag, bound_addr }
    }

    pub fn flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.flag)
    }

    pub fn bound_addr(&self) -> SocketAddr {
        self.bound_addr
    }

    pub fn is_requested(&self) -> bool {
        self.flag.load(Ordering::Acquire)
    }

    pub fn trigger(&self) {
        trigger_shutdown(&self.flag, self.bound_addr);
    }
}

pub fn trigger_shutdown(shutdown: &AtomicBool, bound_addr: SocketAddr) {
    shutdown.store(true, Ordering::Release);
    wake_listener(bound_addr);
}

pub fn wake_listener(bound_addr: SocketAddr) {
    let target = match bound_addr {
        SocketAddr::V4(v4) if v4.ip().is_unspecified() => {
            SocketAddr::from(([127, 0, 0, 1], v4.port()))
        }
        SocketAddr::V6(v6) if v6.ip().is_unspecified() => {
            SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, 1], v6.port()))
        }
        other => other,
    };
    let _ = TcpStream::connect_timeout(&target, WAKE_CONNECT_TIMEOUT);
}

pub fn spawn_cache_warmup(
    ctx: Arc<MonitorContext>,
    shutdown: Arc<AtomicBool>,
) -> Option<thread::JoinHandle<()>> {
    thread::Builder::new()
        .name("aice-warmup".to_string())
        .spawn(move || {
            if !shutdown.load(Ordering::Acquire) {
                ctx.warm_cache();
            }
            if !shutdown.load(Ordering::Acquire) {
                ctx.run_transcript_backfill(&shutdown);
            }
        })
        .ok()
}

pub fn run_server(
    listener: TcpListener,
    ctx: Arc<MonitorContext>,
    shutdown: Arc<AtomicBool>,
) -> std::io::Result<()> {
    listener.set_nonblocking(false)?;
    // Detach read-only warmup thread so graceful shutdown / SIGTERM never stalls waiting for warmup.
    drop(spawn_cache_warmup(Arc::clone(&ctx), Arc::clone(&shutdown)));

    let (tx, rx) = mpsc::sync_channel::<TcpStream>(QUEUE_CAPACITY);
    let rx = Arc::new(Mutex::new(rx));

    let mut handles = Vec::with_capacity(WORKER_COUNT);
    for _ in 0..WORKER_COUNT {
        let rx_cloned = Arc::clone(&rx);
        let ctx_cloned = Arc::clone(&ctx);
        let handle = thread::spawn(move || {
            loop {
                let stream = {
                    let guard = match rx_cloned.lock() {
                        Ok(g) => g,
                        Err(_) => break,
                    };
                    guard.recv()
                };
                let Ok(stream) = stream else {
                    break;
                };
                handle_connection(stream, &ctx_cloned);
            }
        });
        handles.push(handle);
    }

    while !shutdown.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((stream, _)) => {
                if shutdown.load(Ordering::Acquire) {
                    drop(stream);
                    break;
                }
                if tx.try_send(stream).is_err() {
                    // Queue full: drop immediately to bound memory and latency.
                }
            }
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(_) if shutdown.load(Ordering::Acquire) => break,
            Err(err) => return Err(err),
        }
    }

    drop(tx);
    for handle in handles {
        let _ = handle.join();
    }
    Ok(())
}

fn handle_connection(mut stream: TcpStream, ctx: &MonitorContext) {
    let _ = stream.set_read_timeout(Some(SOCKET_TIMEOUT));
    let _ = stream.set_write_timeout(Some(SOCKET_TIMEOUT));
    let enforce_loopback = !ctx.config.allow_non_loopback;

    let (resp, head_only) = match read_request(&mut stream, enforce_loopback) {
        Ok(req) => {
            let is_head = req.method == "HEAD";
            let res = route_request(&req, ctx);
            (res, is_head)
        }
        Err(err_resp) => (err_resp, false),
    };
    let _ = resp.write_to(&mut stream, head_only);
}
