//! Local background service. It listens only on a private Unix socket, never on a network port.
//! One JSON request per line, one JSON response per line.
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    time::Duration,
};

use openpeak_core::{
    api::Engine,
    error::{Code, Error, Result, err},
    vault::{hex, private_dir, random, write_private},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader as AsyncReader},
    net::UnixListener,
    sync::Semaphore,
    time::Instant,
};

pub const API: u32 = 1;
const MAX_REQUEST: u64 = 1024 * 1024;
const MAX_CLIENTS: usize = 16;

#[derive(Serialize, Deserialize)]
pub struct Request {
    pub api: u32,
    pub token: String,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Response {
    Ok(Value),
    Error(Error),
}

fn run_dir(home: &Path) -> PathBuf {
    home.join("run")
}

/// Compares without revealing, through timing, how much of a guess was right.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

/// Serves until a signal arrives, or until `idle` passes with no request and no running import.
pub async fn serve(home: PathBuf, idle: Duration) -> Result<()> {
    let dir = run_dir(&home);
    private_dir(&dir)?;
    // The lock lasts as long as this file is open, so a crash cannot leave it behind.
    let lock = fs::File::create(dir.join("lock"))?;
    // SAFETY: flock on a descriptor we own.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return err(Code::Conflict, "OpenPeak is already running");
    }
    let engine = Arc::new(Engine::new(home)?);
    let token: Arc<str> = hex(&random::<32>()).into();
    let socket = dir.join("openpeak.sock");
    let _ = fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket)?;
    // Written last: once the token exists, the service is ready.
    write_private(&dir.join("token"), token.as_bytes())?;

    // SAFETY: getuid has no preconditions.
    let me = unsafe { libc::getuid() };
    let slots = Arc::new(Semaphore::new(MAX_CLIENTS));
    let last = Arc::new(std::sync::Mutex::new(Instant::now()));
    let mut stop = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    loop {
        let until = *last.lock().unwrap_or_else(|e| e.into_inner()) + idle;
        tokio::select! {
            c = listener.accept() => {
                let Ok((stream, _)) = c else { continue };
                if !stream.peer_cred().is_ok_and(|c| c.uid() == me) {
                    continue;
                }
                let Ok(slot) = slots.clone().try_acquire_owned() else { continue };
                let (engine, token, last) = (engine.clone(), token.clone(), last.clone());
                tokio::spawn(async move {
                    let _slot = slot;
                    let _ = client(stream, engine, &token, &last).await;
                });
            }
            _ = tokio::signal::ctrl_c() => break,
            _ = stop.recv() => break,
            _ = tokio::time::sleep_until(until) => {
                let recent = last.lock().unwrap_or_else(|e| e.into_inner()).elapsed() < idle;
                if !recent && !engine.busy() {
                    break;
                }
                if !recent {
                    *last.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
                }
            }
        }
    }
    engine.lock();
    let _ = fs::remove_file(dir.join("token"));
    let _ = fs::remove_file(socket);
    Ok(())
}

async fn client(
    stream: tokio::net::UnixStream,
    engine: Arc<Engine>,
    token: &str,
    last: &std::sync::Mutex<Instant>,
) -> std::io::Result<()> {
    let (r, mut w) = stream.into_split();
    let mut r = AsyncReader::new(r);
    loop {
        let mut line = vec![];
        if (&mut r).take(MAX_REQUEST).read_until(b'\n', &mut line).await? == 0 {
            return Ok(());
        }
        let complete = line.last() == Some(&b'\n');
        let (result, keep) = match serde_json::from_slice::<Request>(&line) {
            _ if !complete => (err(Code::InvalidInput, "The request is incomplete or too large"), false),
            Err(_) => (err(Code::InvalidInput, "The request is not valid"), false),
            Ok(q) if !same(&q.token, token) => (err(Code::Unauthorized, "Not authorized"), false),
            Ok(q) if q.api != API => (
                err(Code::UnsupportedCapability, "This client and service are different versions"),
                false,
            ),
            Ok(q) => {
                *last.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
                let engine = engine.clone();
                let r = tokio::task::spawn_blocking(move || engine.call(&q.method, q.params)).await;
                (
                    r.unwrap_or_else(|_| err(Code::Internal, "The request failed unexpectedly")),
                    true,
                )
            }
        };
        let response = match result {
            Ok(v) => Response::Ok(v),
            Err(e) => Response::Error(e),
        };
        let mut out = serde_json::to_vec(&response)?;
        out.push(b'\n');
        w.write_all(&out).await?;
        if !keep {
            return Ok(());
        }
    }
}

/// Blocking client used by the CLI and the desktop app's native side.
pub struct Client {
    stream: BufReader<UnixStream>,
    token: String,
}

impl Client {
    pub fn connect(home: &Path) -> Result<Client> {
        let dir = run_dir(home);
        let token = fs::read_to_string(dir.join("token"))?;
        let stream = UnixStream::connect(dir.join("openpeak.sock"))?;
        Ok(Client {
            stream: BufReader::new(stream),
            token,
        })
    }

    /// Connects, starting `program daemon` first if the service is not running.
    pub fn connect_or_start(home: &Path, program: &Path) -> Result<Client> {
        if let Ok(c) = Self::connect(home) {
            return Ok(c);
        }
        let mut child = Command::new(program)
            .arg("daemon")
            .env("OPENPEAK_HOME", home)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        for _ in 0..100 {
            std::thread::sleep(Duration::from_millis(50));
            if let Ok(c) = Self::connect(home) {
                // Collects the exit status later, so the service never lingers as a zombie process.
                std::thread::spawn(move || child.wait());
                return Ok(c);
            }
        }
        err(Code::Timeout, "The OpenPeak service did not start")
    }

    pub fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        let q = Request {
            api: API,
            token: self.token.clone(),
            method: method.into(),
            params,
        };
        let mut line = serde_json::to_vec(&q)?;
        line.push(b'\n');
        self.stream.get_mut().write_all(&line)?;
        let mut reply = String::new();
        if self.stream.read_line(&mut reply)? == 0 {
            return err(Code::Internal, "The OpenPeak service closed the connection");
        }
        match serde_json::from_str(&reply)? {
            Response::Ok(v) => Ok(v),
            Response::Error(e) => Err(e),
        }
    }
}
