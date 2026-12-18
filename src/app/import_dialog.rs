// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! A probed file on its way into the library (which streams are on).
//! Choosing audio tracks happens when a file goes onto the timeline
//! (see `timeline_popups::draw_picker`).

use crate::media::MediaInfo;

pub struct Pending {
    pub info: MediaInfo,
    pub enabled: Vec<bool>,
    /// Folder it came in with ("Root/Sub"), when a whole folder was imported.
    pub folder: Option<String>,
}
