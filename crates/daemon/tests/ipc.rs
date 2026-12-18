#![cfg(unix)]
use skyhand_daemon::{Request, Status};
use std::{
    io::Write,
    os::unix::net::UnixStream,
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};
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
        let agent = Agent(
            Command::new(env!("CARGO_BIN_EXE_skyhand-daemon"))
                .env("SKYHAND_HOME", &dir)
                .spawn()
                .unwrap(),
        );
        let until = Instant::now() + Duration::from_secs(10);
        while UnixStream::connect(dir.join("agent.sock")).is_err() {
            assert!(Instant::now() < until, "daemon never became ready");
            thread::yield_now();
        }
        agent
    };
    let send = |req: Request| {
        let mut stream = UnixStream::connect(dir.join("agent.sock")).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        writeln!(stream, "{}", serde_json::to_string(&("", req)).unwrap()).unwrap();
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
    send(Request::Quit);
    let until = Instant::now() + Duration::from_secs(5);
    while second.0.try_wait().unwrap().is_none() {
        assert!(Instant::now() < until, "daemon ignored the request to quit");
        thread::yield_now();
    }
}
