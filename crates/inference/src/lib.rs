//! Native model integrations. Speech recognition is enabled by the app.
pub mod builtin;
mod tts;
pub use tts::speak;
pub mod voice;
/// Whether a default input device exists. Does not open or record from it.
pub fn microphone() -> bool {
    use cpal::traits::HostTrait;
    cpal::default_host().default_input_device().is_some()
}
