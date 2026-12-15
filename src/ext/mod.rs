//! Extensions: outside programs that may talk to the person and suggest edits.
//!
//! How it is kept safe (each part says more):
//! - off until switched on; nothing ever listens on the network;
//! - never loaded into Tiephoid: each is a program of its own. Installed ones
//!   are boxed in (`boxed`) and start only if their files are still the ones
//!   accepted (`packs`); others come in once with a one-time code (`link`);
//! - a short fixed list of requests, checked to the letter (`rules`, `json`);
//!   no files, commands, settings, exports or saves among them;
//! - reading is asked about in every project, with the exact text to look at;
//! - edits are only suggested; the person ticks and applies them (one undo step);
//! - every request is in a log on this PC; Stop ends everything at once.
//!
//! This file keeps the connections and the talk. What the requests do with the
//! edit is in `app::assist`.

pub mod boxed;
pub mod bridge;
pub mod json;
pub mod link;
pub mod packs;
pub mod rules;

use json::{obj, s, Json};
use link::{AtDoor, Door, Duplex, In, Wire};
use packs::{Pack, Store};
use crate::ui::textfield::TextField;
use rules::{answer, fail, Ask, Edit, Field, FieldKind, Msg, Perm, Perms};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Requests at once, and how many more each second.
const BURST: f64 = 30.0;
const PER_SEC: f64 = 4.0;
/// Mistakes (nonsense, too many requests) before a program is let go.
const STRIKES: u32 = 60;
/// Lines handled per connection and frame (the editor stays smooth whatever comes in).
const PER_FRAME: usize = 8;
const KEEP_NOTES: usize = 400;
const LOG_BYTES: u64 = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Waiting,
    Yes,
    No,
    /// Not asked any more (the program left, another project).
    Over,
}

/// A suggestion as the person sees it.
#[derive(Clone, Debug)]
pub struct Suggestion {
    pub n: u32,
    pub title: String,
    pub why: String,
    /// Each edit, and whether it is ticked.
    pub edits: Vec<(Edit, bool)>,
    /// The timeline it was made for.
    pub revision: String,
    pub state: Answer,
    /// What came of it ("4 of 6 applied").
    pub result: String,
}

/// A line of the talk in the Assistant panel.
#[derive(Clone, Debug)]
pub enum What {
    /// From Tiephoid itself.
    Info(String),
    They(String),
    You(String),
    /// Something it read: what, the exact text, shown or folded.
    Sent { what: String, text: String, open: bool },
    /// Asks to read (the exact text it would get now).
    MayRead { perm: Perm, text: String, open: bool, state: Answer },
    Suggest(Suggestion),
}

#[derive(Clone, Debug)]
pub struct Note {
    /// Never reused (widgets hang on it).
    pub id: u64,
    /// The connection it belongs to, and its name.
    pub from: u64,
    pub who: String,
    pub what: What,
}

/// An installed extension's settings form while it is open. What is typed
/// lives here until it is sent to the extension, nowhere else.
pub struct Form {
    pub id: u64,
    pub title: String,
    pub about: String,
    /// What it asks for, the box to type in, and the choice picked.
    pub fields: Vec<(Field, TextField, usize)>,
    pub since: Instant,
}

/// One connected program.
pub struct Session {
    pub key: u64,
    pub name: String,
    /// The installed extension it is (None: it came with the code).
    pub id: Option<String>,
    pub can: Perms,
    /// What it may read in the project that is open now.
    may: Perms,
    wire: Wire,
    /// What it will hear at its next wait_for_user.
    inbox: Vec<Json>,
    wait: Option<(Json, Instant)>,
    room: (f64, Instant),
    strikes: u32,
    pub form: Option<Form>,
}

impl Session {
    fn hear(&mut self, e: Json) {
        if self.inbox.len() < 200 {
            self.inbox.push(e);
        }
    }
    pub fn listening(&self) -> bool {
        self.wait.is_some()
    }
}

/// The door while it is open.
pub struct Waiting {
    door: Door,
    pub code: String,
    pub until: Instant,
    /// Said when a wrong code was tried.
    pub wrong: Option<String>,
}

type Starting = Receiver<Result<Arc<dyn Duplex>, String>>;

/// Everything about extensions while Tiephoid runs.
#[derive(Default)]
pub struct Ext {
    pub store: Store,
    /// Their folder; None until `load` (then nothing runs or is saved).
    home: Option<PathBuf>,
    pub door: Option<Waiting>,
    pub sessions: Vec<Session>,
    starting: Vec<(String, Starting)>,
    /// The extension the person switched on just now: the panel comes up for it.
    fresh: Option<String>,
    /// Why an extension isn't running (id, why).
    pub trouble: Vec<(String, String)>,
    pub notes: Vec<Note>,
    /// The connection the person writes to.
    pub to: u64,
    next: u64,
    next_suggestion: u32,
    pub log: Vec<String>,
    /// Something to say in the status bar.
    pub notice: Option<String>,
    /// Someone connected: the Assistant panel comes up.
    pub show: bool,
    pub ui: PanelUi,
}

/// A place in the talk: the line of it, which text there, the character.
pub type Place = (u64, usize, usize);

/// The Assistant panel's and the Extensions page's own state.
#[derive(Default)]
pub struct PanelUi {
    pub field: crate::ui::textfield::TextField,
    pub scroll: i32,
    pub content: i32,
    /// Keep to the newest line.
    pub follow: bool,
    /// When the list last got something new (its cards moved).
    pub moved: Option<Instant>,
    /// The Copy button that was pressed last, and when (it says so for a moment).
    pub copied: Option<(u64, Instant)>,
    /// Text of the talk picked with the mouse: from, to (either way round).
    pub picked: Option<(Place, Place)>,
    /// The mouse button is held since it was pressed in the talk's text.
    pub picking: bool,
    /// The last press there (a second one soon after picks the word).
    pub pressed: Option<(Place, Instant)>,
    /// The panel was drawn since the last look (else nothing stays picked).
    pub drawn: bool,
    /// "Add an extension" was pressed: the file browser opens.
    pub browse: bool,
    /// A package looked through, to accept or not; what it may do, ticked.
    pub pack: Option<(Pack, Perms)>,
    pub error: String,
    /// "Remove" pressed once for this extension.
    pub removing: Option<String>,
}

/// A program's name in the log: always in quotes, so none can pass for "You" or Tiephoid there.
pub fn theirs(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "'"))
}

fn now_text() -> String {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    // Days to a date (proleptic Gregorian, counted in 400-year blocks from 1 March 0000).
    let (z, sec) = ((t / 86_400) as i64 + 719_468, t % 86_400);
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} UTC", sec / 3600, sec / 60 % 60, sec % 60)
}

impl Ext {
    /// Reads what was accepted before and starts what is switched on.
    pub fn load(&mut self, home: PathBuf) {
        self.store = Store::read(&home);
        self.home = Some(home);
        let ids: Vec<String> = self.store.list.iter().filter(|i| i.on).map(|i| i.m.id.clone()).collect();
        for id in ids {
            self.start(&id);
        }
    }

    /// Something is connected, coming or going: keep looking.
    pub fn live(&self) -> bool {
        self.door.is_some() || !self.sessions.is_empty() || !self.starting.is_empty()
    }

    pub fn save(&mut self) {
        let r = match &self.home {
            Some(h) => self.store.write(h),
            None => return,
        };
        if let Err(e) = r {
            self.notice = Some(format!("The extension settings couldn't be saved: {e}"));
        }
    }

    pub fn log_path(&self) -> Option<PathBuf> {
        self.home.as_ref().map(|h| h.join("log.txt"))
    }

    /// A line in the log (on this PC only; the older half is let go when it's full).
    pub fn write_log(&mut self, who: &str, what: &str) {
        let line = format!("{}  {who}: {what}", now_text());
        if let Some(p) = self.log_path() {
            use std::io::Write;
            if std::fs::metadata(&p).is_ok_and(|m| m.len() > LOG_BYTES) {
                let _ = std::fs::rename(&p, p.with_extension("old.txt")); // else it just grows on
            }
            let r = std::fs::create_dir_all(p.parent().unwrap_or(&p)).and_then(|_| std::fs::OpenOptions::new().create(true).append(true).open(&p)).and_then(|mut f| writeln!(f, "{line}"));
            if r.is_err() && self.notice.is_none() {
                self.notice = Some("The extensions' log couldn't be written".into());
            }
        }
        self.log.push(line);
        if self.log.len() > 200 {
            self.log.remove(0);
        }
    }

    pub fn note(&mut self, from: u64, who: &str, what: What) -> u64 {
        self.next += 1;
        self.notes.push(Note { id: self.next, from, who: who.to_string(), what });
        if self.notes.len() > KEEP_NOTES {
            // (Open questions stay.)
            if let Some(i) = self.notes.iter().position(|n| !matches!(&n.what, What::MayRead { state: Answer::Waiting, .. } | What::Suggest(Suggestion { state: Answer::Waiting, .. }))) {
                self.notes.remove(i);
            }
        }
        self.ui.follow = true;
        self.ui.moved = Some(Instant::now());
        self.next
    }

    // ----- the main switch, the door -----------------------------------------

    pub fn switch(&mut self, on: bool) {
        if self.store.on == on {
            return;
        }
        self.store.on = on;
        self.save();
        self.write_log("You", if on { "switched extensions on" } else { "switched extensions off" });
        if on {
            let ids: Vec<String> = self.store.list.iter().filter(|i| i.on).map(|i| i.m.id.clone()).collect();
            ids.iter().for_each(|id| self.start(id));
        } else {
            self.stop_all("extensions were switched off");
        }
    }

    /// Opens the door: shows a new code and waits for one program.
    pub fn connect(&mut self) {
        match link::door_name() {
            Ok(n) => self.connect_at(&n),
            Err(e) => self.notice = Some(format!("Couldn't open the link: {e}")),
        }
    }

    pub fn connect_at(&mut self, name: &str) {
        if !self.store.on || self.door.is_some() {
            return;
        }
        let r = link::new_code().and_then(|code| Door::open(name, &code, link::DOOR_SECS).map(|door| (code, door)));
        match r {
            Ok((code, door)) => {
                self.door = Some(Waiting { door, code, until: Instant::now() + Duration::from_secs(link::DOOR_SECS), wrong: None });
                self.write_log("You", "opened the link for one program");
            }
            Err(e) => self.notice = Some(format!("Couldn't open the link: {e}")),
        }
    }

    pub fn cancel_connect(&mut self) {
        self.door = None;
    }

    // ----- installed extensions ----------------------------------------------

    pub fn running(&self, id: &str) -> bool {
        self.sessions.iter().any(|x| x.id.as_deref() == Some(id)) || self.starting.iter().any(|x| x.0 == id)
    }

    /// Starts an accepted extension (checked and boxed in first, on a thread of its own).
    fn start(&mut self, id: &str) {
        let (Some(home), Some(i)) = (self.home.clone(), self.store.list.iter().find(|i| i.m.id == id).cloned()) else { return };
        if !self.store.on || !i.on || self.running(id) {
            return;
        }
        self.trouble.retain(|t| t.0 != id);
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let r = packs::checked(&home, &i).and_then(|dir| boxed::start(&dir, &i.m.program, &i.m.id, i.allow.has(Perm::Network)));
            let _ = tx.send(r); // nobody waiting any more: dropped, which ends it
        });
        self.starting.push((id.to_string(), rx));
    }

    /// On (starts now and with Tiephoid) or off.
    pub fn turn(&mut self, id: &str, on: bool) {
        let Some(i) = self.store.list.iter_mut().find(|i| i.m.id == id) else { return };
        i.on = on;
        let name = i.m.name.clone();
        self.save();
        self.write_log("You", &format!("switched \"{name}\" {}", if on { "on" } else { "off" }));
        if on {
            self.fresh = Some(id.to_string());
            self.start(id);
        } else {
            self.stop_extension(id, "you switched it off");
        }
    }

    /// What a program that connects with the code may do (those connected now too).
    pub fn allow_guest(&mut self, p: Perm, yes: bool) {
        self.store.guest.set(p, yes);
        let can = self.store.guest;
        self.save();
        self.write_log("You", &format!("{} programs that connect to: {}", if yes { "allowed" } else { "no longer allow" }, p.title().to_lowercase()));
        for x in self.sessions.iter_mut().filter(|x| x.id.is_none()) {
            x.can = can;
            x.may = x.may.and(can);
        }
    }

    pub fn allow(&mut self, id: &str, p: Perm, yes: bool) {
        let Some(i) = self.store.list.iter_mut().find(|i| i.m.id == id).filter(|i| i.m.needs.has(p)) else { return };
        i.allow.set(p, yes);
        let (can, name, on) = (i.allow, i.m.name.clone(), i.on);
        self.save();
        self.write_log("You", &format!("{} \"{name}\" to: {}", if yes { "allowed" } else { "no longer allow" }, p.title().to_lowercase()));
        for x in self.sessions.iter_mut().filter(|x| x.id.as_deref() == Some(id)) {
            x.can = can;
            x.may = x.may.and(can);
        }
        // The internet is a wall of the box: it takes a new box.
        if p == Perm::Network && on {
            self.stop_extension(id, "its box is made again");
            self.start(id);
        }
    }

    pub fn install(&mut self, p: &Pack, allow: Perms) -> Result<(), String> {
        let home = self.home.clone().ok_or("no settings folder")?;
        self.stop_extension(&p.m.id, "a new version is put in");
        self.store.install(&home, p)?;
        if let Some(i) = self.store.list.iter_mut().find(|i| i.m.id == p.m.id) {
            i.allow = allow.and(i.m.needs);
        }
        self.save();
        self.write_log("You", &format!("installed \"{}\" {} (not signed, fingerprint {})", p.m.name, p.m.version, &p.hash[..16]));
        Ok(())
    }

    pub fn remove(&mut self, id: &str) -> Result<(), String> {
        let home = self.home.clone().ok_or("no settings folder")?;
        self.stop_extension(id, "you removed it");
        self.write_log("You", &format!("removed \"{id}\""));
        // (Its program may take a moment to be gone; its files can't go before.)
        let mut r = self.store.remove(&home, id);
        for _ in 0..20 {
            if r.is_ok() || !home.join(id).exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
            r = self.store.remove(&home, id);
        }
        boxed::forget(&home.join(id), id);
        r
    }

    fn stop_extension(&mut self, id: &str, why: &str) {
        self.starting.retain(|x| x.0 != id);
        let keys: Vec<u64> = self.sessions.iter().filter(|x| x.id.as_deref() == Some(id)).map(|x| x.key).collect();
        keys.iter().for_each(|k| self.end(*k, why));
    }

    // ----- connections -------------------------------------------------------

    /// Ends everything now.
    pub fn stop_all(&mut self, why: &str) {
        self.door = None;
        self.starting.clear();
        let keys: Vec<u64> = self.sessions.iter().map(|x| x.key).collect();
        keys.iter().for_each(|k| self.end(*k, why));
    }

    pub fn end(&mut self, key: u64, why: &str) {
        let Some(i) = self.sessions.iter().position(|x| x.key == key) else { return };
        let x = self.sessions.remove(i);
        self.over(Some(key), "it isn't connected any more");
        self.write_log(&theirs(&x.name), &format!("disconnected ({why})"));
        self.note(key, &x.name, What::Info(format!("{} is disconnected: {why}.", x.name)));
        if self.to == key {
            // (Something half written for it never goes to another program by itself.)
            let next = self.sessions.last().filter(|_| self.ui.field.text.trim().is_empty());
            self.to = next.map_or(0, |x| x.key);
        }
    }

    /// Open questions of a connection (or all) are closed.
    fn over(&mut self, key: Option<u64>, why: &str) {
        for n in self.notes.iter_mut().filter(|n| key.is_none_or(|k| n.from == k)) {
            match &mut n.what {
                What::MayRead { state, .. } if *state == Answer::Waiting => *state = Answer::Over,
                What::Suggest(g) if g.state == Answer::Waiting => {
                    g.state = Answer::Over;
                    g.result = format!("Not applied: {why}");
                }
                _ => {}
            }
        }
    }

    pub fn join(&mut self, name: String, id: Option<String>, can: Perms, wire: Wire) -> u64 {
        self.next += 1;
        let key = self.next;
        self.write_log(&theirs(&name), &format!("connected ({}; may: {})", if id.is_some() { "installed, boxed in" } else { "with the code" }, perm_names(can)));
        let hello = match &id {
            Some(_) => format!("{name} is running."),
            None => format!("A program that calls itself \"{name}\" connected with your code. Write to it below."),
        };
        self.note(key, &name, What::Info(hello));
        let id_none = id.is_none() || (id == self.fresh && self.fresh.take().is_some());
        self.sessions.push(Session { key, name, id, can, may: Perms::default(), wire, inbox: Vec::new(), wait: None, room: (BURST, Instant::now()), strikes: 0, form: None });
        // The one let in with the code just now is the one to talk to; one that starts by
        // itself doesn't take the place of another, or bring the panel up.
        if id_none || self.sessions.len() == 1 && self.ui.field.text.trim().is_empty() {
            self.to = key;
        }
        self.show |= id_none;
        key
    }

    /// Another project is open: what may be read is asked again, and nothing
    /// suggested for the old one can be applied.
    pub fn project_changed(&mut self) {
        self.over(None, "another project was opened");
        for n in self.notes.iter_mut() {
            // (Texts of the old project aren't kept around; a "no" was about that project.)
            if let What::Sent { text, open, .. } | What::MayRead { text, open, .. } = &mut n.what {
                (*text, *open) = (String::new(), false);
            }
            if let What::MayRead { state, .. } = &mut n.what {
                if *state == Answer::No {
                    *state = Answer::Over;
                }
            }
        }
        for x in self.sessions.iter_mut() {
            x.may = Perms::default();
            x.hear(obj([("type", s("project")), ("text", s("Another project is open now. Reading it is asked about again."))]));
        }
    }

    /// Looks at the door, the starting ones and every connection. Returns the
    /// requests the editor has to answer: (connection, id, request).
    pub fn poll(&mut self) -> Vec<(u64, Json, Ask)> {
        while let Some(at) = self.door.as_ref().and_then(|w| w.door.poll()) {
            match at {
                AtDoor::Wrong(left) => {
                    if let Some(w) = self.door.as_mut() {
                        w.wrong = Some(format!("A wrong code was tried ({left} more before the link closes)"));
                    }
                    self.write_log("Someone", "tried a wrong code");
                }
                AtDoor::In(name, wire) => {
                    self.door = None;
                    let mut can = self.store.guest;
                    can.set(Perm::Network, false); // (not ours to give: it isn't in a box)
                    can.set(Perm::Setup, false); // (only for what was installed)
                    self.join(name, None, can, wire);
                }
                AtDoor::Shut(why) => {
                    self.door = None;
                    self.notice = Some(format!("The link is closed: {why}"));
                    self.write_log("Tiephoid", &format!("closed the link: {why}"));
                }
            }
        }
        let mut i = 0;
        while i < self.starting.len() {
            let r = match self.starting[i].1.try_recv() {
                Ok(r) => r,
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    i += 1;
                    continue;
                }
                Err(_) => Err("starting it failed".into()),
            };
            let id = self.starting.remove(i).0;
            let Some(ins) = self.store.list.iter().find(|x| x.m.id == id) else { continue };
            let (name, can) = (ins.m.name.clone(), ins.allow);
            match r {
                Ok(st) => {
                    self.join(name, Some(id), can, Wire::start(st));
                }
                Err(e) => {
                    self.write_log(&theirs(&name), &format!("not started: {e}"));
                    self.notice = Some(format!("{name}: {e}"));
                    self.trouble.push((id, e));
                }
            }
        }
        let mut out = Vec::new();
        let mut ended = Vec::new();
        for x in self.sessions.iter_mut() {
            for _ in 0..PER_FRAME {
                let line = match x.wire.poll() {
                    Some(In::Line(l)) => l,
                    Some(In::Closed(why)) => {
                        ended.push((x.key, why));
                        break;
                    }
                    None => break,
                };
                let (room, at) = x.room;
                x.room = ((room + at.elapsed().as_secs_f64() * PER_SEC).min(BURST) - 1.0, Instant::now());
                let slow = x.room.0 < 0.0;
                if slow {
                    x.room.0 = 0.0;
                }
                match rules::check(&line) {
                    Msg::Nothing => {}
                    Msg::Reply(r) => {
                        if r.get("error").is_some() || r.get("result").and_then(|r| r.get("isError")).and_then(Json::bool) == Some(true) {
                            x.strikes += 1;
                        }
                        x.wire.send(&r);
                    }
                    Msg::Ask(id, _) if slow => {
                        x.strikes += 1;
                        x.wire.send(&fail(&id, -32000, "too many requests: wait a moment"));
                    }
                    Msg::Ask(id, a) => {
                        x.strikes = x.strikes.saturating_sub(1);
                        out.push((x.key, id, a));
                    }
                }
                if x.strikes > STRIKES {
                    ended.push((x.key, "it kept sending what isn't allowed".into()));
                    break;
                }
            }
            // Waiting: answered when there is something to hear, or in time.
            if let Some((id, until)) = x.wait.take() {
                if !x.inbox.is_empty() || Instant::now() >= until {
                    let events = Json::Arr(std::mem::take(&mut x.inbox));
                    x.wire.send(&answer(&id, obj([("events", events)]).text(), false));
                } else {
                    x.wait = Some((id, until));
                }
            }
        }
        for (k, why) in ended {
            let id = self.sessions.iter().find(|x| x.key == k).and_then(|x| x.id.clone());
            if let Some(id) = id {
                self.trouble.push((id, format!("Stopped: {why}")));
            }
            self.end(k, &why);
        }
        out
    }

    pub fn session(&mut self, key: u64) -> Option<&mut Session> {
        self.sessions.iter_mut().find(|x| x.key == key)
    }

    /// How often the person said no to this in this project.
    pub fn said_no(&self, key: u64, p: Perm) -> usize {
        self.notes.iter().filter(|n| n.from == key && matches!(&n.what, What::MayRead { perm, state: Answer::No, .. } if *perm == p)).count()
    }

    /// A request it knows it can't have: too many of them and it is let go.
    pub fn strike(&mut self, key: u64) {
        if let Some(x) = self.session(key) {
            x.strikes += 2; // (one came off for asking properly)
        }
    }

    /// Answers a request.
    pub fn reply(&mut self, key: u64, id: &Json, text: String, refused: bool) {
        if let Some(x) = self.session(key) {
            x.wire.send(&answer(id, text, refused));
        }
    }

    pub fn wait(&mut self, key: u64, id: Json, secs: f64) {
        if let Some(x) = self.session(key) {
            // (A second wait takes the first one's place.)
            if let Some((old, _)) = x.wait.replace((id, Instant::now() + Duration::from_secs_f64(secs))) {
                x.wire.send(&answer(&old, obj([("events", Json::Arr(Vec::new()))]).text(), false));
            }
        }
    }

    /// Whether a read permission was given for the open project.
    pub fn may_read(&self, key: u64, p: Perm) -> bool {
        self.sessions.iter().any(|x| x.key == key && x.can.has(p) && x.may.has(p))
    }

    /// The person writes to the connection picked.
    pub fn tell(&mut self, text: &str) -> bool {
        let t = text.trim().to_string();
        let to = self.to;
        let Some(x) = self.session(to).filter(|_| !t.is_empty()) else { return false };
        x.hear(obj([("type", s("message")), ("text", s(&*t))]));
        let name = x.name.clone();
        self.note(to, &name, What::You(t));
        true
    }

    // ----- an extension's own settings -----------------------------------------

    /// Shows an extension's settings form (in place of one still open).
    pub fn ask_setup(&mut self, key: u64, title: String, about: String, fields: Vec<Field>) {
        self.next += 1;
        let id = self.next;
        let idle = self.ui.field.text.trim().is_empty();
        self.ui.field.focused = false;
        let Some(x) = self.session(key) else { return };
        let fields = fields
            .into_iter()
            .map(|f| {
                let mut t = TextField { masked: f.kind == FieldKind::Secret, ..Default::default() };
                t.set(&f.value);
                let at = if let FieldKind::Choice(c) = &f.kind { c.iter().position(|c| *c == f.value).unwrap_or(0) } else { 0 };
                (f, t, at)
            })
            .collect();
        x.form = Some(Form { id, title, about, fields, since: Instant::now() });
        let name = x.name.clone();
        if idle {
            self.to = key;
        }
        self.notice = Some(format!("{name} asks for its settings in the Assistant panel"));
    }

    /// The form is sent to its extension, or put away. Nothing of it is kept or written down here.
    pub fn answer_setup(&mut self, key: u64, send: bool) {
        let Some(x) = self.session(key) else { return };
        let Some(f) = x.form.take() else { return };
        let e = if send {
            let value = |f: &Field, t: &TextField, at: usize| match &f.kind {
                FieldKind::Choice(c) => c.get(at).cloned().unwrap_or_default(),
                _ => t.text.trim().to_string(),
            };
            ("values", Json::Obj(f.fields.iter().map(|(f, t, at)| (f.id.clone(), Json::Str(value(f, t, *at)))).collect()))
        } else {
            ("cancelled", Json::Bool(true))
        };
        x.hear(obj([("type", s("setup")), e]));
        let name = x.name.clone();
        self.write_log("You", &format!("{} the settings of {}", if send { "filled in" } else { "closed" }, theirs(&name)));
        if send {
            self.note(key, &name, What::Info(format!("Your settings went to {name}. Tiephoid keeps nothing of them.")));
        }
    }

    /// The person wants to see an extension's settings: it answers with its form.
    pub fn want_setup(&mut self, key: u64) {
        if let Some(x) = self.session(key).filter(|x| x.can.has(Perm::Setup) && x.form.is_none()) {
            x.hear(obj([("type", s("setup_wanted"))]));
        }
    }

    /// The answer to "may it read this?" (note `id`).
    pub fn answer_read(&mut self, id: u64, yes: bool) {
        let Some(n) = self.notes.iter_mut().find(|n| n.id == id) else { return };
        let (from, who) = (n.from, n.who.clone());
        let What::MayRead { perm, state, text, open } = &mut n.what else { return };
        if *state != Answer::Waiting {
            return;
        }
        *state = if yes { Answer::Yes } else { Answer::No };
        (*text, *open) = (String::new(), false);
        let perm = *perm;
        self.write_log("You", &format!("{} {} to {} in this project", if yes { "allowed" } else { "didn't allow" }, theirs(&who), perm.title().to_lowercase()));
        if let Some(x) = self.session(from) {
            if yes {
                x.may.set(perm, true);
            }
            x.hear(obj([("type", s("permission")), ("to", s(perm.id())), ("allowed", Json::Bool(yes))]));
        }
    }

    /// What came of suggestion `n`, told to who made it.
    pub fn decided(&mut self, note: u64, state: Answer, result: String, applied: usize, left_out: Vec<usize>) {
        let Some(n) = self.notes.iter_mut().find(|n| n.id == note) else { return };
        let (from, who) = (n.from, n.who.clone());
        let What::Suggest(g) = &mut n.what else { return };
        g.state = state;
        g.result = result.clone();
        let (num, of) = (g.n, g.edits.len());
        self.write_log("You", &format!("suggestion {num} from {}: {result}", theirs(&who)));
        if let Some(x) = self.session(from) {
            let left = left_out.into_iter().map(|i| Json::Num(i as f64)).collect();
            x.hear(obj([("type", s("decision")), ("suggestion", Json::Num(num as f64)), ("applied", Json::Num(applied as f64)), ("of", Json::Num(of as f64)), ("left_out", Json::Arr(left)), ("text", s(result))]));
        }
    }

    pub fn next_suggestion(&mut self) -> u32 {
        self.next_suggestion += 1;
        self.next_suggestion
    }
}

pub fn perm_names(p: Perms) -> String {
    let l: Vec<String> = p.list().iter().map(|p| p.title().to_lowercase()).collect();
    if l.is_empty() {
        "talk only".into()
    } else {
        l.join(", ")
    }
}

#[cfg(test)]
pub mod tests;
