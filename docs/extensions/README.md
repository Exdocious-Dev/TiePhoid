# Extensions

An extension is a program of its own that helps with the edit: an assistant to talk with, or a
tool that looks for something and suggests edits. It never runs inside Tiephoid, and nothing it
suggests happens until you press Apply.

Extensions are off until you switch them on: **Options > Extensions... > Allow extensions**.

## Connect an assistant program

For an assistant on this PC that can use Model Context Protocol servers (the local kind, started
with a command).

1. Once: in Options > Extensions, copy the command shown and add it to the assistant as a local
   server.
2. Each time: press **Connect** in Tiephoid and give the assistant the code. It works once, for
   five minutes, for one program.
3. Talk in the **Assistant** panel (View > Panels > Extensions). Say what to do and what to leave
   alone.
4. The first time it wants to look at a project, a card asks you. **Show what** shows exactly what
   it would get.
5. It suggests a list of edits. Tick the ones you want and press **Apply**. One Undo takes them all
   back.

**Stop** in the panel disconnects everything at once.

## Use an installed one (Windows)

1. Options > Extensions > **Add an extension...**, pick its `extension.json`, tick what it may do, **Install**, then switch
   it on. The Assistant panel opens.
2. If it needs to know something, such as your own key for a service, it shows a form there. **Set up** in the panel
   brings the form back later. What you fill in goes to that extension only; Tiephoid doesn't keep it, and it is never
   in the talk, the log or the project.

## Copying from the talk

Every message, list and piece of code has a **Copy** button. Or drag over the text to pick a part of it (two clicks: a
word) and press Ctrl+C. Ctrl+C, Ctrl+X and Ctrl+V work in text boxes. (Copying and pasting are on Windows only for now.)

## What an extension can and can't do

| It can, if you allow it | It can't |
| --- | --- |
| see the map of the timeline (lengths, channels, where clips, cuts and markers are) | see pictures or listen to the recording |
| read the captions and the names of markers, highlights, socials and titles | see file names or where files are |
| see how loud each channel is over time (numbers only) | get at your microphone or speakers |
| suggest edits | change anything itself, save, export, open files, change settings |
| write to you in the Assistant panel, or ask for its settings there (installed ones) | run commands or start programs through Tiephoid |

Good to know:

- What a program reads can leave your PC if that program works over the internet. That is why
  reading is asked about in every project. E-mail addresses and file paths are taken out of
  captions first; other private things people say are not.
- An assistant you connect with the code is an ordinary program on your PC: Tiephoid limits what it
  gets from Tiephoid, not what else it does. Connect only what you trust.
- Installed extensions run in a box (Windows): they can't see your files or other programs, and
  reach the internet only if you allow it. Linux has no such box in Tiephoid yet, so installed
  extensions aren't started there; connecting with the code works.
- Extensions aren't signed yet. Tiephoid shows who an extension *says* it is by, and can't check it.
- Everything asked for is in a log on your PC (Options > Extensions > What they did).

## Make an extension

Two ways: a program that connects with the code (easiest to start with: [`sample/starter.py`](sample/starter.py)), or an
installed one, described here.

A folder with `extension.json` and one program file. Anything else it needs goes in the folder too
(at most 200 files, 64 MB, no links). [`sample/`](sample/) is a complete one in a single file: it
looks for long stretches without words and suggests cutting them.

```json
{
  "format": 1,
  "id": "gap-finder",
  "name": "Gap finder",
  "version": "1.0",
  "publisher": "Your name",
  "about": "What it does, in a sentence or two.",
  "program": "gap-finder.exe",
  "needs": ["words", "suggest"]
}
```

- `id`: 3 to 40 of a-z, 0-9 and -. A new version keeps it.
- `needs`: what it may ask for: `timeline`, `words`, `sound`, `suggest`, `setup` (a form for its settings), `network`. Ask for as little as you
  can: each one is a switch the person sees.
- Every field is needed, and no others are allowed.

Add it with Options > Extensions > **Add an extension...** and pick its `extension.json`. Tiephoid
copies the folder, remembers its fingerprint, and checks it before every start: after a change, add
it again.

The box it runs in, every message, request, edit and limit, advice for assistants, and a starting program to copy are
in **[DEVELOPING.md](DEVELOPING.md)**.
