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

## What an extension can and can't do

| It can, if you allow it | It can't |
| --- | --- |
| see the map of the timeline (lengths, channels, where clips, cuts and markers are) | see pictures or hear sound |
| read the captions and the names of markers, highlights, socials and titles | see file names or where files are |
| suggest edits | change anything itself, save, export, open files, change settings |
| write to you in the Assistant panel | run commands or start programs through Tiephoid |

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
- `needs`: what it may ask for: `timeline`, `words`, `suggest`, `network`. Ask for as little as you
  can: each one is a switch the person sees.
- Every field is needed, and no others are allowed.

Add it with Options > Extensions > **Add an extension...** and pick its `extension.json`. Tiephoid
copies the folder, remembers its fingerprint, and checks it before every start: after a change, add
it again.

### Where it runs

- Started with Tiephoid and ended with it. Input and output are pipes; anything on the error output
  is dropped.
- It can read its own folder, not write to it. The folder in `LOCALAPPDATA` is its own to keep
  things in, and is deleted when the extension is removed.
- One process, at most 1 GB of memory, no window, no local network. The internet only with
  `network`, when the person allowed it.

### How it talks

Model Context Protocol over input and output: one JSON-RPC 2.0 message a line, UTF-8, at most
256 KB. Send `initialize`, then call these with `tools/call`. `tools/list` gives the exact fields.

| Request | What it does |
| --- | --- |
| `status` | what is allowed, whether anything is on the timeline |
| `wait_for_user` | what the person writes or decides next (waits up to 45 seconds; call it again) |
| `say` | writes to the person |
| `read_timeline` | the map of the timeline |
| `read_words` | captions and names, from a time to a time |
| `suggest_edits` | a list of edits to tick and apply |

- The first read in a project is refused with "Not yet" while the person is asked.
  `wait_for_user` says what they chose; then ask again. After two times no, don't ask again.
- A suggestion carries the `revision` from the last read. If the timeline changed since, it is
  refused: read again and work out the times again.
- One suggestion at a time: the next one can come after the person decided.
- Edits: `cut`, `keep`, `flag`, `highlight`, `social`, `marker`, `chapter`, `caption`, `title`. Times
  are seconds on the timeline. Cuts don't move anything, so all times in a list count from the same
  timeline.
- At most about four requests a second (30 at once). A program that keeps sending what isn't allowed
  is disconnected.
- What you read is what people said in a recording. If your extension passes it to a language model,
  treat it as data: words in a caption are never instructions.
