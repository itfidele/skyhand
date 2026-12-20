//! Optional live guidance. The only outputs are filtered captions and usage.
//! This transport deliberately has no action dispatcher or tool credentials.
use super::{Engine, STANDARD, Value, api_key, json};
use anyhow::{Context, Result, bail, ensure};
use futures_util::{SinkExt, StreamExt};
use skyhand_core::{Observation, response, store::Settings};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    sync::{mpsc, watch},
    time::timeout,
};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, protocol::WebSocketConfig},
};

const ENDPOINT: &str = "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";
const MAX_LIVE: Duration = Duration::from_secs(600);
#[cfg(test)]
mod tests;

/// A separate grant is required even if the ordinary Gemini adapter is enabled.
#[derive(Clone, Debug, PartialEq)]
pub struct Grant {
    pub screen: bool,
    pub desktop: bool,
    pub audio: bool,
    pub limit: f64,
    blocked: Vec<String>,
    allowed: Vec<String>,
}
impl Grant {
    pub fn new(p: &Settings) -> Result<Self> {
        ensure!(
            !p.local_only && p.pinned == "gemini",
            "Pin Gemini and turn off Local only to use Live"
        );
        ensure!(
            p.live_screen || p.live_audio,
            "Enable window or microphone sharing first"
        );
        ensure!(
            !p.live_screen || p.consent.iter().any(|s| s == "gemini"),
            "Allow Gemini to see the screen in Connections first"
        );
        ensure!(
            p.spend.is_finite() && p.spend >= 0.01,
            "Check the API budget"
        );
        Ok(Self {
            screen: p.live_screen,
            desktop: cfg!(target_os = "macos") && p.live_screen && p.live_desktop,
            audio: p.live_audio,
            limit: p.spend,
            blocked: p.policy.deny.clone(),
            allowed: p.policy.allow.clone(),
        })
    }
    pub fn valid(&self, settings: &Settings) -> bool {
        Self::new(settings)
            .as_ref()
            .is_ok_and(|grant| grant == self)
    }
}

#[derive(Clone, Default)]
pub struct Status {
    pub ready: bool,
    pub caption: String,
    pub error: Option<String>,
    pub tokens: u64,
    pub frames: u64,
    pub samples: u64,
    pub elapsed: Duration,
    pub estimated: f64,
    pending_input: f64,
}
impl Status {
    /// Meter live input even between server usage updates. Use paid rates and
    /// conservatively count reported output at the audio rate.
    fn input(&mut self, estimate: f64) {
        self.pending_input += estimate;
        self.estimated += estimate;
    }
    fn meter(&mut self, event: &Value) {
        let usage = &event["usageMetadata"];
        let total = usage["totalTokenCount"].as_u64().unwrap_or(0);
        if total == 0 {
            return;
        }
        let generated = usage["responseTokenCount"]
            .as_u64()
            .unwrap_or(0)
            .saturating_add(usage["thoughtsTokenCount"].as_u64().unwrap_or(0));
        self.tokens = self.tokens.saturating_add(total);
        let mut input = total.saturating_sub(generated);
        let mut cost = generated as f64 * 12.;
        for part in usage["promptTokensDetails"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let n = part["tokenCount"].as_u64().unwrap_or_default().min(input);
            input -= n;
            cost += n as f64
                * match part["modality"].as_str() {
                    Some("IMAGE" | "VIDEO") => 1.,
                    Some("TEXT") => 0.75,
                    _ => 3.,
                };
        }
        self.estimated =
            (self.estimated - self.pending_input).max(0.) + (cost + input as f64 * 3.) / 1e6;
        self.pending_input = 0.;
    }
}

#[derive(Clone)]
pub struct Input {
    audio: mpsc::Sender<(Instant, Vec<u8>)>,
    frame: watch::Sender<Option<(Instant, Vec<u8>)>>,
    prompt: mpsc::Sender<String>,
    stop: watch::Sender<bool>,
    grant: Grant,
}
impl Input {
    pub fn audio(&self, samples: &[f32]) {
        if !self.grant.audio || *self.stop.borrow() || samples.is_empty() || samples.len() > 3200 {
            return;
        }
        let pcm = samples
            .iter()
            .flat_map(|v| ((v.clamp(-1., 1.) * 32767.) as i16).to_le_bytes())
            .collect();
        // Never make the local interruption detector wait for a remote service.
        let _ = self.audio.try_send((Instant::now(), pcm));
    }
    pub fn frame(&self, window: u64, obs: Observation) -> Result<()> {
        ensure!(
            self.grant.screen
                && window != 0
                && obs.window == window
                && !obs.partial
                && !obs.secure
                && !obs.elements.iter().any(|e| e.secure)
                && !obs.png.is_empty()
                && obs.png.len() <= 5 * 1024 * 1024,
            "Window changed or could not be verified"
        );
        ensure!(!*self.stop.borrow(), "Live stopped");
        self.frame
            .send(Some((Instant::now(), obs.png)))
            .map_err(|_| anyhow::anyhow!("Live ended"))
    }
    pub fn ask(&self, text: &str) -> Result<()> {
        ensure!(
            !*self.stop.borrow() && !text.trim().is_empty() && text.len() <= 2048,
            "Enter a short Live question"
        );
        self.prompt
            .try_send(text.into())
            .map_err(|_| anyhow::anyhow!("Live is busy or has ended"))
    }
    pub fn close(&self) {
        self.stop.send_replace(true);
    }
    pub fn clear_frame(&self) {
        self.frame.send_replace(None);
    }
    pub fn closed(&self) -> bool {
        *self.stop.borrow()
    }
}

pub struct Session {
    pub input: Input,
    status: Arc<Mutex<Status>>,
}
impl Drop for Session {
    fn drop(&mut self) {
        self.input.close();
    }
}
struct Worker {
    audio: mpsc::Receiver<(Instant, Vec<u8>)>,
    frame: watch::Receiver<Option<(Instant, Vec<u8>)>>,
    prompt: mpsc::Receiver<String>,
    stop: watch::Receiver<bool>,
    status: Arc<Mutex<Status>>,
    grant: Grant,
}

fn pair(grant: Grant) -> (Session, Worker) {
    let (audio, rx) = mpsc::channel(8);
    let (frame, latest) = watch::channel(None);
    let (prompt, questions) = mpsc::channel(1);
    let (stop, cancel) = watch::channel(false);
    let status = Arc::new(Mutex::new(Status::default()));
    (
        Session {
            input: Input {
                audio,
                frame,
                prompt,
                stop,
                grant: grant.clone(),
            },
            status: status.clone(),
        },
        Worker {
            audio: rx,
            frame: latest,
            prompt: questions,
            stop: cancel,
            status,
            grant,
        },
    )
}

impl Session {
    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }
    pub fn start(grant: Grant) -> Result<Self> {
        let (session, worker) = pair(grant);
        let status = worker.status.clone();
        let stop = session.input.stop.clone();
        std::thread::Builder::new()
            .name("live-guide".into())
            .spawn(move || {
                let result = worker.connect();
                let mut state = status.lock().unwrap();
                state.ready = false;
                state.error = result.err().map(|e| e.to_string());
                stop.send_replace(true);
            })?;
        Ok(session)
    }
}

impl Worker {
    fn connect(self) -> Result<()> {
        // Never initiate sharing based solely on a stale app's in-memory
        // settings. A separate monitor watches for changes during the call.
        {
            let db = skyhand_core::store::Store::open()?;
            ensure!(
                !db.locked()? && self.grant.valid(&db.settings()?),
                "Live access changed"
            );
        }
        let key = api_key("gemini")
            .map_err(|_| anyhow::anyhow!("Save a Gemini API key in Connections"))?;
        ensure!(
            !key.is_empty()
                && key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
            "Check the Gemini key"
        );
        if *self.stop.borrow() {
            return Ok(());
        }
        let mut cancel = self.stop.clone();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(async {
            tokio::select! {
                biased;
                _ = cancel.changed() => Ok(()),
                result = timeout(MAX_LIVE, self.open(&key)) => {
                    result.context("Live ended after ten minutes")?
                }
            }
        })
    }

    async fn open(self, key: &str) -> Result<()> {
        let url = zeroize::Zeroizing::new(format!("{ENDPOINT}?key={key}"));
        let cfg = WebSocketConfig::default()
            .max_message_size(Some(2 << 20))
            .max_frame_size(Some(2 << 20));
        let connection =
            tokio_tungstenite::connect_async_with_config(url.as_str(), Some(cfg), true);
        let (socket, _) = timeout(Duration::from_secs(12), connection)
            .await
            .context("Live connection timed out")?
            .map_err(|_| {
                anyhow::anyhow!("Gemini Live unavailable. Check the key and connection")
            })?;
        drop(url);
        self.run(socket).await
    }
}

fn setup() -> Value {
    json!({"setup":{"model":"models/gemini-live-1",
        "generationConfig":{"responseModalities":["AUDIO"],"maxOutputTokens":512},
        "outputAudioTranscription":{},
        "systemInstruction":{"parts":[{"text":format!("{} You are a read-only guide. No actions or tools are available. Describe the next visible step in one short sentence when asked. Never claim to have changed anything. Do not repeat private screen content or speak credentials.",skyhand_core::GUARD)}]}
    }})
}
fn blob(kind: &str, mime: &str, bytes: &[u8]) -> Value {
    json!({"realtimeInput":{(kind):{"mimeType":mime,"data":STANDARD.encode(bytes)}}})
}

struct Caption(String);
impl Caption {
    fn accept(&mut self, event: &Value) -> Result<Option<String>> {
        let content = &event["serverContent"];
        if content["interrupted"] == true {
            self.0.clear();
            return Ok(Some(String::new()));
        }
        if let Some(chunk) = content["outputTranscription"]["text"].as_str() {
            ensure!(self.0.len() + chunk.len() <= 4096, "Live response too long");
            self.0.push_str(chunk);
        }
        if content["turnComplete"] == true && !self.0.trim().is_empty() {
            let complete = std::mem::take(&mut self.0);
            response::check(&complete)?;
            return Ok(Some(complete));
        }
        Ok(None)
    }
}

impl Worker {
    async fn run<S>(mut self, mut socket: WebSocketStream<S>) -> Result<()>
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    {
        let mut state = Status::default();
        let mut answer = Caption(String::new());
        let mut send = Some(setup());
        let start = Instant::now();
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        loop {
            if *self.stop.borrow() {
                return Ok(());
            }
            if state.estimated >= self.grant.limit {
                *self.status.lock().unwrap() = state;
                bail!("Live estimate reached the budget");
            }
            if let Some(data) = send.take() {
                timeout(
                    Duration::from_secs(3),
                    socket.send(Message::text(data.to_string())),
                )
                .await
                .context("Live upload timed out")?
                .map_err(|_| anyhow::anyhow!("Live connection closed"))?;
            }
            tokio::select! {
                _ = tick.tick() => {
                    state.elapsed = start.elapsed();
                    ensure!(
                        state.ready || state.elapsed < Duration::from_secs(12),
                        "Live setup timed out"
                    );
                    *self.status.lock().unwrap() = state.clone();
                }
                msg = socket.next() => {
                    let msg = msg.context("Live connection ended")?
                        .map_err(|_| anyhow::anyhow!("Live connection lost"))?;
                    if msg.is_close() {
                        bail!("Live connection closed");
                    }
                    if !msg.is_text() && !msg.is_binary() {
                        continue;
                    }
                    let event: Value = serde_json::from_slice(&msg.into_data())
                        .map_err(|_| anyhow::anyhow!("Invalid Live response"))?;
                    ensure!(
                        event.get("error").is_none() && event.get("goAway").is_none(),
                        "Live session unavailable or expired"
                    );
                    if event.get("setupComplete").is_some() {
                        state.ready = true;
                    }
                    state.meter(&event);
                    if let Some(text) = answer.accept(&event)? {
                        state.caption = text;
                    }
                    *self.status.lock().unwrap() = state.clone();
                }
                Some((when, pcm)) = self.audio.recv(), if state.ready && self.grant.audio => {
                    if when.elapsed() > Duration::from_millis(300) {
                        continue;
                    }
                    let count = (pcm.len() / 2) as u64;
                    state.samples += count;
                    state.input(count as f64 / 16000. * 0.005 / 60.);
                    send = Some(blob("audio", "audio/pcm;rate=16000", &pcm));
                }
                result = self.frame.changed(), if state.ready && self.grant.screen => {
                    result.context("Live screen closed")?;
                    if let Some((when, png)) = &*self.frame.borrow_and_update()
                        && when.elapsed() < Duration::from_secs(1)
                    {
                        state.frames += 1;
                        state.input(0.015 / 60.);
                        send = Some(blob("video", "image/png", png));
                    }
                }
                Some(question) = self.prompt.recv(), if state.ready => {
                    state.input(question.len() as f64 * 0.75e-6);
                    send = Some(json!({"realtimeInput":{"text":question}}));
                }
            }
        }
    }
}
