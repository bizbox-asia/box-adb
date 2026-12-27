//! Host clipboard access and echo-loop protection.

pub(crate) fn host_clipboard_get() -> Option<String> {
    arboard::Clipboard::new().ok()?.get_text().ok()
}

pub(crate) fn host_clipboard_set(text: &str) {
    if let Ok(mut cb) = arboard::Clipboard::new() {
        let _ = cb.set_text(text.to_owned());
    }
}

/// Remembers the last clipboard text exchanged with the device so a value
/// pushed to one side is not synced straight back (echo loop).
#[derive(Default)]
pub(crate) struct ClipboardLoopGuard {
    last_seq: u64,
    last_text: String,
}

impl ClipboardLoopGuard {
    pub(crate) fn should_apply(&mut self, seq: u64, text: &str) -> bool {
        if seq == self.last_seq && text == self.last_text {
            return false;
        }
        self.last_seq = seq;
        self.last_text = text.to_owned();
        true
    }

    /// Record text pushed to the device so its echo is not synced back.
    pub(crate) fn note(&mut self, text: &str) {
        self.last_seq = 0;
        self.last_text = text.to_owned();
    }
}

/// Whether a device clipboard value should be written to the host clipboard.
/// Empty values are skipped (clearing the host clipboard is never desired).
pub(crate) fn should_sync_device_clipboard(guard: &mut ClipboardLoopGuard, text: &str) -> bool {
    !text.is_empty() && guard.should_apply(0, text)
}
