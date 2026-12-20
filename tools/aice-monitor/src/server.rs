use std::io::ErrorKind;
use std::net::{TcpListener, TcpStream};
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

pub fn run_server(
    listener: TcpListener,
    ctx: Arc<MonitorContext>,
    shutdown: Arc<AtomicBool>,
) -> std::io::Result<()> {
    listener.set_nonblocking(true)?;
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

    while !shutdown.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, _)) => {
                let _ = stream.set_nonblocking(false);
                if tx.try_send(stream).is_err() {
                    // Queue full: drop immediately to bound memory and latency.
                }
            }
            Err(err) if err.kind() == ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(20));
            }
            Err(_) if shutdown.load(Ordering::Relaxed) => break,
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
