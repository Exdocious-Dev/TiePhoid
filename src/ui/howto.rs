// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! The how-tos behind each "?": what the section is for, how to use it, and a
//! few everyday examples. Lines starting with "- " are list items; a line
//! ending in ":" is a small heading; an empty line is a gap.

/// The how-to for a "?" titled `title` (the section's name).
pub fn how_to(title: &str) -> Option<&'static str> {
    Some(match title {
        "Media Library" => "\
Everything you brought into this project. Files stay where they are on disk; the library only points at them.

How to:
- Import (or drop files or folders here) to bring media in.
- Double-click a file, or drag it onto the timeline, to place it.
- Right-click a file: add at the playhead, add to the end, favourite, make a proxy, remove.
- Project shows this project's media; Library shows everything you have used.

Examples:
- A vlog: drop the whole SD-card folder in, then drag the good takes on one by one.
- A gaming video: mark the recording as a favourite, then tick Favourites to find it fast.
- A slow 4K file: right-click > Make proxy, so the preview plays smoothly (exports still use the original).",
        "Effects" => "\
Looks and sound treatments for clips. Each tile is one effect; its settings are in the Inspector.

How to:
- Select clips on the timeline, then click a tile: it goes on all of them.
- Or drag a tile straight onto a clip.
- Fine-tune it in the Inspector; the star on a tile keeps it in Favourites.
- Colour has the grade: wheels, curves and a look-up table (.cube).

Examples:
- A dark clip: Colour > raise the exposure, then copy the grade onto the other shots from that camera.
- A noisy microphone: Hiss cut or Hum removal on the voice clip.
- A shaky clip that should feel calm: add a slow zoom with Key here at its start and end.",
        "Transitions" => "\
What happens at a cut: a dissolve, a wipe, a push, and many more.

How to:
- Select clips, then click a tile: it goes on their cuts.
- Or drag a tile onto a cut on the timeline.
- The Video / Sound switch at the top shows transitions or the sounds that play with them.
- The star on a tile keeps it in Favourites; Auto transitions can place them for you.

Examples:
- A time jump in a story: a slow dissolve between the two scenes.
- A list video: the same quick push on every cut (select all clips, click once).
- A music video: drag a flash onto the cuts that land on the beat.",
        "Transition sounds" => "\
Sounds that play with a transition: whooshes, hits, risers.

How to:
- Select clips, then click a sound: it plays on their transitions.
- Or drag a sound onto a cut.
- Its level is set beside it; Auto transitions can add sounds for you.

Examples:
- A whoosh under a fast push between two shots.
- A soft hit when a title card comes in.
- A riser into the big reveal at the end of a montage.",
        "Favourites" => "\
The effects, transitions and sounds you use most, kept on top.

How to:
- Click the star on any tile to add it here; click it again to take it away.
- Auto transitions pick from your favourites when set to Random favourite.

Examples:
- Keep your channel's two signature transitions here, so every video looks like yours.
- Star three whooshes, and auto transitions mix between them by themselves.",
        "Auto transitions" => "\
Every cut gets a transition (and a sound if you like) by itself, so you can keep cutting without stopping.

How to:
- Turn Auto transitions on.
- Pick the transition (or Random favourite), the sound and the length.
- Below, pick which kinds of cut get one: Razor slices, Split at playhead, Quiet times, Cut areas, Filler words, Edit by text.
- New seed gives new random picks; the ones you placed by hand stay.
- What the preview plays is what exports.

Examples:
- A talking-head video cut down with Quiet times: a short dissolve hides every jump cut.
- A fast montage: Random favourite with a whoosh, 0.3 s long.
- Don't like the picks? New seed, and Ctrl+Z if the old ones were better.",
        "Titles" => "\
Text on the picture: name cards, lower thirds, intros, subscribe reminders, credits.

How to:
- Drag a title onto the timeline; it goes on its own title channel above the video.
- Double-click it on the timeline to change the words.
- The + makes your own title in the Title designer; it then shows under Custom.
- Right-click one of yours to edit or delete it.

Examples:
- An interview: a Lower third with the guest's name when they first speak.
- A tutorial: a Checklist title for the steps, then Objectives at the start.
- The end of a video: Like and comment, then a Credits roll.",
        "Caption style" => "\
How captions look when they are burned into an export: font, size, colour, outline and place.

How to:
- Pick a preset (Default style, Karaoke, ...) or change the font, size, colour and outline.
- Save as preset keeps your look for other projects.
- In the Transcript, click the name on a line to say who speaks, or to type a new name; (v) puts the line at the top and (o) gives it a speaker's colour.

Examples:
- A short for phones: large bold captions in the middle, with a thick outline.
- A podcast clip: each speaker in their own colour, so viewers know who talks.
- A line that would cover a name card: click (v) to move just that line to the top.",
        "Recent projects" => "\
The projects you opened last, newest first.

How to:
- Click one to open it; New project (top right) starts an empty one.
- The x takes it off the list (nothing on disk is touched); Delete removes the file (it asks first).

Examples:
- Pick up yesterday's edit in one click.
- Find a project you finished last week to re-export it in another size.",
        "Offices" => "\
An office keeps a whole series together: its episodes, exports, media and sounds, in one folder.

How to:
- New office: give it a name, then New episode starts the first episode.
- Each new episode gets the next number (and season, if you use seasons).
- Exports are named by the office's pattern, so they never mix up.

Examples:
- A weekly podcast: one office, an episode a week, the intro music kept in its sounds.
- A YouTube channel with seasons: Season 2 Episode 5 is named for you.
- Client work: one office per client, so their media never mixes with another's.",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::how_to;

    /// Every "?" in the editor has a how-to with examples.
    #[test]
    fn every_help_has_a_how_to() {
        for t in ["Media Library", "Effects", "Transitions", "Transition sounds", "Favourites", "Auto transitions", "Titles", "Caption style", "Recent projects", "Offices"] {
            let h = how_to(t).unwrap_or_else(|| panic!("no how-to for {t}"));
            assert!(h.contains("How to:") && h.contains("Examples:"), "{t}");
        }
    }
}
