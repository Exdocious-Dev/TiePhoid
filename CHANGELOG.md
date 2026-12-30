# Changelog

What's in each version of Tiephoid, newest first. Each version's release notes are in [`changelogs/`](changelogs/).

Version numbers read **major.feature.fix**: the first steps for a major change, the second for new features and
content, the third for fixes to what is already out (1.1.0 is a feature version, 1.1.1 would fix it).

## [1.0.3]

- **Added:** Motion JPEG videos (older cameras, some webcams and capture cards), interlaced ones too, by Tiephoid's own decoder.
- **Added:** VP8 videos (older WebM files and recorded video calls), transparent ones too, by Tiephoid's own decoder, so they open on every PC and on Linux.
- **Added:** HE-AAC sound, versions 1 and 2 (small downloads, web radio, broadcasts) in full quality: only its lower half was heard before, and stereo made from one channel played as mono.
- **Added:** Apple Lossless (ALAC) sound in M4A, MOV, MP4, MKV and CAF files, and uncompressed CAF files, by Tiephoid's own decoder: every sample exact, on Linux too.
- **Added:** FLAC sound inside MKV and MP4 videos is read by Tiephoid itself, so it plays on Linux too.
- **Added:** MPEG-2 and MPEG-1 videos by Tiephoid's own decoder, interlaced ones and 4:2:2 too: `.mpg`, `.vob` (discs that aren't copy-protected), `.m2v`, `.mod` camcorder files, HDV and XDCAM in `.ts`, `.m2ts`, MOV, MP4 and MKV. Wide pictures stored narrow are shown at their right width.
- **Changed:** Find retakes puts a marker on the words themselves ("let's redo that", and each foul word) instead of areas over whole lines, finds a phrase that runs over several lines, and no longer takes lines that only sound alike for retakes. More retake phrases are known from the start.
- **Added:** Areas > Quiet times has Clear all and Confirm all under its list, for the quiet times only.
- **Added:** AVI files: Motion JPEG video with uncompressed, MP3, AC-3 or AAC sound. Cut-off or damaged files open as far as they go.
- **Added:** uncompressed sound in MOV, MP4 and MKV is read by Tiephoid itself, so it plays on Linux too.
- **Fixed:** AAC sound in some MOV files (saved by QuickTime and other programs) wasn't read, and such a video couldn't be exported.
- **Changed:** when a clip's sound can't be read, an export says which and why, not that it is still loading.
- **Fixed:** exports and proxies of videos that are full range or in the older SD colours had slightly wrong colours and contrast. Proxies made before keep them until made again.
- **Fixed:** a cut `.ts` / `.mts` camcorder clip lost its first pictures (up to the next key frame) in exports with Windows' decoder, and the picture was a frame late against the sound.
- **Fixed:** a video in which Windows' decoder finds no picture could make an export or the preview wait forever; Tiephoid's own decoder now reads it.
- **Fixed:** videos of about a second or less lost their first picture with Windows' decoder, and an export of one could begin black.
- **Changed:** exported videos say which colours they use (BT.709), so other players show them the same.
- **Fixed:** after a jump, some H.264 videos (open GOP, common in recordings made for small file size) showed wrong pictures for a while.
- **Fixed:** if the graphics card's decoder fails while playing, it is opened again, and if that doesn't help Tiephoid's own decoder carries on. The picture used to stand still.
- **Fixed:** an export carries on with Tiephoid's own decoder when the graphics card's decoder stops on the way; it used to end with an error.
- **Fixed:** HEVC videos with a second layer (such as the other eye's view of spatial videos) play their main picture only.
- **Fixed:** AV1 videos whose pictures come in several groups of tiles showed wrong pictures.
- **Fixed:** AV1 videos with several quality layers (some recorded video calls) showed the lower-quality pictures between the good ones.
- **Changed:** AV1 film grain is put on using all processor cores (a 1080p picture with grain decodes in about half the time).
- **Added:** Linux: H.264, HEVC, VP9 and AV1 (the last three also in 10-bit) decoding on the graphics card (VA-API), still being tested and off unless Tiephoid is started with `TIEPHOID_VA=1`.
- **Added:** Linux: exports in H.264, HEVC and AV1 made on the graphics card, with the same switch and also still being tested. HEVC hasn't worked on the one card tried; an export is then made in H.264 and says so.

## [1.0.2]

- **Fixed:** after going back to a part already played (a transcript line, Check words, the timeline), the picture could almost stand still until playing was back where it had been.
- **Fixed:** playback is smoother: a video of 60 pictures a second shows all of them (about one in seven was skipped), and the sound is decoded ahead, so several sound tracks no longer make it stop for a moment.
- **Fixed:** clicks on the speech model list in the Transcript panel no longer reach the preview or timeline behind it.
- **Fixed:** transcript lines keep the channel they were heard on, so renaming a channel renames its lines. Lines given a name of their own keep it.
- **Added:** a transcript line can be given any name (Name this line), so several people on one channel each get theirs. A name given once is in the list for other lines.
- **Added:** the Transcript shows where the playhead is: a flag beside the lines, a mark on the scroll bar, and Go to playhead, which scrolls the lines to it.
- **Changed:** while playing, the Transcript no longer jumps back when you have scrolled away to read elsewhere.
- **Added:** Tiephoid tells you when a newer version is out: it asks GitHub once at each start, and a small label at the bottom opens what's new and a link to tiephoid.com. Also in About > Check for Updates. It never downloads or installs by itself, and Preferences > General turns the check off.
- **Added:** New folder in the file window: makes a folder in the one open and goes into it.
- **Fixed:** transcribing again no longer doubles lines whose speaker was renamed.
- **Changed:** who says a line shows in a narrow Transcript panel too, in front of its text.
- **Fixed:** a project file with a damaged title size no longer closes Tiephoid.

## [1.0.1]

Captions from speech:

- **Added:** Whisper speech models for transcription. The model list in the Transcript panel offers each language with the sizes it can use (Tiny to Large and Turbo); a model is downloaded only when picked and checked before use, or a ggml file already on the PC is used. They run on Tiephoid's own engine, on the graphics card where it can (Windows, OpenGL 4.3), else on the processor.
- **Added:** the Whisper models' licences, in the model list and in Help > About > Licence.
- **Added:** with several sound tracks, each gets its own subtitle file ("Trip.English.srt"); Burned picks whose captions are drawn into the picture.
- **Changed:** a new transcript line (+) never goes on top of a line of the same voice: it starts where that ends. A line given to another speaker moves to after the line it sits on.
- **Fixed:** the Caption style close-up shows the whole caption, larger (the ends of lines were cut off).
- **Fixed:** Tiephoid closed when a subtitle on top of another of the same voice was dragged; it can now be dragged off.

Export and posting:

- **Changed:** the Export window plays the video as it will be written (without sound), with the file name and folder first and the progress bar at the bottom, always in view. It has two halves: Social uploading and Exporting.
- **Added:** Social uploading has a page each for YouTube, TikTok, Instagram and Facebook: shape, title, description, tags and the platform's own settings. One button makes the videos (the main one and each Social ticked, as Shorts with their own titles) in each shape the platforms need, and a post document. Posting is by hand: buttons open each platform's upload page.
- **Added:** the post document, as a PDF, text or both (Preferences > Export): a part for each video on each platform, with a copy box for each title, description, tags and file path, and links to the upload pages and the folder. Update the post document writes later changes in.
- **Added:** Preferences > Socials keeps your own descriptions and named lists of links. A description uses them by code ({Socials_YT}, {Socials}, {Contributions}), and also {Title}, {Chapters}, {Date} and the office codes; Insert code puts one in, and "How it will show" under the box shows what each fills in.
- **Added:** each platform's length and chapter rules are checked, and a window says what is wrong before the videos are made.
- **Changed:** chapters go in a description only where {Chapters} is. The chapter note says which chapters break YouTube's rules.
- **Changed:** Preferences > Export > Save to is the Videos folder or your own folder; the first clip's and the last used folder are gone. Show the folder is there when an export is done.
- **Changed:** a hidden export keeps its whole window (Ctrl+E or the bar at the bottom brings it back), and closing Tiephoid while one runs asks first.

Timeline and tools:

- **Added:** anything dragged onto the timeline shows where it will land the whole time: each piece on its channel, new channels, what moves to make room, and when a locked channel is in the way.
- **Changed:** a tool goes back to Select after doing its job with the mouse; hold Alt to keep it in hand. Preferences > Timeline > After using a tool turns this round. Crop stays in hand.
- **Added:** a tool's key pressed twice does its job at the playhead (S S, D D, G G, Shift+G Shift+G, H H, R R). Preferences > Keyboard has two keys for each tool: one picks it, the other does its job at once.
- **Added:** Shift+A is Suggest cut and Shift+G is Chapter, shown orange on their buttons and the pointer. Shift+M no longer adds a marker (G twice does).
- **Added:** Preferences > Timeline > Hold a key to mark while playing (off at first): hold the Cut area, Highlight or Social key, and what plays until the release is marked.
- **Added:** In and Out on the Media Preview (I and O while it is in use); comma inserts that part at the playhead, full stop overwrites there. In and Out on the timeline ruler drag by their edges.
- **Changed:** the snap distance is twice what it was (16 px) and is picked from a list beside the magnet.
- **Changed:** a new project starts with one video and one audio channel; files with more sounds make the others. Working on the timeline brings the Timeline Preview in front.
- **Fixed:** a key held down no longer repeats its command; stepping, zooming, undo / redo and typing still carry on while held.
- **Fixed:** while sound plays, Loop goes back to the start and +10 / -10 s jump as they should.
- **Fixed:** double-clicking a Social to rename it no longer plays it first.

Picture, tracking, titles and sound:

- **Added:** the Crop tool snaps to the preview's edges and middle, with a line showing where (Shift: free). Its handles show over the panels round the preview, a drag carries on past the edge of the screen, and a box snapped to an edge stays there while sized.
- **Added:** Subject / tracking plays the timeline and keeps to its Range (a Social, an area, between two markers, or the clip). Its settings can hide at the side to give the picture the room.
- **Fixed:** the lists in Subject / tracking's settings could not be picked from while the settings were out over the picture.
- **Changed:** Effects has three fields: Video, Audio and Colour.
- **Added:** the Title designer's text box wraps long lines and numbers each line.
- **Fixed:** in the Title designer, words placed left and right on one line no longer overlap.
- **Changed:** the Mixer has Master on the left, always in view, with narrower, restyled strips that scroll beside it. Right-click the Master fader for the playback level set in Preferences.
- **Fixed:** the Mixer's level marks were missing; the Master fader shows its playback level in percent.

The rest:

- **Added:** Ctrl+C / X / V use the system clipboard in text boxes (never a hidden pass phrase), Ctrl+Z / Ctrl+Y undo and redo there, and long boxes scroll with the mouse wheel.
- **Changed:** Preferences is half the screen it is on and no longer darkens the editor. Apply and OK show what changed and ask before saving; Cancel puts back the settings as they were when it opened.
- **Changed:** Ctrl + / Ctrl - only make the interface bigger where the window holds all of it.
- **Changed:** offices can be picked with a folder browser, and Quiet times keeps Save as profile in view.
- **Fixed:** a background job (tracking, stabilizing, syncing, reframing, scene cuts, loudness, quiet times, colour match, transcribing) that stops on a fault says so and can be started again.
- **Fixed:** damaged H.264 and MPEG-TS (.ts, .m2ts) files are refused instead of setting off a fault inside Tiephoid.
- **Fixed:** the window kept redrawing for nothing with the playhead before the first picture of a video that starts late.
- **Fixed:** the preview quality button could be clicked through a dialog over it.

## [1.0.0]

- **Changed:** there is no licence to accept any more, at the first start or when installing: Run portable starts straight away. Help > About > Licence shows the licence to read, and an install puts LICENSE and NOTICE.md beside the program.
- **Added:** tiephoid.exe carries its product name, version and copyright (Properties > Details).
- **Known:** the Windows download is not code-signed yet, because the project is too new for the free signing programme it applied to (SignPath Foundation); Windows may warn about an unknown publisher.
- **Added:** SECURITY.md, CONTRIBUTING.md and a code signing policy in the README; downloads, problem reports and ideas go through tiephoid.com.
- **Added:** releases are built by GitHub Actions from the public source, as drafts published by hand.
- **Changed:** both Support buttons (the reminder at the bottom right and Help > About > Support Tiephoid) open tiephoid.com/support; Ko-fi and PayPal are listed in SUPPORT.md and the README.
- **Changed:** voice models are separate downloads (tiephoid.com/downloads) and none is out yet; without one, speech features say so. A model is one file with its own word list; the built-in list, made only from Mozilla Common Voice sentences (CC0), is for older models without one. A model made for a newer Tiephoid asks for an update, and damaged ones are refused.
- **Changed:** the Support button and reminder are no longer a licence condition for changed versions, only a request (NOTICE.md).
- **Changed:** files dragged in from outside Tiephoid only go into the Media Library, wherever they are dropped; drag them from there onto the timeline.
- **Added:** the Marker tool (G, or Shift+G): click the timeline for a marker, Shift+click for a YouTube chapter (its name box opens). With the tool in hand, G drops a marker at the playhead and Shift+G a chapter, then back to Select. Add Chapter is in the Edit menu too.
- **Changed:** the chapters file beside an export starts with "CHAPTERS:" and uses 00:00 times, ready to paste into a YouTube description.
- **Fixed:** the Finish the edit dialog took no clicks (what was under it got them), so it could not be closed. Every dialog and popup now takes its own clicks while open, and keys no longer reach the timeline under Finish.
- **Changed:** version 1.0, shown as v1.0 beside the name.
- **Changed:** the README pictures show a new example edit (CC0 footage and music), each split down the middle: Neon Dark on the left, Neon Light on the right. The roadmap lists the bigger plans after 1.0.
- **Added:** every **?** opens a how-to: what the section is for, how to use it, and everyday examples.
- **Changed:** every close button (the window, panel tabs, dialogs, popups) is a soft red box with a white x, so the way out is always easy to see; dialogs that only had Cancel got one too (it does the same as Cancel, and hides a running export).
- **Changed:** every video with sound now opens the audio track picker as it goes onto the timeline (before, only videos with several audio tracks did), so its channel, voice and CC are set right away. Sound files, titles and silent videos still go straight on.
- **Changed:** the common tools are on the timeline bar beside the time (Select, Razor, Slip, Cut area, Volume, Highlight, Social, Speed, Keyframe, Crop), then Transcribe, Delete (Shift-click: ripple delete), Link / Unlink and Markers. The Tools panel is hidden (View > Tools brings it back) and holds the less used actions.
- **Changed:** new keys: Q Select, W Slip, E Social, R Speed, T Volume, A Cut area, S Razor (S twice: split at the playhead), D Keyframe, F Crop, G Marker, H Highlight, 1 Quiet times, 2 Transcribe, 3 Switch subject, 4 Finish. Esc always goes back to Select. Settings from before get the new keys; your other choices stay.
- **Changed:** Razor, Cut area, Highlight, Social and Keyframe go back to Select once used.
- **Changed:** tips show the name with the key on the right and a few short lines under it.
- **Added:** Preferences > Keyboard > Common key: a key (or a pen or macro-pad button) that works as Shift while held.
- **Changed:** the timeline's lane and follow / loop switches are in a Show menu at the top right of the timeline (hover to open, click to keep it open); clicks on the menu never reach what is under it.
- **Added:** a Linux download, `tiephoid-<version>-linux-x86_64.tar.gz`: unpack and run `./start-tiephoid.sh`, which first checks that this Linux can run Tiephoid (glibc version, musl, NixOS, a desktop) and says what to do if not. README-LINUX.txt inside explains the rest.
- **Changed:** a new flat look: no outlines around fields and buttons; buttons are plain fills, and hovering shows a faint green wash. Toggles and picked choices are grey with a touch of green and a tab-style line under them (green to orange in the field you're working in, grey elsewhere); options that are off have a touch of orange.
- **Changed:** every final action button (Import, Transcribe speech, Find quiet times, ...) looks the same, a plain grey button; the Library's view toggle matches Import, its search box is lighter, and Favourites is a checkbox under it.
- **Changed:** instructions written out in panels are replaced by a **?** beside the section: hover for a short hint, click for more.
- **Changed:** Transitions panel: Auto transitions on top, a Video / Sound switch, then the sections with Favourites first (empty Favourites hidden).
- **Changed:** Titles panel: Custom and Defaults lists with categories, and a round + to make a new title (Custom only shows once you have titles of your own).
- **Added:** custom-title categories: when saving a title from the designer, pick a category or type a new one; a category lasts while a title is in it.
- **Added:** captions on the preview (the CC button beside the preview quality): small white text with a black outline at the bottom, only the lines being spoken; off by default, on in the Subtitles workspace.
- **Added:** the pointer shows the tool you hold (Razor, Slip, Cut area, Highlight, Volume, Speed, Keyframe, Crop, Social, ...) on the timeline and, for Crop, on the preview.
- **Changed:** smaller icon-only tool tiles (name and key in the tip) and icon buttons with tips above the timeline.
- **Changed:** a dark edge around the preview picture.
- **Changed:** Areas > Finish acts on: checkboxes under one another (Quiet times, Cut areas, Recommendations, Markers).
- **Added:** Preferences > Quiet times: Save as profile with a name of your own (the same name replaces it), your profiles in the Profile list, and Delete for one you picked.
- **Changed:** every source file carries a copyright and SPDX licence line (GPL-3.0-or-later, with the terms in NOTICE.md).
- **Changed:** on the timeline a plain mouse wheel only scrolls up and down, never sideways (it used to go through time when there was nothing to scroll). Shift+wheel goes through time, Ctrl+wheel zooms.
- **Fixed:** on the home screen, the dividers between the fields behind it no longer show a resize cursor or move.
- **Changed:** a video (or other media) dropped on the home screen starts a new project with it and opens the editor (asking to save changes first if the open project has any), instead of adding it to the project behind the home screen.
- **Changed:** speech models are kept in your own settings folder (%APPDATA%\Tiephoid\models), which Windows keeps private to you, instead of beside the program. Models from where they were before move there by themselves. Tiephoid no longer changes any folder's permissions (Set up the folder is gone), which can look like tampering to security software.
- **Changed:** Install, Update and Repair no longer remove other copies of Tiephoid by themselves: they are listed, with a Remove these copies box that is off unless you tick it.
- **Fixed:** a model is only taken as already there when it is the same byte for byte (the same size was enough before).

## [0.4.1] (pre-release)

- **Added:** a tick on each line in the Transcript panel: click it when the line is right (correct it first if not) and it turns green, confirmed; click again to take that back (one undo step). Confirmed N / M beside it counts them and confirms every line at once.
- **Changed:** a project's confirmed lines are its voice-training material by themselves, kept up to date while you work (only saved projects; nothing is written when nothing changed). A line no longer confirmed is no longer used, and unconfirmed lines never are. "Add to training list" is gone; Preferences > Training explains the steps and shows how many of the open project's lines are confirmed.
- **Fixed:** every copy of Tiephoid uses the installed program's models folder (a copy run from elsewhere put the models beside itself).
- **Added:** voice training in the program (Preferences > Training > Train): pick the model to train (e.g. speech). It is copied first (the copy checked byte for byte), then the original is renamed with the date and time (speech-17-12-2026_14-05-33) and never changed, and the copy is trained on your confirmed material (the confirmed lines of your projects, and recordings added from files), on the graphics card when it can. About one line in six is set aside to check it: a better result stays as speech; otherwise the copy goes and the original gets its name back. It can be stopped and continued, and you can keep editing meanwhile.
- **Added:** pick the transcription model in the Transcript panel, beside Transcribe speech (kept for next time), or on Preferences > Training / Captions & Words: every model in the models folder beside the program (C:\Program Files\Exdocious\Tiephoid\models for an install for everyone), each shown by its file name. A picked model that is gone or can't be read falls back to speech. Models in the settings folder move there; setting the folder up once (one Windows prompt) makes it yours only, so your voice models stay private.
- **Added:** Browse buttons on Preferences > Training for the recording and its transcription (the .srt / .vtt beside a recording is filled in by itself).
- **Fixed:** the window to pick a file from Export was darkened and hard to read. Esc now closes that window only.

## [0.4.0] (pre-release)

- **Added:** the export format is picked for each PC (Preferences > Export > Format: Automatic, the default): AV1 where the graphics card makes it (about half the size of H.264 at the same look), otherwise H.264. Socials and vertical / portrait presets stay H.264 (every app and phone plays it). The first export in a format made by the graphics card is tried on half a second first; if the card can't make it, the export is H.264 and says why (kept, so the trial happens once per PC and again only when the card's encoders change). The Export window's Format tip says what was picked and why.
- **Added:** importing a heavy video (above 1080p, or 1080p above 45 fps) that this PC's graphics card can't decode says so, with how to keep editing smooth (Make proxy).
- **Changed:** the Subject / tracking panel's picture is much bigger: when the panel is wide, the steps and cards sit in a column of their own beside it (it scrolls by itself) and the track buttons go right under the picture. Drag the gap between them for a wider picture or wider settings; when the panel is narrow, drag the gap under the buttons for a taller or shorter picture. The sizes are kept for next time.
- **Added:** a Range for tracking (Subject / tracking > Range): keep to a Social (its in to its out), an area (its start to its end), or between two markers or chapters (From / To). Tracking stays inside it, the framing eases in and out at its ends, and keys outside it stay (e.g. another Social's framing on the same clip). It goes with the subject, is saved with the project and moves with its markers. (It replaces the panel's Source choice.)
- **Added:** the Subject / tracking panel has a scrubber of its own over the clip: markers ticked on it, Socials and areas under it, the range a band with locks at its ends. It stops at the range's ends; hold Alt to go past them (it comes back inside when Alt is let go). It snaps to markers, Socials, areas and the range (Alt: no snapping), and shows the time and the marker under the mouse.
- **Changed:** a framing now starts from the plain picture (no zoom, nothing moved: a keyframe of its own, which can be deleted) and glides onto the subject, and glides back out at its end (0.8 s each by default). Framing > Lock on at start goes straight onto the subject instead.
- **Changed:** markers and areas each get a number of their own when made (older projects' get one on opening), so a range keeps to the same ones as they move.
- **Changed:** the Colour workspace shows the picture bigger: the Inspector and looks / colour side by side at its left, nothing at its right, the timeline at full width below.
- **Changed:** the Subject / tracking panel is laid out as the steps of making a track (Box it, Track, Shape, Use it), with a line saying what to do next, and its settings in cards: Follow (the subject and what it drives), Range, Framing and Feel. Feels are ready made (Steady, Balanced, Lively, Exact; picking what it drives picks one to suit) with Fine tune for the four settings. Track both ways comes first; the Tracking workspace puts the panel big in the middle.
- **Added:** a Vertical or Zoom framing can ease in and out: it glides from the picture before it into following the subject and back out (Ease in / out, or drag the handles on the zoom curve now drawn under the panel's picture). Start here / End here make the framing start or end at the playhead (kept with the project; Whole track forgets them).
- **Added:** Clarity for framings (Any, Clear, Sharp): the zoom holds where the source would go soft (Clear: 1.5x, 2x for vertical shorts) and the subject sits a little off centre instead, where it used to zoom up to 16x near the picture's edges. The extra zoom near the edges is eased so it no longer pumps. The panel says when it holds.
- **Added:** a Zoom can write the edit's own keyframes (Framing > Writes to: The edit), so it plays in the edit and its export, not only in socials. Lead room leaves space ahead of a moving subject. The framing is written again as its settings change (Update as I change, on at first; each change is one undo step).
- **Added:** keyframes on the timeline can be dragged along their clip (Select or Keyframe tool); Ctrl+drag leaves the keyframe and puts a copy with the same look where it is let go (a key already at that frame is replaced). Undo puts it back.
- **Added:** a Workspace menu with workspaces made for each kind of work: Editing, Colour, Subtitles, Tracking, Social clipping, Assembly (rough cut), Audio mix and Review & captions. Each brings the panels that work needs, grouped in sections, the timeline lanes it uses (Subtitles: only Captions; Social clipping: every lane) and, for Colour, the Effects panel on its Colour tab. Your own workspaces keep their lanes too. (Workstations are now called workspaces.)
- **Changed:** View > Panels lists the panels in groups by the work they do (Editing, Media and looks, Captions and review, Tracking, Sound), each a list that opens beside the menu with how many of its panels show and Show / Hide every one; View > Timeline lanes turns the Captions lane, the Areas bar, Highlights and Socials on and off. Each panel's tab has a tip saying what it is for.
- **Changed:** scrubbers have one look everywhere (Timeline Preview, Media Preview, full screen, sliders): the played part in the green-to-orange fade, a ringed knob, a thicker bar under the mouse with the time there in a bubble, and the markers as ticks along the preview's bar. Progress bars (export, transcribing, quiet parts, proxies) match.
- **Added:** Panels follow their work (Workspace menu or Preferences, on at first): showing the Transcript turns the Captions lane on, the Areas panel the Areas bar, and a panel that works on the picture (Subject / tracking, Effects, Transcript, Areas) opens in a section of its own beside the Timeline Preview instead of covering it as a tab.
- **Added:** the editor's fields can be divided into sections (up to six each), side by side or stacked: drag a tab onto the edge of a field's content (left / right: side by side, top / bottom: stacked) and it gets a section of its own there, the others sharing the field evenly. Drag the gaps between sections to size them; a section closes when its last tab leaves. Workstations keep their sections (layouts saved before still open).
- **Fixed:** in the Title designer the snap points by the frame's edges (Alt shows them) weren't on the faint title-safe line at the sides; they now are (5% of the width in at the sides, 5% of the height at the top and bottom).
- **Changed:** installing on Windows is for everyone by default (Program Files\Exdocious\Tiephoid). Install, Repair and Update now gather Tiephoid into one place: other copies found (older folders, a just-me copy, a leftover registration) are removed and their settings brought along; the dialog lists them first.
- **Fixed:** the Install dialog said Install instead of Repair / Update when an old just-me registration was left over next to the copy for everyone.
- **Fixed:** deleting a custom title in the Title designer (the x or right-click > Delete) did nothing: the question was asked behind the designer's window. It now asks in the designer.
- **Added:** the Title designer's areas can be sized: drag the gaps between the presets, the stage, the settings and the keyframe timeline (kept for next time).
- **Added:** the Title designer shows where anchors hold things: the parent's anchor points (on a dotted box the gap in from its edges, where layers anchored to them actually sit), a diamond on the one used, a line to the layer and, when its keyframes move it away, the anchored place dashed with the nudge written by it.

- **Changed:** the lanes of the timeline are called channels everywhere (menus, tips, messages, Preferences): a channel holds clips; "track" now only means a stream inside a file (the audio tracks of a recording, the sound tracks of an export).
- **Fixed:** a box with words placed in it jumped up and down while being dragged (it hooked onto its own words, which move with it).
- **Added:** right-click a custom title (in the Titles panel or the Title designer) to edit or delete it (asks first). Right-click menus of the library and titles no longer let the tile under them take the click.
- **Changed:** the Title designer's layer list is a tree: a box is above what is placed in it (indented under it) and drawn behind it; a layer can only be placed in one above it in the list, and dragging moves a layer among those at its level (what it holds goes with it). Older titles are put in this order when opened.
- **Changed:** the Title designer's text box shows words lined up on their own (left, centre or right edge) where the title puts them.
- **Added:** tick boxes in titles (+ Tick): empty, a cross (not done) or a tick (done), set from the playhead on and popping in as the title plays; a "Checklist" preset of goals. A box can now also squeeze what is placed in it to fit inside it.
- **Changed:** the Title designer is tidied up and modern: presets as picture cards, a layer list with an eye (hide) and a lock for each layer and lines showing what sits in what, foldable sections, rounded -/+ steppers and icon buttons for lining up text. The stage is bigger.
- **Added:** layers have labels of their own (type one in, or double-click a layer in the list); without one a layer is still called by its first words.
- **Added:** boxes and placing layers by other layers (as in LVGL): + Box adds a panel (fill, edge, round corners) that can grow round what is in it; any layer can be placed inside another (a corner, an edge or the middle, with a gap) or outside it (above, below or beside, butting up against it) and follows it as it moves, fades or hides; its own keyframes nudge it from there. A new "Name card" preset shows it.
- **Added:** justified text (spread to both edges; the last line stays as it is), for all the lines, a line or a few words. The text box is much bigger and shows each line lined up as it will be (left, centre, right, justified).
- **Fixed:** a Global / Local library tile's right-click menu didn't open. It now does, with **Delete...** (asks first; the library's own copy of the file is deleted, an original used where it is never is); taken-out entries can be deleted too. Two copies of one file added in the same second no longer share an id.
- **Changed:** the Global and Local libraries look like the Media Library: tiles (or the list) with a thumbnail, sound wave or picture and the name under it. Drag one straight onto the timeline (no need to add it to the project first); double-click brings it into the project; right-click to use it, put it at the end of the timeline, open its info or take it out. The Global library now lives in Documents\Tiephoid\Library (or the shared offices folder's Library); an earlier one is moved there.
- **Added:** Info and notes for each library file (the i on its tile, or right-click): where it came from, the copyright and licence, the credit line, allowed uses / expiry and notes, each box as tall as its text; Enlarge makes the dialog fill the window. Saved for everyone who uses the library.
- **Fixed:** "Lower under voices" in a channel's right-click menu lowered every music channel; it now lowers only the channel it was opened on (the command of the same name still does all of them).
- **Added:** Tiephoid's files have icons of their own, told apart at a glance: the Tiephoid tile with a picture of what each holds (a project a small timeline, a template its clips as outlines, a library a shelf of books, an office a building, a title preset a T, team files a note, the preferences gears). Installing (or Repair) registers them.
- **Changed:** the preferences file is now preferences.tiepref (with its own gears icon); settings from preferences.cfg are carried over on the first start, and the old file is left for an older Tiephoid.
- **Changed:** AAC sound decodes about 40% faster (its inverse transform uses wide vector arithmetic where the processor has it; scaling without per-band powers or branches), with the same output to the last bit.
- **Changed:** the first open of a long recording is quicker (a 3-hour file with five sound tracks: sound ready after 21.5 s before, 9.9 s now): the sound is decoded while the file is still being read, AAC unpacks faster (Huffman codes looked up 9 bits at a time, bit fields read at once), and the waveform, speech levels and loudness are measured together in one pass.
- **Changed:** evening out loudness no longer decodes the clips again: their loudness steps are measured once when a file is first opened (and kept in the media cache). A 3-hour voice track: 21 s before, under a millisecond now, the same result.
- **Changed:** finding quiet times no longer decodes the voice tracks again or reads the files: the speech levels are measured once with the waveform when a file is first opened (and kept in the media cache). 20 minutes of a voice track: 2.5 s of decoding and file reading before, under a millisecond now.
- **Changed:** Opus, Vorbis, AC-3 / E-AC-3 and MP3 sound in video files now works like AAC: read from the file as it plays instead of held decoded in memory (a 20-minute track: 230 MB to under 1 MB), opened several times faster, joined to the one read of the file and kept in the media cache. The sound is the same sample for sample (AC-3 within its own random dither).
- **Changed:** a video's first open reads the file once instead of twice (the sound's pass also finds the key frames); on a long recording not yet in memory that saves a second read of the whole file. Working in the editor writes nothing to the disk (checked by a test); player.log stays under 256 KB.
- **Added:** a media cache: what opening a video finds (its key frames, its sound's overview and packet places) is kept on disk, so opening it again is near instant (a 3-hour 11 GB recording: 21 s, now 0.03 s). Key frames and compressed sound are read from the file when needed instead of held in memory (about 1.7 GB less for that recording). Limit (default 2 GB) and Clear in Preferences > Performance.
- **Fixed:** on low audio tracks a clip's volume line ran through its name; it now goes round it (on taller tracks it stays below it); with the clip starting out of view, the line no longer runs over the track names.

## [0.3.0] (pre-release)

- **Changed:** captions in a vertical export are centred in the part Shorts, Reels and TikTok leave free (above their text at the bottom, left of their buttons); long words shrink to fit. The safe-zone guide shows the same area.
- **Fixed:** titles made for widescreen were cropped at the sides in a vertical (Social) export: they move inside, and shrink only when they must.
- **Changed:** tracking is faster: pictures are decoded while others are followed, and tracking backwards decodes each stretch once.
- **Fixed:** seeking in a recording without an index whose clusters have no length read it from the start.
- **Fixed:** a new title opened out of sight in the Title designer.
- **Fixed:** the Media Library's item count is hidden where there is no room for it; the Export window says "Fill the frame" instead of "true".
- **Added:** sound that isn't cut with the video (music, ambience) is drawn where it is heard: torn at each closed area and carried on at its other side. Clicking, dragging, splitting and snapping match.
- **Fixed:** burned-in captions on a Social (vertical) export ran off both sides of the picture.
- **Fixed:** a recording cut off part way (a crash, a full disk) or with a damaged patch lost all its sound and picture; everything that can be read now plays.
- **Fixed:** Socials stayed behind when Finish or a ripple delete closed a gap before them.
- **Fixed:** stopping a track part way threw it away; what was followed so far is kept.
- **Fixed:** recovering unsaved work after a crash left the start screen up, as if nothing had come back.
- **Fixed:** clips with effects or transitions looked rough in the preview (small text lost pixels).
- **Fixed:** keys typed on the start screen (an office's name) or in a text box could work the editor behind it: switch tools, split, change the project.
- **Fixed:** Esc closes the Export and Preferences windows.
- **Fixed:** the Quiet times window grows to show its results; the chime and message at the end of a hidden export come at once.
- **Fixed:** the Export window's Range shows the length that is exported (closed areas left out).
- **Fixed:** what went wrong with files opened at the start is no longer replaced by the graphics card's name.
- **Fixed:** installing the version that is already there said a newer one was installed.
- **Changed:** green headings are sharp in the light theme; torn clips show their name only where it fits.
- **Fixed:** volume points, volume zones and placed effects stayed behind when Finish cut the areas before them.
- **Fixed:** a damaged VP9 video made of tiles could crash the program.
- **Fixed:** the Linux version builds again.
- **Fixed:** an export that hits a fault now always says so (it could seem to run forever).
- **Fixed:** clips could end up on top of each other after a Ctrl-drag to another track, or after a speed zone shortened the edit.
- **Fixed:** closing a gap could turn a volume zone, caption or title that crossed it back to front, and lose it on the next open.
- **Fixed:** deleting keyframes over a stretch leaves locked tracks alone.
- **Fixed:** voice training no longer learns a line from the wrong person's channel, and keeps the lists of other projects.
- **Changed:** Preferences > Training shows only what works; its checks no longer freeze the window.
- **Changed:** the preview no longer draws the graphics card's decoder pictures directly (off for now: it could show wrong frames and stop exports).
- **Changed:** own H.264 encoder 8×8 inverse DCT uses SSE2 for the column stage.
- **Changed:** AV1 distance-weighted compound rows use AVX2 (8-wide) when width ≥ 8.
- **Changed:** own H.264 encoder 4×4 forward/inverse DCT and luma DC Hadamard use SSE2.
- **Changed:** AV1 compound-average rows use AVX2 (8-wide) when width ≥ 8.
- **Changed:** own H.264 encoder 4×4 SATD and bi-pred / quarter-sample averages use SSE2.
- **Changed:** own H.264 encoder RD squared-error uses SSE2; calm partition motion search exits early like the 16×16 diamond.
- **Changed:** HEVC SAO band-offset rows use AVX2 gather (edge-offset AVX2 already landed); bit-exact vs scalar.
- **Changed:** VP9 scaled inter prediction uses AVX2 (inside-plane horizontal 8-tap MAC + vertical row filter); edge clamps stay scalar.
- **Changed:** AV1 scaled inter horizontal filters gather eight columns at once when every tap window sits inside the plane (was per-column MAC only).
- **Changed:** own H.264 encoder in-bounds chroma bilinear uses SSE2.
- **Fixed:** Media Preview solid green wash on first scrub/frame — NV12 share no longer draws until Y+UV are uploaded; Arc UV read uses NV12 staging (R8/RG8 plane copies left chroma at zero → BT.709 green); empty UV falls back to neutral chroma. CPU path unchanged.
- **Added:** Area tool drag marquee selects social and normal keyframes (highlight); Delete removes the set; Alt+click still removes one key. Empty span still flags a cut area.
- **Added:** Titles banner bar on the timeline (like Areas / Captions): bar height, overlapping titles stack; hidden until the first title; no Titles video track (Main only).
- **Fixed:** section Bar height chevrons (Areas, Captions, Titles) always stay the small collapsed size — no grow when expanded.
- **Added:** overlapping speaker captions — Captions bar uses one row per speaker (Areas-style); preview and burned exports stack active lines with the latest start primary; speech merge keeps cross-speaker overlaps.
- **Changed:** Areas / Captions Bar height uses expand / collapse chevrons (same icon size in both states) instead of Plus / Minus.
- **Changed:** Tools panel drops the bottom help strip; each tool shows its help as a hover tip.
- **Changed:** Areas markers: confirmed cut is red, recommended cut is pink (Socials stay light blue).
- **Changed:** VP9 unscaled inter filters use AVX2 8-wide paths (horizontal, vertical-only, and both).
- **Changed:** AV1 scaled inter horizontal filters use a contiguous 8-tap SSE MAC when taps sit inside the plane (vertical AVX2 already landed).
- **Changed:** hardware-decode NV12→planar widen uses AVX2 for Y rows and UV deinterleave (CPU path until DXGI→GL lands).
- **Fixed:** Media Foundation `IMFDXGIBuffer` used the wrong interface id — Arc Source Reader does yield DXGI NV12; DX↔GL path locks empty share textures then uploads via staging/`glTexSubImage2D` (this driver hangs Lock after a D3D write into a registered share tex). CPU `nv12_to_frame` fallback kept.
- **Added:** GPU path foundation — probe WGL_NV_DX_interop entry points at GL init, keep the shared D3D11 device for Media Foundation, open it with `wglDXOpenDeviceNV` when the driver allows (status bar notes DX interop), and a headless smoke that registers / locks a shared R8 texture (passes on this Arc).
- **Changed:** AV1 binary and ternary symbol decode use unrolled CDF compares (bit-exact vs ffmpeg on Sample_1).
- **Changed:** AV1 scaled inter prediction vertical filters use AVX2 (horizontal gather stays scalar).
- **Changed:** own H.264 encoder 8-wide partition SAD uses SSE2 `psadbw` too.
- **Changed:** HEVC explicit uni/bi weighted prediction uses AVX2 (was scalar fallthrough).
- **Added:** title text Glow — soft centred light halo (designer chip next to Drop shadow).
- **Changed:** own H.264 encoder chroma MC copies whole-sample blocks and skips edge clamps when in-bounds.
- **Changed:** own H.264 encoder quarter-pel / 16-wide partition SAD uses SSE2 `psadbw`.
- **Changed:** AV1 unscaled inter prediction uses AVX2 for integer copies and vertical filters (was a stub).
- **Changed:** HEVC fractional motion-compensation filter rows use AVX2 MACs.
- **Changed:** AV1 inverse DCT B/H butterflies use AVX2 (8-wide lanes; was a stub path).
- **Added:** OpenType GPOS PairPos (`kern` feature) for fonts without a legacy `kern` table.
- **Changed:** HEVC inverse DCT lane MACs and butterflies use AVX2 (was a stub).
- **Changed:** HEVC whole-sample motion-compensation copies use AVX2 (fractional filters still scalar).
- **Changed:** HEVC default uni/bi-prediction weighting uses AVX2 (was a stub); explicit weighted prediction still scalar.
- **Changed:** HEVC SAO edge-offset rows use real AVX2 (was a stub that fell through to scalar); bit-exact vs the scalar path.
- **Added:** Thumbnail title preset (white letters with Base Black outline); built-in title outlines / boxes use Exact Base Black `#0A120E`.
- **Added:** art-pack transitions — Brand wipe, Soft brand wipe (0.47 slant), and Dip to Base Black (#0A120E).
- **Changed:** own H.264 encoder: SSE2 whole-sample SAD (reference and packed 16×16), faster plane load, calm-motion early exit in the diamond search, and higher SAD gates before B/P partition searches (~10% faster on 720p Cinestudy at matched quality).
- **Changed:** Tiephoid’s own H.264 encoder tags exports as limited-range BT.709 in the SPS VUI (primaries / transfer / matrix = 1), and the MP4 writer adds a matching `colr` / `nclx` box on the video sample entry.
- **Added:** TrueType `kern` format 0 pair kerning (UI text and title designs) when the font ships a legacy kern table.
- **Added:** File → Export Still… writes one program frame at the playhead as PNG or JPEG (same layering / titles / burned captions as a video export; safe-zone guide never included).
- **Added:** Sequence inspector size presets (1920×1080, 1280×720, 1080×1920, 1080×1080) and a Shorts / Reels safe-zone guide on the program preview (never exported); saved as `safe=` on the sequence.
- **Changed:** QuickTime / MP4 ProRes sample entries (`ap4h`, `ap4x`, `apch`, …) are recognised as ProRes (4444 marked as having alpha); the frame decoder is still to build.
- **Changed:** code-health C2: timeline drawing lives in `timeline_draw.rs` (panels about half the size), and menu `Action` handling lives in `actions_apply.rs`; behaviour unchanged.
- **Changed:** undo snapshots share the recogniser word list through an `Arc` until an edit changes it (C7), so long talking edits stop copying tens of megabytes on every step.
- **Changed:** Clippy large-enum leftovers (C1): proxy writer `Out::Mp4` boxes the MP4 writer; the encoder’s local Pick enum keeps `Copy` with an allow note.
- **Changed:** the opt-in multi-clip export smoke test uses `../samples/Sample_1.mkv` instead of a hard-coded personal Videos path.
- **Changed:** VP9 tile columns decode on their own threads when a frame has more than one column (shared planes / mode-info; bit-exact vs ffmpeg on a 4-column 720p stream).
- **Changed:** theme leftovers (A9): highlight strip edges and resting trash, video/audio “fx” tags, and white ink on red window-close all come from `ui::theme` (both Neon themes).
- **Changed:** Clippy cleanup (C1): the two lint errors are gone, VP9 loop-filter size at chroma edges follows 8.8.3 without identical `if` arms, and style autofixes leave only two large-enum size warnings.
- **Changed:** every remaining `unsafe` block, function, and Send/Sync impl now has a SAFETY note (code health C4; comments only).
- **Fixed:** titles follow the V1 channel while and after clips are moved; partial placed effects (e.g. a blur on only part of a clip) move with their clip instead of staying behind.
- **Changed:** Subject / tracking controls sit in a content-hugging left | middle | right box (Source/Drives/Follow | Smoothness settings | Framing/Start/End) instead of a tall left stack with a void on the right.
- **Fixed:** Areas and Captions Bar height Minus / Plus stay visible (chrome fill no longer paints over them).
- **Changed:** Areas bar Socials / Highlights use the same trash-can remove control as cut / quiet / review (no X).
- **Changed:** Areas size handles show and resize by default again (no Ctrl hold); Ctrl+drag still moves the whole banner.
- **Added:** Preferences → Training page: material minutes, add from files (timing check / ~0.5 s shift), Start gated until stage 6 (no auto overnight train).
- **Added:** Transcript → Add to training list writes confirmed lines as source-timed `.tielist` pieces (cuts/speed via `src_at`; skips reverse, numbers, inaudible, cross-talk).
- **Added:** Preferences > Captions & Words → People: name list and channel→person links so “Microphone” and “Mic 1” feed the same voice; track keeps the person when renamed. (One shared personal model for now.)
- **Fixed:** shrinking Areas bar height still shows open/closed ranges (thin lines in the strip plus track tints / ruler flags); Bar height control uses shrink / grow wording (not “fields”).
- **Changed:** Areas bar markers (Socials, Highlights, quiet / cut / review) stagger so overlaps stay visible; confirmed quiet + recommended cuts stay linked; minimized bar still shows thin range lines; Socials tint the tracks light blue like Highlights.
- **Fixed:** clip volume line stays below the audio clip name so it does not cover the label.
- **Changed:** Transcript “who” defaults to the only speech channel when there is one; with several, a compact dropdown (same style as Caption style’s font pick).
- **Fixed:** Socials follow moved / cut clips the same way Highlights do.
- **Fixed:** Transcript → Clear all no longer panics (stale line count after emptying captions); selection / edit state is cleared with the lines.
- **Added:** transcript lines can be confirmed (type, Enter, or Transcript → Confirm all lines); only confirmed lines count as voice-training material. Imports stay unconfirmed until you agree.
- **Fixed:** Captions → Transcribe loads the speech model on the speech worker (not the UI thread), so the window stays responsive while the ~24 MB `.tiem` is read.
- **Fixed:** Split / Razor keep the full blue social key list on both pieces (not trimmed to each piece’s in/out), so Social export still eases across the cut.
- **Added:** every transcript line knows who says it: set from the channel when transcribing or importing, changed with a click in the Transcript, saved in the project.
- **Fixed:** hardware decode no longer hangs on H.264 High 10 / High 4:2:2 / High 4:4:4 (Media Foundation open then stuck in ReadSample); those streams use Tiephoid’s own decoder so preview works (Hi422FREXT17).
- **Fixed:** H.264 4:4:4 leftovers — I_PCM sets chroma `nzc_c444` for CAVLC nC (lossless_cavlc 50/50); MBAFF skips 8x8 mid chroma edges like progressive (mbaff10 / interlaced8 bit-exact).
- **Fixed:** STT dead-code CI break — unfinished Conformer scaffolding removed; BPE sidecar `--bpe-train` keeps train/save/reload; proxy ACCESS_VIOLATION wording is honest (mitigated, needs smoke); transition frame budget restored to 20 ms.

## [0.2.3] (pre-release)

- **Fixed:** preview / proxy quality switches join player workers, cancel blocked hardware reads, and Release Media Foundation readers synchronously under a D3D gate (mitigates the ACCESS_VIOLATION at 0x0 / BEX64 race; still needs a live proxy-switch smoke on this PC).
- **Fixed:** unit tests never spawn Explorer / xdg-open from `office::open_folder` or `sounds::open_folder` (`cfg!(test)` gate).
- **Fixed:** H.264 MBAFF chroma deblock uses the 4:4:4 edge map only for ChromaArrayType 3 again; 4:2:0 / 4:2:2 keep the earlier interlaced path (Hi422FREXT17 / FREXT19). Transform-bypass lossless outside 4:4:4 is refused with a message instead of decoding silently wrong.
- **Fixed:** turning a clip’s proxy off no longer flips the offline flag (same null-call race as the preview quality switch); it only flushes that media’s players and caches.
- **Added:** STT scaffolding — checkpoint average (`--avg-speech`), BPE sidecar (`--bpe-train`), SSL masked-mel dry-run (`--ssl-pretrain`), opt-in VAD (`TIEPHOID_STT_VAD=1`), opt-in FP16 infer (`TIEPHOID_STT_FP16=1`). WER gate for train noise remains ready-to-run (`--wer-gate`); no overnight train in this release.
- **Added:** timeline visibility chips for Captions, Highlights and Socials (default on; left of Snap). Off hides the lane / strips and their hit areas. Remembered in the project and as Preferences start defaults.
- **Added:** Preferences > Performance > Proxies: editable proxy disk limit (default 20 GB). Size estimated like Export (bitrate × time). Warns from 80% of the limit; stops new proxies that would exceed 100%; keeps ~2 GB free on the drive; removes partial files. Export’s free-space caution also considers that 2 GB spare.
- **Changed:** Captions → Transcribe (and `--transcribe`) run the speech network on the GPU when OpenGL compute is available (same shaders as training); CPU only if the GPU is absent or `TIEPHOID_STT_CPU=1`. Beam / CTC stay on the CPU.
- **Changed:** edit proxies prefer H.264 MP4 (graphics-card encoder when Hardware video encoding is on, else Tiephoid’s own H.264). JPEG `.tiepx` only if MP4 will not open, or `TIEPHOID_PROXY_JPEG=1`. An old `.tiepx` of the same stem is removed when an MP4 finishes.
- **Added:** Areas timeline bar under the ruler (like Captions): one lane holds Socials, Highlights, and cut / quiet / review banners; tracks below keep tint / hatch; ruler keeps flags. Toolbar **Areas** chip hides the bar; Captions / Highlights / Socials chips still filter kinds.
- **Changed:** far-left ▶ on the Areas or Captions banner only expands or minimizes that timeline strip (stays visible when minimized). It does not open the Areas field, Captions window, or Transcript. Double-click an area banner toggles the Areas field only; open Transcript via a caption / Captions label click or the top-right menus.
- **Changed:** Subject / tracking panel: Framing + Start/End zoom stacked on the right; Smoothness / Still zone / Search / Looks per second in one aligned ± column; a little more spacing.
- **Changed:** form controls across Export, Caption style, Subject tracking, Colour, Inspector, Preferences, Quiet times and the Title designer: multi-option picks (more than two) use compact dropdowns with the usual green-to-orange outline; labels sit right-aligned on a shared centre line; checkboxes show a clearer on state; colour sliders keep a reserved unit width so values do not jump the layout.
- **Fixed:** compact form dropdowns open and pick again (lists were drawn under dialogs, and never in detached Export / Preferences / Designer / Quiet windows).
- **Fixed:** shot / social export framing matches the Subject panel preview: the timeline is drawn at the sequence size (where Vertical / Zoom keys were written), then filled into the vertical frame — so the subject stays centred instead of sitting offset to the side.
- **Added:** remove Vertical / Zoom tracking without deleting the clip: right-click → Remove vertical / zoom tracking, or Subject panel → Clear framing keys (also Keyframe tool Alt+click on a blue diamond). One undo.
- **Added:** **Socials** on the timeline (ranges for Shorts / Reels / vertical export): blue strips with a phone badge and green-to-orange outline, Social tool, Mark menu; Vertical / Zoom tracking writes **blue social keyframes** (orange keys stay for normal edits). Normal export ignores blue keys; exporting a Social compounds orange + blue, defaults to vertical 9:16 with Fill, and keeps the subject centred. Export Range picks Whole, In–Out, or each Social. Subject Source can be the selected clip or a Social.
- **Changed:** Preferences copy refreshed (Export sizes match the Export window, Timeline explains Socials, clearer Performance / Import help).
- **Added:** H.264 High 4:4:4 Predictive (full-resolution chroma, CABAC and CAVLC, Intra and Inter, deblocking, transform-bypass lossless with the 8.5.15 horizontal/vertical residual) decoded by Tiephoid itself, bit for bit against ffmpeg on progressive streams (incl. 8- and 10-bit lossless CABAC). Interlaced 4:4:4 no longer aborts; bit-exact MBAFF deblock and CAVLC lossless on long clips are still open.
- **Fixed:** exporting (and playing) interlaced / MBAFF High 4:4:4 H.264 no longer fails when deblocking panics (`index out of bounds` in the deblock job); that was aborting 9:16 and other exports of those clips.
- **Fixed:** Subject / tracking defaults to Vertical (lock onto someone in the clip); Overlay with no sticker selected says so clearly (Drives is not changed quietly).
- **Fixed:** after Update or Repair (especially install for everyone), the done page offers **Launch Tiephoid** again, not only Close.

## [0.2.1] (pre-release)
- **Added:** Switch tracked subject here has a shortcut (T by default; changeable in Preferences > Keyboard).
- **Fixed:** tracked subjects stay on both pieces after a Razor or Split (the right piece gets its own copies).
- **Changed:** Follow its turn also turns titles and path-mask points with the subject (box / ellipse masks stay upright); a title layer keeps its own rotation animation.
- **Changed:** the tracking panel's zoom readout warns when enlargement asks for more than the source holds sharply against the edit's frame; vertical 9:16 uses its own enlargement bands so a plain 1080p short is not marked soft.
- **Changed:** each tracking look's coarse search can use several cores.
- **Fixed:** Open folder in the file manager only accepts a real folder (a file or missing path is refused), so a shared-office path cannot be handed to Explorer as a file.
- **Added:** tracking points and several subjects: on the tracking preview drag a box around a subject or click a point; each clip keeps its subjects and their paths (saved with the project, undoable). Their paths show on the preview, live while tracking.
- **Added:** the vertical 9:16 crop and a new Zoom follow the tracked subject, with a push-in from a start zoom to an end zoom; Switch here hands the framing from one subject to another at the playhead (eased).
- **Added:** correcting a track: drag the subject's marker where it should be, then Apply or track again from there; a strip under the preview shows how sure the track was over the clip (green, orange, red where it lost the subject).
- **Changed:** a new tracker: follows small and distant subjects, finds a subject again after it was hidden, can follow its size and its turn (an overlay grows and turns with it), with a Looks per second setting; tracking can be stopped.
- **Fixed:** tracking back from the playhead found no pictures.
- **Changed:** README rewritten for newcomers: why Tiephoid, clearer getting started, and what you can do.

## [0.2.0] (pre-release)
- **Fixed:** cutting a clip with the Razor or Split (S) no longer puts a transition on the cut: the clip's own transitions stay at its ends.
- **Added:** Auto transitions (Transitions panel, a section closed until you open it): on / off for the whole project, then per kind of cut (Razor slices, Split, Quiet times, Cut areas, Filler words, Edit by text, Suggested cuts, Delete In to Out / ripple delete, Multicam switches) whether it gets a transition and a sound, each with its own sound level. Razor and Split are off by default. Random picks come from a seed made with the project and saved with it, so they stay the same (the preview is the export); New seed re-rolls them. Add to every cut and Remove all transitions work on the whole project.
- **Added:** five subtle transition sounds for small changes: Page slide, Page slide soft, Rub, Blow and Suck (quieter than the others, to sit under speech). Folders from before get new built-in sounds once; one you delete stays deleted.
- **Added:** the Subject / tracking panel's preview shows what following does: the followed subject's box moving along its path, the part a vertical 9:16 crop or a zoom (1x to 6x) around it keeps (the rest dimmed), lines and arrows showing which way and how far the frame moves, and how much the kept part is enlarged. Only on the panel's own preview; the program monitor stays clean.
- **Fixed:** HEVC pictures the stream marks as not to be shown (pic_output_flag, no_output_of_prior_pics) no longer appear as extra frames, and parameter sets may now come in any order: all 147 ITU HEVC version 1 conformance streams decode bit for bit, with the right pictures shown.
- **Added:** every HEVC range extension tool (RDPCM, cross-component prediction, transform skip rotation and contexts, extended precision, persistent Rice adaptation, CABAC bypass alignment, chroma QP offset lists, high precision weighted prediction, larger transform skip) and HEVC up to 16-bit, also with chroma at another depth than luma: all 49 ITU range extension conformance streams decode bit for bit.
- **Fixed:** HEVC with wavefront parallel processing and tiles together could not be decoded.
- **Added:** 4:2:2 H.264 (High 4:2:2, 8 and 10-bit, as many pro and mirrorless cameras record), progressive and interlaced, decoded by Tiephoid itself bit for bit against ffmpeg and the ITU conformance streams.
- **Fixed:** interlaced H.264 (MBAFF) with constrained intra prediction could show wrong colour in a few blocks; every ITU conformance stream in the set now decodes bit for bit (44 of 44).
- **Added:** AV1 film grain (the grain an encoder took out is put back, as the stream asks) and AV1 superres (frames coded narrower and widened on decode), bit for bit against ffmpeg. Every other AV1 tool was checked the same way with streams that force it on.
- **Fixed:** monochrome AV1 video could stop the preview.
- **Added:** HEVC in 4:2:2, 4:4:4, 12-bit and monochrome (the range extension formats, as x265, cameras and screen recorders write them) is decoded by Tiephoid itself, bit for bit against ffmpeg. Streams using the rarer range-extension coding tools say which tool is missing.
- **Fixed:** some HEVC streams (B-frames with 8x4 / 4x8 blocks) could show smeared blocks: a merge candidate was compared with leftovers of a list it doesn't use.
- **Added:** 10-bit H.264 (High 10, as cameras and screen recorders write it) is decoded by Tiephoid itself, bit for bit against ffmpeg (CABAC and CAVLC, B-frames, weighted prediction, interlaced, very low quantizers).
- **Added:** compound clips: select several clips and right-click > Make a compound clip; they show as one block that moves, splits and deletes as one clip (a split cuts all of them). Open shows its clips again, Break apart gives them back as they were. Saved with the project, one undo step each.
- **Changed:** an adjustment layer grades everything under it as one picture (overlays, picture-in-picture and the black around them together), in the preview and in exports, instead of each clip on its own.
- **Added:** titles can follow a subject: in the Subject / tracking panel choose Title, select the subject's clip and track; the title at the playhead moves with the subject, each layer keeping its place relative to it (its keyframes over the tracked stretch).
- **Added:** the **Subject / tracking** panel (a tab beside the previews; Window > Show All Panels brings it into an older layout): the subject's clip at the playhead, drag a box around the subject, then track forward, back or both ways. Its path shows over the picture (green where the tracker was sure, orange where it wasn't); it drives an overlay's place, the clip's mask or the vertical reframe. Smoothness, a still zone and the search reach set how it follows: eased, without jitter or snapping.
- **Added:** three tools: **Speed** (G: drag across a clip for a speed ramp, click for one or for a point on it), **Keyframe** (E: click a clip to keyframe its picture there; click a diamond to go there, Alt+click removes it) and **Crop / position** (C: on the program preview, drag the selected clip to move it, a corner to resize, a side to crop, Alt+drag to turn; a keyframed clip changes its keyframe at the playhead).
- **Changed:** Finish opens a small dialog: cut the flagged areas, and (on by default) cut music and ambience that runs past the end of the video and titles, with a short fade-out.
- **Changed:** after installing, updating or repairing, **Launch Tiephoid** starts the installed copy and closes the window that installed it (asking to save unsaved work first), so no old window is left open.
- **Changed:** tools for the left hand: Select A, Razor R (was Split), Cut area F, Highlight H, Volume V, Slip W (Q stays Quiet times, S splits at the playhead); settings from before get the new tool keys once. The Tools panel shows its groups as rows (Flow is the option).
- **Changed:** the Tools panel no longer has Marker and Finish (right-click the time bar: Add a marker here; Finish is the timeline's button), the Ripple trim tool (Alt+drag with Select) or the Suggest tool (Cut area with Ctrl held suggests); Match colours, Reframe, Track the shape and Follow what's under it left the Edit menu (clip menu, Inspector and keys).
- **Changed:** speed ramps are simpler: the clip menu has Add speed ramp, the ramp's own menu Add speed point here; the first and last points' speeds can be set in the Inspector (Alt+click a point) and hold before / after the ramp, so an end point at 2x keeps the clip at 2x (the step and ramp-preset entries are gone).
- **Added:** interlaced H.264 made of field pictures (TV recordings, camcorders, 1080i transport streams) is decoded by Tiephoid itself, bit for bit against the ITU conformance streams (frames and fields mixed, CAVLC and CABAC, B fields with spatial and temporal direct). Interlaced H.264 with MBAFF (frame / field macroblock pairs, as x264 and many camcorders write it) is decoded too, bit for bit against the ITU MBAFF streams, also mixed with field pictures.
- **Added:** adjustment layers (Edit menu, a key, or a video track's menu > Adjustment): their look grades every clip under them.
- **Added:** a clip over another one can follow what's under it (stickers, logos, picture in picture), and tracking can run back from the playhead to the clip's start.
- **Added:** multicam view: every angle at once in the program monitor (Grid, or a key) while cutting.
- **Added:** speed zones, like volume zones: drag the zone's middle up for faster or down for slower, add points (right-click) for fast, a step into slow motion and back in one zone; the edit gets shorter or longer to fit, while the timeline stretches where the zone plays: the clip keeps its width and nothing shifts on screen as you drag (only the playhead goes faster or slower through it). A zone on the main video moves the whole edit with it: tracks that follow cuts, titles, areas, markers, In / Out and placed effects (also over gaps), while independent tracks (music, ambience) stay free; captions, volume zones and beats always follow the sound they belong to. Alt+click a point (or the clip's Inspector) for exact moments and speeds. Speed ramps now make zones instead of cutting the clip into pieces.
- **Added:** Transcript: a Clear all button, all the way left of +.
- **Changed:** Help > Uninstall asks first (a tick box and its own button; Cancel is the main one); before, it uninstalled straight away.
- **Changed:** Edit the video by its text cuts the words from the timeline at once (the clips close up), deleting a line (x) cuts its speech too, and it keeps working after cuts (the word times now move with every cut).
- **Changed:** Transcribe listens only to tracks marked CC Captions, and doesn't run when none is (no more transcribing game sound or music); Censor mutes only CC tracks.
- **Changed:** Cut fillers cuts only filler words (Quiet times finds the silences).
- **Changed:** one Link / Unlink button above the timeline (it links clips from different groups, or unlinks a linked group).
- **Changed:** the status bar is always shown (its hide switch is gone). Caption style shows only the large close-up (no frame preview, no magnifier).
- **Changed:** deleting something that can't be undone asks first: an autosave, a title or Quiet times preset, a workstation, proxies (one or all). A file taken out of a library can be put back (Taken out > Put back).
- **Changed:** importing a folder or many files reads them in the background with a progress line; a damaged file is named and skipped instead of closing the program.
- **Changed:** timeline marks, tags and warning text take their colours from the theme (deeper on Neon Light).
- **Fixed:** renaming or removing a recent project missed it when its path came in another form (short names, letter case); this also failed the tests on GitHub's Windows machines.
- **Fixed:** with a speed zone, changing the clip's speed scales the zone (right length, no jump at its edges); Reverse removes the zone (it says so, Undo brings it back); Hold the last frame, Replace media and Mark the beats follow the zone; B-roll and titles over the clip stay on their footage; a dragged point stays under the pointer; Quiet times and scene detection follow the zone exactly; a ramp to the end keeps its speed when the clip is lengthened.
- **Changed:** Reframe for vertical pans calmly (it holds still while the subject stays near the middle); Match colours refuses a black or flat picture instead of guessing.

## [0.1.4] (pre-release)
- **Added:** Cut fillers (Transcript > Check, or a key you set): "um", "uh" and long pauses cut as areas in one step, exactly where the recogniser heard them (the words' times are now kept with the captions); from an .srt they're suggestions to look at. Filler words and the pause length: Preferences > Captions.
- **Added:** Edit the video by its text (Transcript): with it on, words deleted from a line are cut from the timeline (fixing a word only retypes it); one undo puts them back.
- **Added:** Lower under voices (an audio track's menu, or a key): the music gets volume zones wherever someone on a Voice track talks, bridged between sentences, at your volume-zone level.
- **Added:** Mark the beats (a music clip's menu): beat ticks on the ruler that clips snap to, so cuts land on the beat.
- **Added:** export presets per platform with their loudness: YouTube, Shorts / Reels / TikTok, Instagram feed (4:5, and square 1:1 as a size), Podcast; a Loudness row (as mixed, -14, -16 or -23 LUFS) measures the whole mix first and keeps peaks under -1 dB.
- **Added:** a long export (over 20 s) chimes and flashes the taskbar when it's done (Preferences > Export can turn it off).
- **Added:** Hold the last frame (clip menu, Inspector or a key): a still of the clip's last picture after it, the rest of the edit moving along; its length in Preferences > Timeline.
- **Added:** in the Media Library: favourites (right-click, a star on the tile, a Favourites filter); Use the original / Use the proxy per file; Find moved files...: pick one missing file where it is now and the others are found in that folder and the folders inside it.
- **Added:** templates for intros and outros: Save as template (clip menu, Edit menu or a key) keeps the selected clips and the titles over them in the office's or the global library; Library > Use puts one at the playhead of any episode.
- **Added:** speed ramps (clip menu, Inspector or keys): from the playhead the clip eases into slow motion, back to 1x or up to 2x, the rest of the edit moving along; the ramp's length and the slow-motion speed in Preferences > Timeline.
- **Added:** Match colours (clip menu, Inspector, Edit menu or a key): a clip's brightness, contrast, gamma, warmth, tint and saturation set so it looks like the clip before it (or the other selected clip).
- **Added:** Hum removal (50 or 60 Hz, found from the clip, with its overtones) and Click removal in Effects > Clean-up.
- **Added:** Team notes can be answered (Reply) and marked Done (they leave the ruler; Hide done in the Team dialog).
- **Added:** multicam: Make multicam from the selected clips (one per camera, synced), then cut between the angles while playing with the buttons under the program monitor or keys (Preferences > Keyboard > Multicam); the cuts are ordinary clips on a Multicam track.
- **Added:** Reframe for vertical (clip menu, Inspector, Edit menu or a key): the clip pans with keyframes to keep its subject in a 9:16 picture (a vertical sequence also scales it to fill the frame).
- **Added:** MP2 sound (MPEG audio Layer II: TV recordings, DVDs, camcorder transport streams, .mp2 / .mpa files) is decoded by Tiephoid itself; MP2 tracks show their real rate and channels.
- **Added:** HEVC video in transport streams (.ts / .m2ts / .mts); seeking in transport streams starts cleanly at a key frame.
- **Added:** Tiephoid's H.264 decoder handles long-term reference pictures, every reference-marking operation, gaps in frame numbers, picture order count type 1 and constrained intra prediction (checked bit for bit against the ITU conformance streams).
- **Added:** Track the shape (clip menu, Inspector or a key): a clip's mask, e.g. a blur over a face, follows its subject from the playhead to the clip's end, as keyframes.
- **Added:** working together in an office: a save never overwrites someone else's newer save (it asks: keep both, replace theirs with theirs kept in Backups, or open theirs); a project with no unsaved changes opens the other person's newer save by itself; the status bar's Team pill shows who else is on the episode and opens the Team dialog, where you take the episode or a part of it (work orders, shown in the office's episode list) and leave notes for everyone, also about a moment (shown on the timeline's ruler). When you changed different things, saving offers Merge: your changes and theirs in one save (theirs kept in Backups).
- **Changed:** speech-to-text is faster on PCs with several cores: the 30-second pieces of a recording are recognised side by side (one core left free for playback), with the same words as before and less memory per piece.
- **Added:** Linux: Preferences lists the graphics card's video decoders (VA-API, loaded only if installed); decoding through them comes next, Tiephoid's own decoders play everything meanwhile.
- **Added:** libraries: the Media Library's Library view holds music, sounds, pictures and titles kept for re-use, Global (every project, in the work folder) or Local (this office, or this project outside an office); small files are copied in, videos referenced where they are; each entry shows who added it and when, with a notes field (where it came from); removals are kept (who and when). Importing music asks which files to keep in a library (a tick per file).
- **Changed:** every panel is usable wherever it is docked (checked in wide, tall and small places); long clip names end in "..."; the Transcript's text can be made larger (A- / A+, Ctrl+wheel) and starts larger in a wide, short place.
- **Changed:** Title designer handles: the body moves; the centre handle moves (with Shift it turns the layer about its centre, in 30 / 15 / 10 / 5 / 1 degree steps the further out, then freely); the outer handles resize from the point of the layer sitting on an anchor point (else its centre), text and pictures in proportion, Shift stretching a picture only the way it is dragged (any time: it starts again from how it was).
- **Fixed:** the Title designer's preview plays its sounds (Play played the picture only); a song in a title stops at the title's end, faded out.
- **Changed:** saving a custom title always asks for its name: the same name replaces it, a new name saves a copy of its own; nothing is saved before.
- **Fixed:** sounds placed in titles play on the timeline straight away (the player didn't notice a title's sounds until something else changed); holding the mouse still in the Title designer reliably lists the layers under it (small jitter ignored; the list stays open after the release; moving while held closes it and moves the layer).
- **Fixed:** in the Title designer, + Text (and Duplicate / Delete) overwrote the text already there with the new layer's words, which could also crash it; the existing text now stays exactly as it was, and new text layers no longer land exactly over one already there.
- **Changed:** text in the Title designer always resizes in proportion; pictures keep their shape too (the smaller of the two sizes dragged out) unless Stretch is ticked.
- **Added:** with Tiephoid already installed, the install button says Update (an older version) or Repair (this one) and shows what is installed: keep it as it is (updated / repaired in place, nothing to set) or remove it and install again with fresh choices, bringing the settings and data kept beside the old install along if wanted.
- **Added:** the Title designer has its own Undo / Redo (Ctrl+Z, Ctrl+Y or Ctrl+Shift+Z, and buttons): a whole drag or a burst of typing is one step.
- **Added:** in the Title designer, holding the mouse still on the stage for a second lists every layer under it (e.g. text under a picture) to pick from; the selected layer stays the one moved inside its box until another is chosen; clicking empty space selects nothing.
- **Changed:** resizing in the Title designer: Shift at the press or during a drag; about the centre (both sides move); a side handle changes the width or the height alone, a corner both on their own (Width / Height steppers too, with Original shape).
- **Changed:** the Title designer's panel follows the selection: nothing selected offers quick adds (text, picture, sound); a picture has a colour tint (with its strength), Mirrored and Fill the frame; layers reorder by dragging a row's grip (the top one in front), Duplicate copies one.
- **Added:** a copy that isn't installed opens with one window: Welcome, then Run portable (accept the licence, run as it is, settings beside it), Install, or Cancel. Nothing else opens before.
- **Added:** Install / Update: the licence the first time; an update keeps the installed choices and, if the licence changed since it was accepted, shows only what changed. Installs for everyone go under Program Files\Exdocious, just for you under your user folder (only the part after that can change), or a folder of your choice; installed copies always open .tieproj projects; check boxes and option buttons instead of chips; the outcome is shown in the window (no message box).
- **Added:** the install window is a small window of its own (its own title bar: drag it, minimise, close); Browse... picks the folder like the file manager, with New folder to make folders inside folders; each install choice starts from its own default folder; the desktop shortcut is on by default.
- **Changed:** uninstalling removes exactly what was installed (just-for-you installs remove the program right after it closes).
- **Changed:** both Support buttons open the support page that comes with Tiephoid (until its website is ready).

## [0.1.3] (pre-release)
- **Fixed:** on Linux, FLAC files couldn't be imported (they were measured by Windows only); Tiephoid reads their length itself now, on every system.
- **Fixed:** playing backwards on a slow PC could show a picture several frames too early for a moment; it now waits for the right one.
- **Fixed:** the graphics card's decoder's frames are read only when the whole frame is really in its buffer (Windows 8 and later say how big it is).
- **Added:** every push is built and tested on Windows and Linux (GitHub Actions).
- **Changed:** Tiephoid is free and open source: GNU GPL version 3 or later, with additional terms (NOTICE.md) that keep Help > About > Support Tiephoid and the support reminder in every copy; no purchases. A plain notice says the authors aren't responsible for hardware failures or lost data.
- **Added:** Preferences > General > Your name: needed when the offices folder is on another computer (a network share), so the people sharing it see who did what; each person gets their own file in the shared folder's Users folder, and Preferences lists who works there.
- **Added:** Export warns when the drive may not have room for the file.
- **Fixed:** a damaged picture (PNG) can no longer unpack into gigabytes of memory.
- **Tested:** small video and sound files of every format Tiephoid decodes are part of its tests: the video decodes are the reference's bit for bit, FLAC sample for sample, the others within 40 dB; damaged projects and offices are loaded and drawn thousands of times without a crash; a save killed at any moment leaves a whole file.
- **Fixed:** a failure in a background job (a decoder on a damaged file, a thumbnail) no longer closes Tiephoid: the job stops and says so, the editor carries on.
- **Fixed:** exports are written to a ".part" file and replace the target only when complete, so a failed or cancelled export never destroys an earlier file of that name; exporting onto one of the project's own media files is refused.
- **Fixed:** damaged H.264, VP9 and AV1 streams declaring impossible picture sizes are refused instead of asking for huge amounts of memory.
- **Fixed:** the Title designer's pictures: its file browser now says it is choosing a picture (PNG or JPEG), opens inside the designer's own window (no more folders that wouldn't open until it was closed and reopened), and the designer under it no longer takes its clicks.
- **Added:** sounds in titles can be dragged along the designer's time bar and right-clicked (louder, quieter, swap, move to the playhead, remove); "From a file..." brings in a sound of your own (copied into the sounds folder).
- **Fixed:** transition blocks are drawn above the clips on both sides of a cut; right-click menus on titles (and every timeline menu) take their clicks and keys first, nothing under them reacts.
- **Added:** a new chapter opens a small box to name it; right-click a marker's flag on the ruler to rename it, make it a marker / chapter / foul, or delete it.
- **Changed:** areas' resize handles (with their times) show only while Ctrl is held, so a click on a banner never resizes by accident; Alt+click a banner to see the area in the Inspector (kept or cut, start and end a frame at a time, note, transition, remove).
- **Changed:** Caption style keeps its sample in view while its settings scroll below it, with a close-up of the caption (letters, outline, box and shadows large) on two lines; the Colour tab keeps its picture in view the same way.
- **Fixed:** offices, autosaves, preferences, layouts and title presets are saved the way projects are (a temporary file forced to the disk, then swapped in), so a crash or power cut mid-save no longer leaves one half-written; projects too are now forced to the disk before they replace the old save.
- **Fixed:** damaged MP4 / MOV files can no longer hang Tiephoid or ask for huge amounts of memory (box sizes past the end of the file, billions of declared samples); a recording cut short still opens.
- **Fixed:** two people adding an episode to a shared office at the same moment get a folder each; project and office files over 256 MB / 16 MB are refused instead of read whole; an out-of-range LUT size is refused cleanly.
- **Fixed:** a failure inside a decoder's worker threads waits for the others to stop before it is reported, and empty writes from Windows' encoder are handled safely.
- **Linux:** files can be dragged in from the file manager (X11 drag and drop, XDND 5), as on Windows; Preferences > Playback lists the sound devices (ALSA, also PulseAudio / PipeWire's) to choose from; the picture is drawn on the graphics card (OpenGL through GLX), and popups open as windows of their own (TIEPHOID_INLINE_POPUPS=1 keeps them inside).
- **Better stabilization:** besides side-to-side and up-and-down shake, a clip's turning and zooming shake is measured and steadied, and rolling-shutter skew (the picture leaning while the camera pans) is taken out when the clip shows how fast its sensor reads; the zoom that hides the edges is worked out from the corners.
- **Changed:** H.264 exports use Tiephoid's own encoder wherever the PC has no hardware encoder (instead of Windows' software one); with one, the graphics card stays the fast path. The encoder now has every tool of the High profile it uses (also B pictures in 8x8 blocks and motion blocks down to 4x4: about 1% smaller on busy footage), and decodes its references with slices and deblocking on several cores (about 10% faster).
- **Added:** transparent WebM video (VP9 with alpha, e.g. animated lower thirds and stings): Tiephoid's own decoder reads the transparency, and the clip lays over what is below it in the preview and the export.
- **Changed:** setting up several sound tracks: the Baseline first (the channels every track starts with; ticking one there ticks it in every track), then a section per track that opens to tick any of its channels, and a handle to drag the tracks into order (the first plays first).
- **Faster:** H.264 pictures made of several slices decode their slices side by side (Tiephoid's own encoder writes them that way): its exports about 10% faster, and another 5-10% from taking an almost perfect prediction straight away.
- **Added:** waveforms show the clips' effects: volume, fades, keyframes and the channel's level at once, and the sound after filters, noise reduction, compressor, placed and channel effects (worked out in the background after a change). Preferences > Timeline > Effects in waveforms (on; turn it off on a slow PC).
- **Changed:** dropping an effect on a clip puts it on the whole clip; Shift+drop places it over a part (3 s, drag its ends); Alt+drop puts it on the whole channel (a sound effect into the channel's own effects, a picture effect on every clip of the channel).
- **Added:** an Fx button on each audio channel: a small window with the channel's level and pan and its own effects (low / high cut, noise reduction, noise gate, compressor, de-esser, limiter), each with a tick and a slider, on everything on the channel. Saved with the project, in the preview and the export.
- **Changed:** the channel flags (voice, captions, linked / independent) show as icons, with tips.
- **Fixed:** noise reduction placed over part of a clip did nothing (only whole-clip noise reduction worked); it now cleans that part, faded in and out with it.
- **Fixed:** playback could lag just after a transition between two parts of the same file (the picture waited while the first decoder caught up): it now carries on from the decoder already playing that part.
- **Added:** a volume line on every audio clip (Select tool): drag it up or down to set that clip's level (-30 to +12 dB, the value shows while you drag; double-click for 0 dB), handy for evening out channels.
- **Fixed:** starting to move a clip no longer pushes the clips after it along: where it came from closes up (what followed moves into the space), and it goes in where you drop it.
- **Changed:** moving clips on the timeline places them the way dropping a file does: dropped in the middle of other clips they go in between (what follows moves later), Alt cuts at the drop point first, Ctrl puts them on free channels (or new ones), Shift turns snapping off. Media never goes onto the Titles channel: moved or dropped there, it gets a video channel of its own.
- **Added:** several sound tracks in one export (Export > Sound > Several tracks), e.g. one per language: the baseline channels (music, ambience, effects) go in every track, each track adds its own (its language's voice). The tracks carry their names (players offer them by name; the first plays first); as WAV, one file per track.
- **Added:** before exporting, if any channel is muted or soloed, Tiephoid says which and asks: Cancel, Continue as it is, or Unmute all (undoable).
- **Changed:** the names typed in the import track picker name the channels (timeline tracks; captions use them for the speaker); the clips keep their file's own name (and the sound track's, for files with several), so it's clear where each came from.
- **Added:** Tab / Shift+Tab move between the text boxes of every dialog and popup (round the box).
- **Fixed:** damaged AV1 data no longer freezes the decoder.
- **Better exports:** Tiephoid's own H.264 encoder now meets the chosen bit rate (it came out about 30% under, so the picture was worse than it could be): e.g. 720p at 2 Mbit/s went from 46.2 to 47.2 dB. B pictures choose each macroblock by its real cost too (about 1-3% smaller), the new Intra 8x8 prediction makes files another 3-7% smaller, macroblocks split in two or four (16x8 / 8x16 / 8x8, each part with its own motion) another 6-15% (most on busy footage), P pictures can predict from the picture before the last too (about 1%), and B pictures split macroblocks in two as well (1-3%), all at the same quality.
- **Fixed:** with Tiephoid's own encoder, video at 23.976 / 29.97 fps drifted from the sound (about a quarter second an hour): frame times are now exact.
- **Smoother:** playing backwards starts refilling its frames early enough for the decoder's speed (the hitch on AV1 1080p60 halved), and frames decoded on the way to a jump are kept for going back.
- **Fixed:** after jumping back while playing, the picture could stay stuck (only key frames) while the sound played on: the graphics card's reader is opened again when it fails, and exact playback is never given up for good. Player problems are noted in player.log in the settings folder.
- **Fixed:** damaged H.264, HEVC and E-AC-3 data no longer freezes or crashes the decoders (found by a new damaged-data test).
- **Smaller exports:** Tiephoid's own H.264 encoder makes files about 10% smaller at the same quality: all chroma and 16x16 prediction modes, better 4x4 mode choices, and each macroblock decided by its real cost (squared error and CABAC bits).
- **Added:** Tiephoid's own E-AC-3 (Dolby Digital Plus) decoder: E-AC-3 sound in MKV, MP4 and MPEG-TS, and .eac3 / .ec3 files, no longer goes through Windows (which played it about 7 dB too loud); spectral extension and the adaptive hybrid transform included, 7.1 streams play their 5.1 mix. (Enhanced coupling, rarely used, isn't supported yet: such sound plays through Windows where it can, otherwise Tiephoid says so; it's a feature request.)
- **Fixed:** playback could start stuttering badly (after full screen, or a pause) when the Source monitor showed the file the Program was playing: each now has its own player. The picture also follows the sound clock more evenly.
- **Offices:** listed by when they were made, newest first, with a button to turn the order round; in the New office form Tab moves between the boxes and Enter in any box makes the office; the supervisor's pass phrase is optional (no phrase: an office without a supervisor).

## [0.1.2] (pre-release)
Release notes: [changelogs/v0.1.2.md](changelogs/v0.1.2.md).
- **Added:** Tiephoid's own VP9 decoder: WebM / MKV / MP4 VP9 video (YouTube, browsers, OBS) plays frame by frame and exports on PCs without a VP9 graphics-card decoder and on Linux (8 to 12 bits, 4:2:0 to 4:4:4); key-frame previews use it everywhere.
- **Fixed:** exporting 4:4:4 or 4:2:2 video no longer smears its colours.
- **Added:** Tiephoid's own Opus decoder: .opus files and Opus sound in WebM, MKV and MP4 (YouTube downloads, OBS and voice recordings) no longer go through Windows. Music, speech and mixed streams, mono to 7.1; speech decodes bit for bit like the reference decoder, music to within its rounding.
- **Added:** Tiephoid's own AC-3 (Dolby Digital) decoder: AC-3 sound in camera files, MKV, MP4 and MPEG-TS, and .ac3 files, no longer goes through Windows (mono to 5.1, coupling, all sample rates). Matches the reference decoder sample for sample (to float rounding; its random fill for silent bands differs by design).
- **Faster:** exports work out effects on the graphics card: grades, LUTs, blur and sharpen, masks, green screen, blend modes, picture-in-picture and turning, every transition, fades, titles and burned-in captions, with our own shaders. A busy 4K edit exports about 10 times faster (3 -> 29 frames a second), busy 1080p about 3 times; the file is exactly the same as from the CPU. Plain cuts still go the direct way. Preferences > Performance > Export effects with the graphics card (on).
- **Added:** stabilization: right-click a video clip > Stabilize steadies a shaky shot (the shake is measured, the camera's path smoothed, and the picture zoomed in just enough to hide the edges, at most 12%). Undoable, saved with the project, in the preview and the export. On a test clip with heavy shake, frame-to-frame jumps fell about 10 times.
- **Added:** scene detection: right-click the time ruler > Find scene cuts marks every cut to a new shot in the selected video clips (all of them if none is selected) with a marker, as one undo step. Finds the same cuts as ffmpeg's scene filter; a short transition counts once.
- **Fixed:** logging out or shutting down with unsaved changes keeps them: they are offered again at the next start (Windows and Linux). Linux: the window reports its process (for "force quit" and window grouping), command-line output piped into other tools no longer ends with a crash report, and the shortcut search hint in Preferences fits. Linux no longer needs libX11 just to start: without it (or without a display) a message says what is missing, in a desktop dialog when there is no terminal; without sound the status bar says so plainly.
- **Smaller exports:** Tiephoid's own H.264 encoder now uses CABAC, the 8x8 transform and B pictures (High profile): about 17% smaller on calm video and 38% smaller on busy 1080p at the same quality, and faster (720p exports at about 65 frames a second). Checked against the reference decoder picture by picture.
- **Added:** Tiephoid's own Vorbis decoder: Ogg Vorbis files and Vorbis sound in WebM / MKV no longer go through Windows (same samples as the reference decoder, to float rounding).
- **Faster:** hardware decoding now really runs on the graphics card (before, Windows quietly decoded in software): 4K plays at 170-190 frames a second with it, 4K exports run at about 60 (was 48), and the CPU is left free for effects.

## [0.1.1] (pre-release)
Release notes: [changelogs/v0.1.1.md](changelogs/v0.1.1.md).
- **Added:** Tiephoid's own H.264 video encoder, so exports no longer need anything from Windows or the graphics card: Export > Format H.264 > Own encoder (also used by itself on PCs without an H.264 encoder, and on Linux, where exporting works for the first time). It makes standard H.264 (Constrained Baseline) that plays everywhere, with quarter-sample motion, 4x4 and 16x16 intra prediction, skipped blocks, deblocking and a bit rate target; 720p exports at about 58 frames a second. Checked against the reference decoder picture by picture. Command line: `--h264-encode <in.yuv> <W>x<H> <fps> <out.mp4> [qp | 4000k]`.
- **Faster:** H.264 decodes several pictures at once (each starts as soon as the rows it predicts from are finished): busy 1080p60 plays at about 234 frames a second on the CPU (was 69), 4K at about 67 (was 20). Same picture bit for bit.
- **Faster:** AV1 decodes several frames at once (each starts as soon as the one before is read, and waits only for the pictures it predicts from), and each frame is read on one thread while others rebuild its pixels row by row: busy 1080p60 plays at about 67 frames a second on the CPU (was 44), OBS recordings at about 130 (was 99), 4K at about 21 (was 12.5). Same picture bit for bit.
- **Faster:** HEVC files with wavefront rows (x265's default) read their rows on all cores, several pictures are finished at once, and the transform and SAO filter are quicker: 4K plays at about 36 frames a second on the CPU (was 23). Same picture bit for bit.
- **Added:** "Bring the joy home: support Tiephoid" at the right of the (slightly taller) status bar: opens the support page, glows softly for a few seconds now and then (still in between), its x hides it for the rest of the session.

## [0.1.0] (pre-release)
- The first public preview: see the [release notes](changelogs/v0.1.0.md) for everything it does.
- Also in it (noted later): karaoke captions; older PCs: OpenGL 2.1 or CPU drawing, Light preview, hardware H.264 previews, Windows 7-era system calls.
