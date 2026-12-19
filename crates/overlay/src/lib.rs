//! A dedicated native process owns the nonactivating window on its main thread.
//! Capture filters exclude all of our executables, including this helper.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
    time::Duration,
};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(windows)]
mod win;

#[derive(Serialize, Deserialize)]
struct Mark {
    x: i32,
    y: i32,
    caption: String,
    speed: f32,
}

impl Mark {
    fn duration(&self) -> f64 {
        0.38 / f64::from(self.speed.clamp(0.25, 4.0))
    }
}

/// Wait for the ghost to arrive before allowing input. Do not wait for its fade.
pub fn show(x: i32, y: i32, caption: &str, speed: f32) -> Result<()> {
    let request = Mark {
        x,
        y,
        caption: caption
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(110)
            .collect(),
        speed,
    };
    let data = serde_json::to_vec(&request)?;
    let mut command = Command::new(std::env::current_exe()?);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    let mut child = command
        .arg("__overlay")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut exchange = || -> Result<()> {
            child
                .stdin
                .take()
                .context("overlay stdin")?
                .write_all(&data)?;
            let mut ack = [0];
            child
                .stdout
                .take()
                .context("overlay stdout")?
                .read_exact(&mut ack)?;
            ensure!(ack == [1], "overlay protocol error");
            Ok(())
        };
        let _ = tx.send(exchange());
        let _ = child.wait();
    });
    rx.recv_timeout(Duration::from_secs(5))
        .context("overlay did not become ready")?
}

pub fn serve() -> Result<()> {
    let mark: Mark = serde_json::from_reader(std::io::stdin().lock().take(4096))?;
    ensure!(mark.speed.is_finite(), "invalid cursor speed");
    std::cfg_select! {
        target_os = "macos" => mac::present(mark),
        windows => win::present(mark),
        target_os = "linux" => linux::present(mark),
        _ => anyhow::bail!("native overlay unavailable"),
    }
}

fn arrived() -> Result<()> {
    let mut output = std::io::stdout().lock();
    output.write_all(&[1])?;
    output.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_animation() {
        let duration = |speed| {
            Mark {
                x: 0,
                y: 0,
                speed,
                caption: String::new(),
            }
            .duration()
        };
        assert!(duration(0.0) < 2.0);
        assert!(duration(1.0) > duration(2.0));
        assert!(duration(100.0) > 0.08);
    }
}
