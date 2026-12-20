//! One local inference per process. Only a verified llama.cpp distribution
//! runs here, with no shell, ambient API keys, TCP listener or prompt files.
use super::{ASSETS, MODEL, PROJECTOR, verify};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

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

struct Worker(Child);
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

pub(super) fn generate(dir: &Path, body: &[u8]) -> Result<String> {
    let mut bytes = Vec::new();
    let (name, _, digest, limit) = ASSETS[0];
    verify(File::open(dir.join(name))?, &mut bytes, digest, limit)?;
    for (name, _, digest, limit) in &ASSETS[1..] {
        verify(File::open(dir.join(name))?, std::io::sink(), digest, *limit)?;
    }
    // Keep the socket path short and independent of arbitrary TMPDIR values.
    let temp = tempfile::Builder::new()
        .prefix("skyhand-model-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")?;
    let root = temp.path();
    extract(&bytes[..], root)?;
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
                "--ctx-size",
                "8192",
                "--host",
            ])
            .arg(&address)
            .arg("-m")
            .arg(dir.join(MODEL))
            .arg("--mmproj")
            .arg(dir.join(PROJECTOR))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("Could not start the local model.")?,
    );
    let started = Instant::now();
    loop {
        ensure!(
            worker.0.try_wait()?.is_none(),
            "The local model stopped during startup."
        );
        ensure!(
            started.elapsed() < Duration::from_secs(20),
            "The local model took too long to start."
        );
        if let Ok(stream) = UnixStream::connect(&address) {
            match exchange(stream, None)?.0 {
                200 => break,
                503 => {}
                _ => bail!("The local model could not start."),
            }
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    let (code, reply) = exchange(UnixStream::connect(&address)?, Some(body))
        .context("The local model did not respond.")?;
    ensure!(
        code == 200,
        "The local model could not process this request."
    );
    completion(&reply)
}

#[cfg(test)]
mod tests {
    use super::*;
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
