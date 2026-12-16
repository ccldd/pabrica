//! OS toasts behind a trait so tests never show one. Owned by stream S8.

use std::sync::Mutex;

use pabrica_core::Notification;

#[derive(Debug, thiserror::Error)]
#[error("could not show a notification: {0}")]
pub struct NotifyError(pub String);

pub trait OsNotifier: Send + Sync {
    fn show(&self, n: &Notification) -> Result<(), NotifyError>;
}

/// Real toasts through notify-rust. Windows toasts get no buttons, so a click opens the app.
pub struct DesktopNotifier;

impl OsNotifier for DesktopNotifier {
    fn show(&self, n: &Notification) -> Result<(), NotifyError> {
        notify_rust::Notification::new()
            .appname("pabrica")
            .summary(&n.title)
            .body(&n.body)
            .show()
            .map(|_| ())
            .map_err(|e| NotifyError(e.to_string()))
    }
}

/// Records what would have been shown.
#[derive(Default)]
pub struct RecordingNotifier(Mutex<Vec<Notification>>);

impl RecordingNotifier {
    pub fn shown(&self) -> Vec<Notification> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl OsNotifier for RecordingNotifier {
    fn show(&self, n: &Notification) -> Result<(), NotifyError> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(n.clone());
        Ok(())
    }
}
