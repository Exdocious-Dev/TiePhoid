// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Voice-training stage 2: people (not just channel names) and channel→person links.
//!
//! Preferences hold the people list and channel aliases. Each audio track may store
//! a stable `person` id so renaming the channel label keeps the link. A line's own
//! `who` wins when it names a person. Overnight assumption: one shared personal model
//! (see `docs/internal/voice-training-plan.md`); this module only attributes material.

use super::prefs::VoicePerson;

/// Clean a typed person or channel name for storage (no `|`, trimmed).
pub fn clean_name(s: &str) -> String {
    s.trim().replace('|', "").trim().to_string()
}

/// A new id, never used before: one from a deleted person would give their projects' voice
/// to the new one.
pub fn next_person_id(people: &[VoicePerson]) -> String {
    let mut n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_micros());
    loop {
        let id = format!("p{n}");
        if !people.iter().any(|p| p.id == id) {
            return id;
        }
        n += 1;
    }
}

/// Add a person; empty or duplicate names (case-insensitive) are refused.
pub fn add_person(people: &mut Vec<VoicePerson>, name: &str, language: &str) -> Result<(), &'static str> {
    let name = clean_name(name);
    if name.is_empty() {
        return Err("Type a name");
    }
    if people.iter().any(|p| p.name.eq_ignore_ascii_case(&name)) {
        return Err("That person is already on the list");
    }
    let language = {
        let l = clean_name(language);
        if l.is_empty() { "en".into() } else { l.to_ascii_lowercase() }
    };
    people.push(VoicePerson { id: next_person_id(people), name, language });
    Ok(())
}

/// Link a channel label to a person id. Empty channel refused; unknown id refused.
/// Replaces any earlier alias for the same channel (case-insensitive).
pub fn set_channel_person(channels: &mut Vec<(String, String)>, channel: &str, person_id: &str, people: &[VoicePerson]) -> Result<(), &'static str> {
    let channel = clean_name(channel);
    if channel.is_empty() {
        return Err("Type a channel name");
    }
    if !people.iter().any(|p| p.id == person_id) {
        return Err("Pick a person first");
    }
    channels.retain(|(c, _)| !c.eq_ignore_ascii_case(&channel));
    channels.push((channel, person_id.to_string()));
    Ok(())
}

/// Remove a person and every channel alias that pointed at them.
pub fn remove_person(people: &mut Vec<VoicePerson>, channels: &mut Vec<(String, String)>, id: &str) {
    people.retain(|p| p.id != id);
    channels.retain(|(_, pid)| pid != id);
}

/// Person id for a caption line + optional track person / channel label.
///
/// Order: line `who` matching a person name → track's stored person id →
/// channel alias → none (caller may fall back to the raw channel / who string).
pub fn resolve_person_id(who: &str, track_person: &str, channel: &str, people: &[VoicePerson], channels: &[(String, String)]) -> Option<String> {
    let who = who.trim();
    if !who.is_empty() {
        if let Some(p) = people.iter().find(|p| p.name.eq_ignore_ascii_case(who)) {
            return Some(p.id.clone());
        }
    }
    if !track_person.is_empty() && people.iter().any(|p| p.id == track_person) {
        return Some(track_person.to_string());
    }
    let channel = channel.trim();
    if !channel.is_empty() {
        if let Some((_, id)) = channels.iter().find(|(c, _)| c.eq_ignore_ascii_case(channel)) {
            if people.iter().any(|p| p.id == *id) {
                return Some(id.clone());
            }
        }
    }
    None
}

/// Display / training name for a line: resolved person name, else `who`, else channel.
pub fn person_name_for(who: &str, track_person: &str, channel: &str, people: &[VoicePerson], channels: &[(String, String)]) -> String {
    if let Some(id) = resolve_person_id(who, track_person, channel, people, channels) {
        if let Some(p) = people.iter().find(|p| p.id == id) {
            return p.name.clone();
        }
    }
    let who = who.trim();
    if !who.is_empty() {
        return who.to_string();
    }
    channel.trim().to_string()
}

/// Names the Transcript "who" dropdown should offer: people first, then channel names
/// not already covered by a person.
pub fn speaker_choices(people: &[VoicePerson], channel_names: &[String]) -> Vec<String> {
    let mut out: Vec<String> = people.iter().map(|p| p.name.clone()).collect();
    for n in channel_names {
        let n = n.trim();
        if n.is_empty() {
            continue;
        }
        if out.iter().any(|o| o.eq_ignore_ascii_case(n)) {
            continue;
        }
        out.push(n.to_string());
    }
    out
}

/// Apply channel aliases onto audio tracks: matching labels get `person` set.
/// Tracks whose label is not in the alias list keep their existing `person`
/// (so renaming a linked channel does not clear the link).
pub fn apply_channel_people_to_tracks(tracks: &mut [super::editor::Track], people: &[VoicePerson], channels: &[(String, String)]) {
    use super::editor::TrackKind;
    for t in tracks.iter_mut().filter(|t| t.kind == TrackKind::Audio) {
        let label = track_channel_label(t);
        if let Some((_, id)) = channels.iter().find(|(c, _)| c.eq_ignore_ascii_case(&label)) {
            if people.iter().any(|p| p.id == *id) {
                t.person = id.clone();
            }
        }
    }
}

/// Channel label used for matching aliases (same rules as `Editor::speaker_name`).
pub fn track_channel_label(t: &super::editor::Track) -> String {
    let l = t.label.trim();
    let l = l.split_once(' ').filter(|(a, _)| a.chars().all(|c| c.is_ascii_digit() || c == '-')).map(|(_, b)| b).unwrap_or(l);
    if l.is_empty() { t.name.clone() } else { l.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::prefs::VoicePerson;

    fn alice() -> VoicePerson {
        VoicePerson { id: "p1".into(), name: "Alice".into(), language: "en".into() }
    }

    #[test]
    fn two_channel_names_resolve_to_the_same_person() {
        let people = vec![alice()];
        let channels = vec![("Microphone".into(), "p1".into()), ("Mic 1".into(), "p1".into())];
        let a = person_name_for("", "", "Microphone", &people, &channels);
        let b = person_name_for("", "", "Mic 1", &people, &channels);
        assert_eq!(a, "Alice");
        assert_eq!(b, "Alice");
        assert_eq!(resolve_person_id("", "", "Microphone", &people, &channels), Some("p1".into()));
        assert_eq!(resolve_person_id("", "", "Mic 1", &people, &channels), Some("p1".into()));
    }

    #[test]
    fn line_who_wins_over_channel_person() {
        let people = vec![
            alice(),
            VoicePerson { id: "p2".into(), name: "Bob".into(), language: "en".into() },
        ];
        let channels = vec![("Microphone".into(), "p1".into())];
        // Same channel as Alice, but the line names Bob.
        assert_eq!(person_name_for("Bob", "p1", "Microphone", &people, &channels), "Bob");
        assert_eq!(resolve_person_id("Bob", "p1", "Microphone", &people, &channels), Some("p2".into()));
    }

    #[test]
    fn track_person_survives_a_channel_rename() {
        let people = vec![alice()];
        let channels = vec![("Microphone".into(), "p1".into())];
        // After rename the alias no longer matches, but the track still holds p1.
        assert_eq!(person_name_for("", "p1", "Studio mic", &people, &channels), "Alice");
    }

    #[test]
    fn add_and_remove_person_clears_aliases() {
        let mut people = Vec::new();
        let mut channels = Vec::new();
        add_person(&mut people, "Alice", "en").unwrap();
        set_channel_person(&mut channels, "Mic", &people[0].id, &people).unwrap();
        assert_eq!(channels.len(), 1);
        let id = people[0].id.clone();
        remove_person(&mut people, &mut channels, &id);
        assert!(people.is_empty() && channels.is_empty());
    }

    #[test]
    fn speaker_choices_list_people_then_channels() {
        let people = vec![alice()];
        let names = speaker_choices(&people, &["Microphone".into(), "Alice".into(), "Mic 1".into()]);
        assert_eq!(names, vec!["Alice".to_string(), "Microphone".into(), "Mic 1".into()]);
    }
}
