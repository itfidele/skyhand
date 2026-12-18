use skyhand_daemon::{Request, Status};
use std::{
    io::Write,
    path::Path,
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};

#[cfg(unix)]
fn connect(dir: &Path) -> std::io::Result<(std::os::unix::net::UnixStream, String)> {
    Ok((
        std::os::unix::net::UnixStream::connect(dir.join("agent.sock"))?,
        String::new(),
    ))
}

#[cfg(windows)]
fn connect(dir: &Path) -> std::io::Result<(std::net::TcpStream, String)> {
    let (port, key): (u16, String) =
        serde_json::from_slice(&std::fs::read(dir.join("agent.endpoint"))?)?;
    let stream = std::net::TcpStream::connect_timeout(
        &([127, 0, 0, 1], port).into(),
        Duration::from_millis(250),
    )?;
    Ok((stream, key))
}

struct Agent(Child);
impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
#[test]
fn schedules_survive_a_process_restart() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("agent");
    let start = || {
        let mut agent = Agent(
            Command::new(env!("CARGO_BIN_EXE_skyhand-daemon"))
                .env("SKYHAND_HOME", &dir)
                .spawn()
                .unwrap(),
        );
        let until = Instant::now() + Duration::from_secs(10);
        while connect(&dir).is_err() {
            assert_eq!(
                agent.0.try_wait().unwrap(),
                None,
                "daemon exited during startup"
            );
            assert!(Instant::now() < until, "daemon never became ready");
            thread::sleep(Duration::from_millis(20));
        }
        agent
    };
    let send = |req: Request| {
        let (mut stream, key) = connect(&dir).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        writeln!(stream, "{}", serde_json::to_string(&(key, req)).unwrap()).unwrap();
        let status: Status = serde_json::from_reader(stream).unwrap();
        assert!(status.error.is_none());
        status
    };
    let first = start();
    let result = send(Request::Schedule("fixture".into(), "0 0 31 2 *".into()));
    assert_eq!(result.schedules.len(), 1);
    drop(first);
    let mut second = start();
    let after = send(Request::Status);
    assert_eq!(after.schedules, result.schedules);
    assert_eq!(after.version, skyhand_core::VERSION);
    assert!(!after.outdated());
    assert!(
        send(Request::Remove(after.schedules[0].0))
            .schedules
            .is_empty()
    );
    assert!(send(Request::Stop).jobs.is_empty());
    // An updated app replaces the idle agent.
    assert!(
        Command::new(env!("CARGO_BIN_EXE_skyhand-daemon"))
            .env("SKYHAND_HOME", &dir)
            .arg("--quit-if-idle")
            .status()
            .unwrap()
            .success()
    );
    let until = Instant::now() + Duration::from_secs(5);
    while second.0.try_wait().unwrap().is_none() {
        assert!(Instant::now() < until, "daemon ignored the request to quit");
        thread::yield_now();
    }
}
