//! Native model integrations. Speech recognition is enabled by the app.
pub mod builtin;
mod tts;
pub use tts::speak;
#[cfg(feature = "voice")]
mod voice;
#[cfg(feature = "voice")]
pub use voice::{download, listen, ready};
#[cfg(not(feature = "voice"))]
pub fn ready() -> bool {
    false
}
#[cfg(not(feature = "voice"))]
pub fn download() -> anyhow::Result<()> {
    anyhow::bail!("This build omits speech recognition")
}
#[cfg(not(feature = "voice"))]
pub fn listen(_: std::sync::Arc<std::sync::atomic::AtomicBool>) -> anyhow::Result<String> {
    anyhow::bail!("This build omits speech recognition")
}
