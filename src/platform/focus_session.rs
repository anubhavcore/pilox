//! Windows Focus, read only (Step 9d), through Windows.UI.Shell.FocusSessionManager. Pilox
//! never starts or stops the OS session and holds no Limited Access Feature token: where the
//! API refuses (unsupported, access denied), `open` fails and the caller falls back to
//! Pilox-only Focus. The change handler runs on a system thread and only calls a `fn` sink
//! with the new value (docs/RULES.md §3); nothing polls.

use windows::core::{Error, IInspectable, Result};
use windows::Foundation::TypedEventHandler;
use windows::Win32::Foundation::E_NOTIMPL;
use windows::UI::Shell::FocusSessionManager;

/// Receives "Windows Focus is on" on every change.
pub type FocusSink = fn(bool);

/// The subscription; dropping it unsubscribes.
pub struct FocusWatch {
    manager: FocusSessionManager,
    token: i64,
}

impl FocusWatch {
    /// Subscribes and returns the watch with the current state. Fails (non-fatal) where the
    /// API is unsupported or refused.
    pub fn open(sink: FocusSink) -> Result<(Self, bool)> {
        if !FocusSessionManager::IsSupported()? {
            return Err(Error::from_hresult(E_NOTIMPL));
        }
        let manager = FocusSessionManager::GetDefault()?;
        let token = manager.IsFocusActiveChanged(&TypedEventHandler::<
            FocusSessionManager,
            IInspectable,
        >::new(move |sender, _| {
            // Reading the property is building the event; a failed read reports "off".
            let on = sender
                .as_ref()
                .and_then(|m| m.IsFocusActive().ok())
                .unwrap_or(false);
            sink(on);
            Ok(())
        }))?;
        let watch = Self { manager, token };
        let on = watch.manager.IsFocusActive()?;
        Ok((watch, on))
    }
}

impl Drop for FocusWatch {
    fn drop(&mut self) {
        if let Err(e) = self.manager.RemoveIsFocusActiveChanged(self.token) {
            crate::log!("focus: unsubscribe {:?}", e.code());
        }
    }
}
