// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Hearing back from a background job.

use std::sync::mpsc::{Receiver, TryRecvError};

/// What a background job sent. None: still working. Some(None): it ended
/// without an answer (a fault stopped its thread, see crash.log), so nothing
/// waits for it for ever.
pub fn finished<T>(rx: &Receiver<T>) -> Option<Option<T>> {
    match rx.try_recv() {
        Ok(v) => Some(Some(v)),
        Err(TryRecvError::Empty) => None,
        Err(TryRecvError::Disconnected) => Some(None),
    }
}

/// Said when a job ended that way ("Syncing", ...).
pub fn stopped(what: &str) -> String {
    format!("{what} stopped on a fault inside Tiephoid (see crash.log in the settings folder); nothing was changed")
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_job_that_dies_is_noticed() {
        let (tx, rx) = std::sync::mpsc::channel::<u8>();
        assert_eq!(super::finished(&rx), None);
        tx.send(3).unwrap();
        drop(tx);
        assert_eq!(super::finished(&rx), Some(Some(3)));
        assert_eq!(super::finished(&rx), Some(None));
    }

    /// Every job the editor waits for lets go when its thread is gone.
    #[test]
    fn a_dead_job_frees_the_editor() {
        let mut ed = crate::app::editor::Editor::default();
        ed.speech = Some(crate::app::captions::SpeechJob { rx: std::sync::mpsc::channel().1, progress: Default::default(), cancel: Default::default() });
        let m = ed.poll_speech().expect("said");
        assert!(m.contains("stopped on a fault") && ed.speech.is_none(), "{m}");
        assert!(ed.captions.is_empty());
    }
}
