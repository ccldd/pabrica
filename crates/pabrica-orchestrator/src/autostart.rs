//! Launch at login (auto-launch). Owned by stream S8.

#[derive(Debug, thiserror::Error)]
#[error("autostart failed: {0}")]
pub struct AutostartError(pub String);

pub trait Autostart: Send + Sync {
    fn is_enabled(&self) -> Result<bool, AutostartError>;
    fn set_enabled(&self, on: bool) -> Result<(), AutostartError>;
}
