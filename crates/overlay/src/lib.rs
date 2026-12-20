//! A dedicated native process owns the nonactivating window on its main thread.
//! Capture filters exclude all of our executables, including this helper.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    io::{BufRead, Read, Write},
    process::{ChildStdin, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

mod drawing;
mod tutorial;
use drawing::Drawing;
pub use tutorial::{active, annotate, annotate_guarded, control};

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

#[derive(Deserialize)]
#[serde(untagged)]
enum Request {
    Pointer(Mark),
    Tutorial(Drawing, tutorial::Controls),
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
    launch(&request, None).map(drop)
}

const VERIFY_POSITION: u8 = 2;

/// The window may move during process startup or layout. The helper asks for
/// permission before showing the guide, then acknowledges its presentation.
fn acknowledge(
    output: &mut impl Read,
    pipe: &mut impl Write,
    verify: Option<impl FnOnce() -> bool>,
) -> Result<()> {
    let mut ack = [0];
    if let Some(verify) = verify {
        output.read_exact(&mut ack)?;
        ensure!(ack == [VERIFY_POSITION], "overlay protocol error");
        ensure!(verify(), "Guide window moved");
        pipe.write_all(&[1])?;
    }
    output.read_exact(&mut ack)?;
    ensure!(ack == [1], "overlay protocol error");
    Ok(())
}

/// A tutorial stays visible while the owner keeps this pipe open. No screen
/// text, element labels, window IDs or drawings go in the shared controls.
fn launch(
    request: &impl Serialize,
    position: Option<(u64, Option<skyhand_core::WindowFrame>)>,
) -> Result<ChildStdin> {
    let mut data = serde_json::to_vec(request)?;
    data.push(b'\n');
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
        let mut exchange = || -> Result<ChildStdin> {
            let mut pipe = child.stdin.take().context("overlay stdin")?;
            pipe.write_all(&data)?;
            let mut output = child.stdout.take().context("overlay stdout")?;
            let verify = position
                .map(|expected| move || skyhand_perception::front_frame().ok() == Some(expected));
            acknowledge(&mut output, &mut pipe, verify)?;
            Ok(pipe)
        };
        let _ = tx.send(exchange());
        let _ = child.wait();
    });
    rx.recv_timeout(Duration::from_secs(5))
        .context("overlay did not become ready")?
}

pub fn serve() -> Result<()> {
    let mut line = Vec::new();
    std::io::stdin()
        .lock()
        .take(16384)
        .read_until(b'\n', &mut line)?;
    let mark = match serde_json::from_slice(&line)? {
        Request::Pointer(mark) => mark,
        Request::Tutorial(drawing, controls) => {
            drawing.validate()?;
            let link = Link::open(controls)?;
            return std::cfg_select! {
                target_os = "macos" => mac::draw(drawing, link),
                windows => win::draw(drawing, link),
                target_os = "linux" => linux::draw(drawing, link),
                _ => anyhow::bail!("native overlay unavailable"),
            };
        }
    };
    ensure!(mark.speed.is_finite(), "invalid cursor speed");
    std::cfg_select! {
        target_os = "macos" => mac::present(mark),
        windows => win::present(mark),
        target_os = "linux" => linux::present(mark),
        _ => anyhow::bail!("native overlay unavailable"),
    }
}

/// Exit on EOF, including a parent crash. A stalled accessibility provider can
/// also block refreshes. Never leave a stale mark visible in that case.
struct Link {
    root: std::path::PathBuf,
    controls: tutorial::Controls,
    updates: mpsc::Receiver<()>,
    last: Instant,
}
impl Link {
    fn open(controls: tutorial::Controls) -> Result<Self> {
        let root = skyhand_core::store::home()?;
        ensure!(controls.current(&root), "Tutorial cancelled");
        let (tx, updates) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let mut input = std::io::stdin().lock();
            while input.read_exact(&mut [0]).is_ok() && tx.send(()).is_ok() {}
        });
        Ok(Self {
            root,
            controls,
            updates,
            last: Instant::now(),
        })
    }
    fn alive(&mut self) -> bool {
        match self.updates.try_recv() {
            Ok(()) => self.last = Instant::now(),
            Err(mpsc::TryRecvError::Disconnected) => return false,
            Err(mpsc::TryRecvError::Empty) => {}
        }
        self.last.elapsed() < Duration::from_secs(2) && self.controls.current(&self.root)
    }

    fn verify_position(&mut self) -> Result<()> {
        signal(VERIFY_POSITION)?;
        self.updates
            .recv_timeout(Duration::from_secs(2))
            .context("Guide window changed")?;
        self.last = Instant::now();
        ensure!(self.alive(), "Tutorial cancelled");
        Ok(())
    }
}

fn arrived() -> Result<()> {
    signal(1)
}

fn signal(byte: u8) -> Result<()> {
    let mut output = std::io::stdout().lock();
    output.write_all(&[byte])?;
    output.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_move_during_helper_startup_withholds_permission_to_show() {
        let mut reply = Vec::new();
        let signals = [VERIFY_POSITION, 1];
        assert!(acknowledge(&mut &signals[..], &mut reply, Some(|| false)).is_err());
        assert!(reply.is_empty());
        assert!(acknowledge(&mut &[1][..], &mut reply, Some(|| true)).is_err());
        assert!(reply.is_empty());
        acknowledge(&mut &signals[..], &mut reply, Some(|| true)).unwrap();
        assert_eq!(reply, [1]);
    }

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
