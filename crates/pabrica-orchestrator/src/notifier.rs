//! OS toasts behind a trait so tests never show one. Owned by stream S8.

use pabrica_core::Notification;

#[derive(Debug, thiserror::Error)]
#[error("could not show a notification: {0}")]
pub struct NotifyError(pub String);

pub trait OsNotifier: Send + Sync {
    fn show(&self, n: &Notification) -> Result<(), NotifyError>;
}
