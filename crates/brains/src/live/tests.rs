use super::*;
use tokio_tungstenite::tungstenite::protocol::Role;

fn allowed() -> Settings {
    Settings {
        pinned: "gemini".into(),
        consent: vec!["gemini".into()],
        live_audio: true,
        live_screen: true,
        ..Default::default()
    }
}

#[test]
fn consent_is_scoped_and_revocable() {
    let p = allowed();
    let grant = Grant::new(&p).unwrap();
    for revoke in [
        Settings {
            local_only: true,
            ..p.clone()
        },
        Settings {
            pinned: "other".into(),
            ..p.clone()
        },
        Settings {
            consent: vec![],
            ..p.clone()
        },
        Settings {
            live_audio: false,
            ..p.clone()
        },
        Settings {
            live_screen: false,
            ..p.clone()
        },
        Settings {
            spend: 0.1,
            ..p.clone()
        },
    ] {
        assert!(!grant.valid(&revoke));
    }
    let (voice_only, worker) = pair(
        Grant::new(&Settings {
            live_screen: false,
            ..p.clone()
        })
        .unwrap(),
    );
    assert!(voice_only.input.frame(4, frame(4, 2)).is_err());
    assert!(!worker.frame.has_changed().unwrap());
    let (screen_only, mut worker) = pair(
        Grant::new(&Settings {
            live_audio: false,
            ..p
        })
        .unwrap(),
    );
    screen_only.input.audio(&[0.1; 512]);
    assert!(worker.audio.try_recv().is_err());
}

fn frame(window: u64, n: u8) -> Observation {
    Observation {
        window,
        png: vec![n],
        ..Default::default()
    }
}

#[test]
fn protected_or_outdated_frames_and_cancelled_input_never_leave() {
    let (s, mut worker) = pair(Grant::new(&allowed()).unwrap());
    for obs in [
        frame(2, 1),
        Observation {
            secure: true,
            ..frame(4, 2)
        },
        Observation {
            partial: true,
            ..frame(4, 3)
        },
        Observation {
            elements: vec![skyhand_core::Element {
                secure: true,
                ..Default::default()
            }],
            ..frame(4, 4)
        },
    ] {
        assert!(s.input.frame(4, obs).is_err());
    }
    assert!(!worker.frame.has_changed().unwrap());
    s.input.frame(4, frame(4, 5)).unwrap();
    s.input.frame(4, frame(4, 6)).unwrap();
    assert_eq!(worker.frame.borrow_and_update().as_ref().unwrap().1, [6]);
    s.input.clear_frame();
    assert!(worker.frame.borrow().is_none());
    s.input.close();
    s.input.audio(&[1.; 512]);
    assert!(worker.audio.try_recv().is_err());
    assert!(s.input.frame(4, frame(4, 7)).is_err());
    assert!(s.input.ask("late").is_err());
    assert!(*worker.stop.borrow());
}

#[test]
fn interrupted_or_unsafe_caption_is_never_displayed() {
    let mut caption = Caption(String::new());
    let chunk = |text: &str| json!({"serverContent":{"outputTranscription":{"text":text}}});
    assert_eq!(caption.accept(&chunk("obsolete")).unwrap(), None);
    caption
        .accept(&json!({"serverContent":{"interrupted":true}}))
        .unwrap();
    assert!(caption.0.is_empty());
    caption.accept(&chunk("Enter your ")).unwrap();
    caption.accept(&chunk("password")).unwrap();
    assert!(
        caption
            .accept(&json!({"serverContent":{"turnComplete":true}}))
            .is_err()
    );
}

#[test]
fn measured_tokens_replace_pending_estimates() {
    let mut s = Status::default();
    s.input(0.001);
    s.meter(&json!({"usageMetadata":{"totalTokenCount":200,"responseTokenCount":10,
        "promptTokensDetails":[{"modality":"VIDEO","tokenCount":150},{"modality":"AUDIO","tokenCount":40}]}}));
    assert_eq!(s.tokens, 200);
    assert!((s.estimated - 0.00039).abs() < 1e-9);
}

async fn socket_pair() -> (
    WebSocketStream<tokio::io::DuplexStream>,
    WebSocketStream<tokio::io::DuplexStream>,
) {
    let (a, b) = tokio::io::duplex(65536);
    (
        WebSocketStream::from_raw_socket(a, Role::Client, None).await,
        WebSocketStream::from_raw_socket(b, Role::Server, None).await,
    )
}
#[tokio::test(flavor = "current_thread")]
async fn exchanges_bounded_media_only_after_handshake_then_handles_disconnect() {
    timeout(Duration::from_secs(3), exchange()).await.unwrap();
}

async fn exchange() {
    let (session, worker) = pair(Grant::new(&allowed()).unwrap());
    let (client, mut server) = socket_pair().await;
    let task = tokio::spawn(worker.run(client));
    let setup: Value =
        serde_json::from_slice(&server.next().await.unwrap().unwrap().into_data()).unwrap();
    assert_eq!(setup["setup"]["model"], "models/gemini-live-1");
    assert!(setup["setup"].get("tools").is_none());
    session.input.frame(1, frame(1, 11)).unwrap();
    session.input.audio(&[0., 1.]);
    session.input.ask("Where?").unwrap();
    assert!(
        timeout(Duration::from_millis(15), server.next())
            .await
            .is_err()
    );
    server
        .send(Message::text(r#"{"setupComplete":{}}"#))
        .await
        .unwrap();
    let mut seen = [false; 3];
    for _ in 0..3 {
        let msg: Value =
            serde_json::from_slice(&server.next().await.unwrap().unwrap().into_data()).unwrap();
        let input = &msg["realtimeInput"];
        if input["text"] == "Where?" {
            seen[0] = true;
        }
        if input["audio"]["data"] == STANDARD.encode([0, 0, 255, 127]) {
            seen[1] = true;
        }
        if input["video"]["data"] == STANDARD.encode([11]) {
            seen[2] = true;
        }
    }
    assert_eq!(seen, [true; 3]);
    let answer = json!({"serverContent":{
        "outputTranscription":{"text":"Use Save."}, "turnComplete":true
    }});
    server
        .send(Message::text(answer.to_string()))
        .await
        .unwrap();
    server.close(None).await.unwrap();
    assert!(task.await.unwrap().is_err());
    let status = session.status();
    assert_eq!((status.frames, status.samples), (1, 2));
    assert_eq!(status.caption, "Use Save.");
}

#[tokio::test(flavor = "current_thread")]
async fn expired_screen_and_audio_do_not_replay_after_a_delayed_handshake() {
    let (session, worker) = pair(Grant::new(&allowed()).unwrap());
    let (client, mut server) = socket_pair().await;
    let stale = Instant::now() - Duration::from_secs(2);
    session.input.audio.try_send((stale, vec![1, 2])).unwrap();
    session.input.frame.send(Some((stale, vec![3]))).unwrap();
    session.input.ask("Ready?").unwrap();
    let task = tokio::spawn(worker.run(client));
    let _setup = server.next().await.unwrap().unwrap();
    server
        .send(Message::text(r#"{"setupComplete":{}}"#))
        .await
        .unwrap();
    let msg = timeout(Duration::from_secs(1), server.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let payload: Value = serde_json::from_slice(&msg.into_data()).unwrap();
    assert_eq!(payload, json!({"realtimeInput":{"text":"Ready?"}}));
    assert!(
        timeout(Duration::from_millis(40), server.next())
            .await
            .is_err()
    );
    session.input.close();
    timeout(Duration::from_secs(1), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let status = session.status();
    assert_eq!((status.frames, status.samples), (0, 0));
}

#[tokio::test(flavor = "current_thread")]
async fn stops_at_budget_and_retains_only_usage_and_safe_captions() {
    let (session, worker) = pair(
        Grant::new(&Settings {
            spend: 0.01,
            ..allowed()
        })
        .unwrap(),
    );
    let (client, mut server) = socket_pair().await;
    let task = tokio::spawn(worker.run(client));
    server
        .send(Message::text(
            r#"{"setupComplete":{},"usageMetadata":{"totalTokenCount":12000}}"#,
        ))
        .await
        .unwrap();
    let result = timeout(Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert!(result.to_string().contains("budget"));
    assert_eq!(session.status().tokens, 12000);
}
