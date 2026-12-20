//! One local request per process. Only a verified llama.cpp distribution
//! runs here, with no shell, ambient API keys, TCP listener or prompt files.
use super::{Files, verify};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::{self, File},
    io::{Read, Write},
    net::Shutdown,
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// Keep the active socket independent of the worker lock. Stop can interrupt a
/// blocked read or write immediately, and the worker owner then reaps the child.
#[derive(Default)]
pub(super) struct Cancellation {
    stopped: AtomicBool,
    socket: Mutex<Option<UnixStream>>,
}

impl Cancellation {
    pub(super) fn check(&self) -> std::io::Result<()> {
        if self.stopped.load(Ordering::Acquire) {
            return Err(std::io::Error::other("Local model cancelled"));
        }
        Ok(())
    }

    pub(super) fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        if let Some(stream) = self.socket.lock().unwrap().take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    fn exchange(&self, stream: UnixStream, body: Option<&[u8]>) -> Result<(u16, Vec<u8>)> {
        {
            let mut active = self.socket.lock().unwrap();
            self.check()?;
            *active = Some(stream.try_clone()?);
        }
        let reply = exchange(stream, body);
        self.socket.lock().unwrap().take();
        self.check()?;
        reply
    }
}

struct Cancellable<'a, R>(R, &'a Cancellation);
impl<R: Read> Read for Cancellable<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.1.check()?;
        self.0.read(buf)
    }
}

const SERVER: &str = "llama-server";
const LIBRARIES: &[&str] = &[
    "libllama-server-impl.dylib",
    "libllama-common.1.dylib",
    "libllama.1.dylib",
    "libmtmd.1.dylib",
    "libggml.1.dylib",
    "libggml-base.1.dylib",
    "libggml-blas.1.dylib",
    "libggml-cpu.1.dylib",
    "libggml-metal.1.dylib",
    "libggml-rpc.1.dylib",
];

// The archive contains versioned dylibs and symlinks. Install only the
// regular files needed by this executable under their exact @rpath names.
fn destination(name: &str) -> Option<&'static str> {
    if name == SERVER {
        return Some(SERVER);
    }
    LIBRARIES.iter().copied().find(|alias| {
        if name == *alias {
            return true;
        }
        let Some((prefix, version)) = alias
            .strip_suffix(".1.dylib")
            .zip(name.strip_suffix(".dylib"))
        else {
            return false;
        };
        version
            .strip_prefix(prefix)
            .and_then(|v| v.strip_prefix(".1."))
            .is_some_and(|tail| {
                tail.split('.')
                    .all(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()))
            })
    })
}

fn extract(src: impl Read, dir: &Path) -> Result<()> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(src));
    let mut remaining = 200_000_000u64;
    for entry in archive.entries()? {
        let mut entry = entry?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry.path()?;
        let Some(name) = path
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(destination)
        else {
            continue;
        };
        remaining = remaining
            .checked_sub(entry.size())
            .context("Library archive too large")?;
        let mut file = File::create_new(dir.join(name))?;
        std::io::copy(&mut entry, &mut file)?;
        file.set_permissions(fs::Permissions::from_mode(if name == SERVER {
            0o500
        } else {
            0o400
        }))?;
    }
    ensure!(
        dir.join(SERVER).is_file() && LIBRARIES.iter().all(|name| dir.join(name).is_file()),
        "The model runtime is incomplete. Download the model again."
    );
    Ok(())
}

pub(super) struct Worker(Child, tempfile::TempDir);
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

// The pinned worker serves fixed-length, non-streaming JSON. Responses
// never reach the UI as diagnostics: they can contain private screen data.
fn exchange(mut stream: UnixStream, body: Option<&[u8]>) -> Result<(u16, Vec<u8>)> {
    let timeout = Some(Duration::from_secs(if body.is_some() { 25 } else { 2 }));
    stream.set_read_timeout(timeout)?;
    stream.set_write_timeout(timeout)?;
    let path = if body.is_some() {
        "POST /v1/chat/completions"
    } else {
        "GET /health"
    };
    let bytes = body.unwrap_or_default();
    write!(
        stream,
        "{path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        bytes.len()
    )?;
    stream.write_all(bytes)?;
    let mut response = Vec::new();
    const MAX: u64 = 256 * 1024;
    stream.take(MAX + 1).read_to_end(&mut response)?;
    ensure!(
        response.len() <= MAX as usize,
        "Local model response too large"
    );
    let split = response
        .windows(4)
        .position(|s| s == b"\r\n\r\n")
        .context("Invalid local model response")?;
    let header = std::str::from_utf8(&response[..split])?;
    let status = header
        .lines()
        .next()
        .and_then(|s| s.split_ascii_whitespace().nth(1))
        .context("Missing model status")?
        .parse()?;
    Ok((status, response.split_off(split + 4)))
}

fn completion(body: &[u8]) -> Result<String> {
    let result: serde_json::Value = serde_json::from_slice(body)?;
    let content = result
        .pointer("/choices/0/message/content")
        .and_then(|s| s.as_str())
        .context("The local model returned no answer.")?;
    ensure!(
        !content.trim().is_empty(),
        "The local model returned no answer."
    );
    Ok(content.trim().into())
}

pub(super) fn start(dir: &Path, files: &Files, cancel: &Cancellation) -> Result<Worker> {
    cancel.check()?;
    let open = |name: &str| File::open(dir.join(name)).map(|file| Cancellable(file, cancel));
    let mut bytes = Vec::new();
    let (name, _, digest, limit) = files[0];
    verify(open(name)?, &mut bytes, digest, limit)?;
    for (name, _, digest, limit) in &files[1..] {
        verify(open(name)?, std::io::sink(), digest, *limit)?;
    }
    // Keep the socket path short and independent of arbitrary TMPDIR values.
    let temp = tempfile::Builder::new()
        .prefix("skyhand-model-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")?;
    let root = temp.path();
    extract(Cancellable(&bytes[..], cancel), root)?;
    cancel.check()?;
    let address = root.join("model.sock");
    let mut worker = Worker(
        Command::new(root.join(SERVER))
            .current_dir(root)
            .env_clear()
            .env("HOME", root)
            .env("TMPDIR", root)
            .args([
                "--offline",
                "--no-webui",
                "--no-slots",
                "--no-warmup",
                "--log-disable",
                "--parallel",
                "1",
                "--threads",
                "3",
                "--threads-batch",
                "4",
                "--ctx-size",
                "8192",
                "--host",
            ])
            .arg(&address)
            .arg("-m")
            .arg(dir.join(files[1].0))
            .arg("--mmproj")
            .arg(dir.join(files[2].0))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("Could not start the local model.")?,
        temp,
    );
    let started = Instant::now();
    loop {
        cancel.check()?;
        ensure!(
            worker.0.try_wait()?.is_none(),
            "The local model stopped during startup."
        );
        ensure!(
            started.elapsed() < Duration::from_secs(20),
            "The local model took too long to start."
        );
        if let Ok(stream) = UnixStream::connect(&address) {
            match cancel.exchange(stream, None)?.0 {
                200 => break,
                503 => {}
                _ => bail!("The local model could not start."),
            }
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    Ok(worker)
}

impl Worker {
    pub(super) fn generate(&mut self, body: &[u8], cancel: &Cancellation) -> Result<String> {
        cancel.check()?;
        let address = self.1.path().join("model.sock");
        let (code, reply) = cancel
            .exchange(UnixStream::connect(&address)?, Some(body))
            .context("The local model did not respond.")?;
        ensure!(
            code == 200,
            "The local model could not process this request."
        );
        completion(&reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stop_interrupts_the_outstanding_call_only() {
        use crate::builtin::Runtime;
        let request = Runtime::default();
        let running = request.clone();
        let (stream, mut peer) = UnixStream::pair().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let call = std::thread::spawn(move || {
            let _ = tx.send(running.cancel.exchange(stream, Some(b"{}")));
        });
        // No reply. Wait until the request has reached the synthetic peer.
        peer.read_exact(&mut [0u8; 1]).unwrap();
        request.cancel();
        assert!(rx.recv_timeout(Duration::from_secs(2)).unwrap().is_err());
        call.join().unwrap();
        assert!(request.cancel.socket.lock().unwrap().is_none());
        assert!(
            Cancellable(&b"weights"[..], &request.cancel)
                .read(&mut [0])
                .is_err()
        );
        assert!(Runtime::default().cancel.check().is_ok());
    }

    #[test]
    fn worker_only_installs_required_aliases() {
        assert_eq!(destination("llama-server"), Some(SERVER));
        assert_eq!(
            destination("libllama.1.2.0.dylib"),
            Some("libllama.1.dylib")
        );
        assert_eq!(
            destination("libggml-cpu.1.3.0.dylib"),
            Some("libggml-cpu.1.dylib")
        );
        for other in [
            "llama-cli",
            "libllama.2.3.dylib",
            "libllama.1.plugin.dylib",
            "libllama-bench-impl.dylib",
        ] {
            assert_eq!(destination(other), None);
        }
    }
    #[test]
    fn no_output_or_diagnostics_are_treated_as_commands() {
        assert!(completion(br#"{"error":"private text"}"#).is_err());
        assert_eq!(
            completion(br#"{"choices":[{"message":{"content":" test "}}]}"#).unwrap(),
            "test"
        );
    }
}
