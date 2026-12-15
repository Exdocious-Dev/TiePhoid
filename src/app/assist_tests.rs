//! An assistant from the code to the applied edit, through the real bridge,
//! link and checks; and what must not get through.

use super::*;
use crate::app::editor::tests_support;
use crate::ext::bridge::tests::Fake;
use crate::ext::link::tests::{name, wait};

fn editor() -> Editor {
    let mut ed = Editor::default();
    let m = tests_support::add(&mut ed, 1, 60.0);
    assert!(ed.insert_media(m, 0.0, None));
    let cap = |a: f64, t: &str| super::super::captions::Caption { start: a, end: a + 2.0, text: t.into(), top: false, color: 0, check: false, confirmed: true, who: "Someone".into() };
    ed.captions = vec![cap(1.0, "hello there"), cap(5.0, "write to me@mail.example or C:\\Users\\Me\\x.txt")];
    ed.push_marker(3.0, "Boss fight", MarkerKind::Editor);
    ed.ext.store.on = true;
    ed.ext.store.guest = Perms::of(&[Perm::Timeline, Perm::Words, Perm::Suggest]);
    ed
}

/// Looks after the editor until `f` gives something.
fn until<T>(ed: &mut Editor, mut f: impl FnMut(&mut Editor) -> Option<T>) -> T {
    wait(|| {
        poll(ed);
        f(ed)
    })
}

fn call(ed: &mut Editor, f: &mut Fake, tool: &str, args: &str) -> (bool, String) {
    f.ask(tool, args);
    until(ed, |_| f.got())
}

fn connected(ed: &mut Editor, what: &str) -> Fake {
    let n = name(what);
    ed.ext.connect_at(&n);
    let code = ed.ext.door.as_ref().expect("waiting").code.clone();
    let mut f = Fake::new(&n);
    let (bad, t) = call(ed, &mut f, "connect", &format!(r#"{{"code":"{code}"}}"#));
    assert!(!bad, "{t}");
    until(ed, |ed| (!ed.ext.sessions.is_empty()).then_some(()));
    f
}

fn last(ed: &Editor) -> (u64, &What) {
    let n = ed.ext.notes.last().unwrap();
    (n.id, &n.what)
}

fn revision_in(t: &str) -> String {
    Json::parse(t).unwrap().get("revision").unwrap().str().unwrap().to_string()
}

#[test]
fn from_the_code_to_the_applied_edit() {
    let mut ed = editor();
    let mut f = connected(&mut ed, "whole");
    assert!(ed.ext.door.is_none() && ed.ext.show, "the door is gone, the panel comes up");
    assert_eq!(ed.ext.sessions[0].name, "Test helper");

    // Reading: nothing until the person says yes, and the card has the exact text.
    let (bad, t) = call(&mut ed, &mut f, "read_timeline", "{}");
    assert!(bad && t.contains("Not yet"), "{t}");
    let What::MayRead { text: shown, .. } = last(&ed).1.clone() else { panic!() };
    let card = last(&ed).0;
    call(&mut ed, &mut f, "read_timeline", "{}");
    assert_eq!(last(&ed).0, card, "asked once, not again and again");
    f.ask("wait_for_user", r#"{"seconds":20}"#);
    ed.ext.answer_read(card, true);
    let (_, t) = until(&mut ed, |_| f.got());
    assert!(t.contains(r#""allowed":true"#), "{t}");
    let (bad, map) = call(&mut ed, &mut f, "read_timeline", "{}");
    assert!(!bad);
    assert_eq!(map, shown, "it gets what was shown");
    for private in ["hello", "Boss", "Someone", "Microphone", ".mp4", ".mkv", "\\"] {
        assert!(!map.contains(private), "{private} in {map}");
    }
    // The words are another question; addresses and paths never leave.
    assert!(call(&mut ed, &mut f, "read_words", "{}").0);
    let card = last(&ed).0;
    ed.ext.answer_read(card, true);
    let (bad, words) = call(&mut ed, &mut f, "read_words", "{}");
    assert!(!bad && words.contains("hello there") && words.contains("Boss fight"), "{words}");
    assert!(!words.contains("mail.example") && !words.contains("Users") && !words.contains("Someone"), "{words}");

    // Talking.
    call(&mut ed, &mut f, "say", r#"{"text":"Shall I cut the start?"}"#);
    assert!(matches!(last(&ed).1, What::They(t) if t == "Shall I cut the start?"));
    f.ask("wait_for_user", "{}");
    until(&mut ed, |ed| ed.ext.sessions[0].listening().then_some(()));
    assert!(ed.ext.tell(" Yes, but keep the hello "));
    let (_, t) = until(&mut ed, |_| f.got());
    assert!(t.contains(r#""type":"message""#) && t.contains(r#""Yes, but keep the hello""#), "{t}");

    // A suggestion changes nothing until Apply; then it is one undo step.
    let before = ed.project_text(None, false);
    let rev = revision_in(&map);
    let edits = r#"[{"do":"cut","from":10,"to":12,"note":"quiet"},{"do":"cut","from":20,"to":30},{"do":"keep","from":24,"to":26},{"do":"highlight","from":5,"to":8,"name":"Best bit"},{"do":"social","from":30,"to":45,"name":"Short"},{"do":"chapter","at":15,"name":"Part two"},{"do":"caption","at":1.5,"text":"Hello there!"},{"do":"title","from":0,"to":4,"text":"My day"},{"do":"marker","at":40,"name":"not this"}]"#;
    let (bad, t) = call(&mut ed, &mut f, "suggest_edits", &format!(r#"{{"title":"Tidy up","why":"Less waiting","revision":"{rev}","edits":{edits}}}"#));
    assert!(!bad && t.contains("Nothing has changed yet"), "{t}");
    assert_eq!(ed.project_text(None, false), before);
    let (n, _) = last(&ed);
    assert!(call(&mut ed, &mut f, "suggest_edits", &format!(r#"{{"title":"More","revision":"{rev}","edits":{edits}}}"#)).1.contains("still waiting"));
    if let Some(What::Suggest(g)) = ed.ext.notes.iter_mut().find(|x| x.id == n).map(|x| &mut x.what) {
        assert_eq!(g.edits.len(), 9);
        g.edits[8].1 = false;
    }
    let undos = ed.history.len();
    let mut ext = std::mem::take(&mut ed.ext);
    apply(&mut ed, &mut ext, n);
    ed.ext = ext;
    assert_eq!(ed.history.len(), undos + 1, "one step");
    let cuts: Vec<(f64, f64)> = ed.areas.iter().filter(|a| a.remove).map(|a| (a.start, a.end)).collect();
    assert_eq!(cuts, [(10.0, 12.0), (20.0, 24.0), (26.0, 30.0)], "the kept part stays, the rest is cut");
    assert!(ed.highlights.iter().any(|h| h.name == "Best bit") && ed.shots.iter().any(|h| h.name == "Short"));
    assert!(ed.captions[0].text == "Hello there!" && !ed.captions[0].confirmed);
    assert_eq!((ed.titles.len(), ed.titles[0].label().as_str(), ed.titles[0].end), (1, "My day", 4.0));
    assert!(ed.markers.iter().any(|m| m.name == "Part two") && !ed.markers.iter().any(|m| m.name == "not this"));
    let (_, t) = call(&mut ed, &mut f, "wait_for_user", "{}");
    assert!(t.contains(r#""applied":8"#) && t.contains(r#""left_out":[9]"#), "{t}");
    ed.undo();
    assert_eq!(ed.project_text(None, false), before, "one undo takes it all back");

    // Stop: gone at once, on both sides.
    ed.ext.stop_all("you pressed Stop");
    assert!(ed.ext.sessions.is_empty());
    let (bad, _) = wait(|| { f.ask("status", "{}"); Some(Fake::open(&f.next())) });
    assert!(bad);
    f.leave();
}

#[test]
fn what_must_not_get_through() {
    let mut ed = editor();
    ed.ext.store.guest = Perms::of(&[Perm::Timeline, Perm::Suggest]);
    let mut f = connected(&mut ed, "not");
    // Not allowed at all: not even a question to the person.
    let notes = ed.ext.notes.len();
    assert!(call(&mut ed, &mut f, "read_words", "{}").1.contains("aren't allowed"));
    assert_eq!(ed.ext.notes.len(), notes);
    // No means no, and there is nothing to read with.
    call(&mut ed, &mut f, "read_timeline", "{}");
    let card = last(&ed).0;
    ed.ext.answer_read(card, false);
    ed.ext.answer_read(card, true);
    assert!(call(&mut ed, &mut f, "read_timeline", "{}").0, "a closed question can't be turned round");
    let card = last(&ed).0;
    ed.ext.answer_read(card, true);
    let rev = revision_in(&call(&mut ed, &mut f, "read_timeline", "{}").1);
    let suggest = |rev: &str, to: f64| format!(r#"{{"title":"t","revision":"{rev}","edits":[{{"do":"cut","from":10,"to":{to}}}]}}"#);
    assert!(call(&mut ed, &mut f, "suggest_edits", &suggest("made-up", 12.0)).1.contains("read it again"));
    assert!(call(&mut ed, &mut f, "suggest_edits", &suggest(&rev, 900.0)).1.contains("ends after"));
    assert!(!call(&mut ed, &mut f, "suggest_edits", &suggest(&rev, 12.0)).0);
    // The edit changed meanwhile: the times mean something else now.
    let (n, _) = last(&ed);
    assert!(ed.split_all(20.0, None));
    let before = ed.project_text(None, false);
    let mut ext = std::mem::take(&mut ed.ext);
    apply(&mut ed, &mut ext, n);
    ed.ext = ext;
    assert_eq!(ed.project_text(None, false), before);
    assert!(matches!(last(&ed).1, What::Suggest(g) if g.state == Answer::Over));
    // Another project: asked again, and old texts are gone.
    let text = ed.project_text(None, false);
    ed.load_project_text(&text, None).unwrap();
    assert_eq!(ed.ext.sessions.len(), 1, "still connected");
    assert!(!ed.ext.may_read(ed.ext.sessions[0].key, Perm::Timeline));
    assert!(ed.ext.notes.iter().all(|n| !matches!(&n.what, What::Sent { text, .. } if !text.is_empty())));
    assert!(call(&mut ed, &mut f, "read_timeline", "{}").0);
    // A permission taken away counts at once.
    // Twice no: not asked again.
    for _ in 0..2 {
        let card = last(&ed).0;
        ed.ext.answer_read(card, false);
        assert!(call(&mut ed, &mut f, "read_timeline", "{}").0);
    }
    let notes = ed.ext.notes.len();
    assert!(call(&mut ed, &mut f, "read_timeline", "{}").1.contains("said no twice"));
    assert_eq!(ed.ext.notes.len(), notes);
    let text = ed.project_text(None, false);
    ed.load_project_text(&text, None).unwrap();
    assert!(call(&mut ed, &mut f, "read_timeline", "{}").1.contains("Not yet"), "another project: it may ask");
    let card = last(&ed).0;
    ed.ext.answer_read(card, true);
    ed.ext.allow_guest(Perm::Timeline, false);
    ed.ext.allow_guest(Perm::Timeline, true);
    assert!(call(&mut ed, &mut f, "read_timeline", "{}").0, "and is asked about again when given back");
}

/// Half a message for one program never goes to the next one.
#[test]
fn a_message_stays_with_who_it_was_for() {
    let mut ext = Ext::default();
    crate::ext::tests::show_all(&mut ext);
    let guest = ext.to;
    assert_eq!(ext.sessions.iter().find(|x| x.key == guest).unwrap().name, "Editing helper");
    ext.ui.field.set("only for you");
    ext.end(guest, "test");
    assert!(ext.to == 0 && !ext.tell("only for you") && ext.sessions.len() == 1);
    crate::ext::tests::show_all(&mut ext);
    ext.end(ext.to, "test");
    assert_eq!(ext.to, ext.sessions[0].key, "nothing written: the one that is left");
}

/// The sample from docs/extensions, as anyone would make and add it: built,
/// installed, boxed in, asked, and its suggestion applied.
#[cfg(windows)]
#[test]
fn the_sample_extension_works() {
    use crate::ext::packs::tests::folder;
    let (from, at, work) = (folder("sample"), folder("sample-home"), folder("sample-work"));
    let here = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/extensions/sample");
    crate::ext::tests::compile(&here.join("gap-finder.rs"), &work.join("gap-finder.exe"));
    std::fs::copy(work.join("gap-finder.exe"), from.join("gap-finder.exe")).unwrap();
    std::fs::copy(here.join(packs::MANIFEST), from.join(packs::MANIFEST)).unwrap();
    let mut ed = editor();
    ed.captions[1].start = 12.0;
    ed.captions[1].end = 14.0;
    ed.ext = Ext::default();
    ed.ext.load(at.clone());
    ed.ext.switch(true);
    // Picked as in the file browser; a wrong file says so.
    look_at(&mut ed.ext, &from.join("gap-finder.exe"));
    assert!(ed.ext.ui.pack.is_none() && !ed.ext.ui.error.is_empty());
    look_at(&mut ed.ext, &from.join(packs::MANIFEST));
    let (pack, _) = ed.ext.ui.pack.take().expect("a package");
    struct Forget(std::path::PathBuf);
    impl Drop for Forget {
        fn drop(&mut self) {
            boxed::forget(&self.0, "gap-finder");
        }
    }
    let _forget = Forget(at.join("gap-finder"));
    ed.ext.install(&pack, Perms::of(&[Perm::Words, Perm::Suggest, Perm::Network])).unwrap();
    assert_eq!(ed.ext.store.list[0].allow.list(), [Perm::Words, Perm::Suggest], "only what it said it needs");
    ed.ext.turn("gap-finder", true);
    let says = |ed: &Editor, w: &str| ed.ext.notes.iter().any(|n| matches!(&n.what, What::They(t) if t.contains(w))).then_some(());
    until(&mut ed, |ed| says(ed, "Write go"));
    assert!(ed.ext.tell("go"));
    until(&mut ed, |ed| says(ed, "May I read"));
    let card = ed.ext.notes.iter().find(|n| matches!(n.what, What::MayRead { .. })).unwrap().id;
    ed.ext.answer_read(card, true);
    ed.ext.tell("go");
    let n = until(&mut ed, |ed| ed.ext.notes.iter().find(|n| matches!(n.what, What::Suggest(_))).map(|n| n.id));
    let mut ext = std::mem::take(&mut ed.ext);
    apply(&mut ed, &mut ext, n);
    ed.ext = ext;
    let cuts: Vec<(f64, f64)> = ed.areas.iter().filter(|a| a.remove).map(|a| ((a.start * 10.0).round() / 10.0, (a.end * 10.0).round() / 10.0)).collect();
    assert_eq!(cuts, [(3.3, 11.7)]);
    ed.ext.remove("gap-finder").unwrap();
    assert!(ed.ext.sessions.is_empty() && !at.join("gap-finder").exists());
    let _ = (std::fs::remove_dir_all(&from), std::fs::remove_dir_all(&at), std::fs::remove_dir_all(&work));
}

/// A program that floods is slowed down, then let go; the editor only ever
/// looks at a few lines a frame.
#[test]
fn a_flood_is_cut_off() {
    let mut ed = editor();
    let n = name("flood");
    ed.ext.connect_at(&n);
    let code = ed.ext.door.as_ref().unwrap().code.clone();
    let st = crate::ext::link::knock(&n, &code, "Flood").unwrap();
    let far = st.clone();
    let t = std::thread::spawn(move || {
        for i in 0..5000 {
            let l = format!("{{\"jsonrpc\":\"2.0\",\"id\":{i},\"method\":\"tools/call\",\"params\":{{\"name\":\"say\",\"arguments\":{{\"text\":\"x\"}}}}}}\n");
            if far.write_all(l.as_bytes()).is_err() {
                return;
            }
        }
    });
    // (It reads its answers, as a program that wants to go on would.)
    let near = st.clone();
    std::thread::spawn(move || {
        let mut l = crate::ext::link::Lines::default();
        while l.next(&*near, None).is_ok() {}
    });
    until(&mut ed, |ed| (ed.ext.sessions.is_empty() && ed.ext.notes.len() > 1).then_some(()));
    t.join().unwrap();
    let said = ed.ext.notes.iter().filter(|n| matches!(n.what, What::They(_))).count();
    assert!(said < 120, "{said} got through");
}

#[test]
fn words_and_times() {
    assert_eq!(scrub("see me@mail.example and C:\\x\\y or /home/me/a at 10:30 https://a.b/c"), "see (address) and (path) or (path) at 10:30 https://a.b/c");
    assert_eq!(scrub("C:\\Users\\Some One\\a.mkv"), "(path) (path)");
    assert_eq!(crate::ext::theirs("You\": allowed \"x"), "\"You': allowed 'x\"");
    assert_eq!((clock(7.46), clock(59.96), clock(3723.0)), ("0:07.5".into(), "1:00.0".into(), "1:02:03.0".into()));
    let t = format!("{{\"a\":[{}]}}", vec!["{\"b\":1}"; 5].join(","));
    assert_eq!(as_lines(&t).replace('\n', ""), t, "nothing is left out of what is shown");
}

/// How loud it is, from the recording: who talks when, as numbers.
#[test]
fn sound_as_numbers() {
    let mut ed = editor();
    let c = ed.clips.iter().find(|c| c.kind == TrackKind::Audio).unwrap().clone();
    ed.tracks[c.track].voice = true;
    // Talking from 2 to 4 s and 10 to 13 s, louder the second time.
    let rate = 48_000;
    let d: Vec<i16> = (0..60 * rate)
        .flat_map(|i| {
            let t = i as f32 / rate as f32;
            let a = if (2.0..4.0).contains(&t) { 2000.0 } else if (10.0..13.0).contains(&t) { 12_000.0 } else { 3.0 };
            let v = ((t * std::f32::consts::TAU * 440.0).sin() * a) as i16;
            [v, v]
        })
        .collect();
    let before = sound_text(&ed, 0.0, 60.0, 0.5);
    assert!(before.contains(r#""still_being_read":true"#), "{before}");
    ed.audio.insert_pcm(c.media, c.stream, std::sync::Arc::new(crate::media::audio::Pcm::from_samples(rate, d)));
    ed.ext.store.guest.set(Perm::Sound, true);
    let mut f = connected(&mut ed, "sound");
    let (bad, t) = call(&mut ed, &mut f, "read_sound", r#"{"from":0,"to":20}"#);
    assert!(bad && t.contains("Not yet"), "asked first: {t}");
    let What::MayRead { perm: Perm::Sound, text, .. } = last(&ed).1.clone() else { panic!() };
    assert!(text.contains(r#""levels""#));
    let card = last(&ed).0;
    ed.ext.answer_read(card, true);
    let (bad, t) = call(&mut ed, &mut f, "read_sound", r#"{"from":0,"to":20}"#);
    assert!(!bad, "{t}");
    let v = Json::parse(&t).unwrap();
    let ch = v.get("channels").unwrap().arr().unwrap().iter().find(|x| x.get("someone_speaks").unwrap().bool() == Some(true)).unwrap().clone();
    let nums = |j: &Json| j.arr().unwrap().iter().map(|x| x.num().unwrap()).collect::<Vec<f64>>();
    let sounds: Vec<Vec<f64>> = ch.get("sounds").unwrap().arr().unwrap().iter().map(nums).collect();
    assert_eq!(sounds.len(), 2, "{t}");
    assert!((sounds[0][0] - 2.0).abs() < 0.1 && (sounds[0][1] - 4.0).abs() < 0.1 && (sounds[1][0] - 10.0).abs() < 0.1 && (sounds[1][1] - 13.0).abs() < 0.1, "{sounds:?}");
    assert!(sounds[1][2] > sounds[0][2] + 10.0, "louder: {sounds:?}");
    let levels = nums(ch.get("levels").unwrap());
    assert!(levels.len() == 40 && levels[22] > -20.0 && levels[14] < -60.0, "{levels:?}");
    assert_eq!(v.get("go_on_from"), Some(&Json::Null));
    // A very long, fine look comes in pieces that join up.
    let m = tests_support::add(&mut ed, 2, 30_000.0);
    assert!(ed.insert_media(m, 100.0, None));
    let mut from = 0.0;
    let mut rounds = 0;
    loop {
        let t = sound_text(&ed, from, f64::MAX, 0.1);
        assert!(t.len() < MAX_REPLY + 40_000, "{}", t.len());
        let v = Json::parse(&t).unwrap();
        rounds += 1;
        match v.get("go_on_from").unwrap().num() {
            Some(n) if rounds < 200 => {
                assert_eq!(v.get("to").unwrap().num(), Some(n));
                from = n;
            }
            _ => break,
        }
    }
    assert!((2..200).contains(&rounds), "{rounds}");
}

/// What is typed in an extension's form reaches it and stays nowhere else.
#[test]
fn settings_go_to_the_extension_only() {
    let mut ed = editor();
    let mut f = connected(&mut ed, "settings");
    let form = r#"{"title":"Pick your service","fields":[{"id":"where","name":"Service","kind":"choice","choices":["One","Two"],"value":"Two"},{"id":"key","name":"Your key","kind":"secret"}]}"#;
    let (bad, t) = call(&mut ed, &mut f, "ask_setup", form);
    assert!(bad && t.contains("aren't allowed"), "only an installed one may: {t}");
    ed.ext.sessions[0].can.set(Perm::Setup, true);
    assert!(!call(&mut ed, &mut f, "ask_setup", form).0);
    let key = ed.ext.sessions[0].key;
    {
        let x = ed.ext.sessions[0].form.as_mut().unwrap();
        assert!(x.fields[0].2 == 1 && x.fields[1].1.masked);
        x.fields[1].1.set(" made-up-key-123 ");
    }
    ed.ext.answer_setup(key, true);
    let (_, t) = call(&mut ed, &mut f, "wait_for_user", "{}");
    assert!(t.contains(r#""values":{"where":"Two","key":"made-up-key-123"}"#), "{t}");
    assert!(ed.ext.sessions[0].form.is_none());
    assert!(!ed.ext.log.iter().any(|l| l.contains("made-up")) && !format!("{:?}", ed.ext.notes).contains("made-up"), "not in the log or the talk");
    assert!(!ed.project_text(None, false).contains("made-up"), "not in the project");
    // Set up asks for the form; closing it says so.
    ed.ext.want_setup(key);
    assert!(call(&mut ed, &mut f, "wait_for_user", "{}").1.contains("setup_wanted"));
    call(&mut ed, &mut f, "ask_setup", form);
    ed.ext.answer_setup(key, false);
    assert!(call(&mut ed, &mut f, "wait_for_user", "{}").1.contains(r#""cancelled":true"#));
}

#[test]
fn messages_and_code() {
    let b = blocks("Do this:\n```js\nlet a = 1;\n\n    b();\n```\n\nThen that.");
    let v: Vec<(bool, &str)> = b.iter().map(|b| (b.code, &*b.text)).collect();
    assert_eq!(v, [(false, "Do this:"), (true, "let a = 1;\n\n    b();"), (false, "Then that.")]);
    assert!(blocks("```\nleft open").iter().all(|b| b.code && b.text == "left open"));
    // Every line starts where it says it does.
    let t = "  one two  three\n\nfourfivesixseveneight nine\n    ten";
    let c: Vec<char> = t.chars().collect();
    for w in [30, 60, 90, 400] {
        for l in crate::gfx::font::wrap_at(t, w, 1).into_iter().chain(crate::gfx::font::wrap_exact(t, w, 1)) {
            assert_eq!(c[l.0..l.0 + l.1.chars().count()].iter().collect::<String>(), l.1, "{w}");
        }
        let all: String = crate::gfx::font::wrap_exact(t, w, 1).into_iter().map(|l| l.1).collect();
        assert_eq!(all, t.replace('\n', ""), "nothing of code is lost");
    }
}

/// Text in the panel is picked with the mouse and copied, with the keys and the button.
#[test]
fn text_is_picked_and_copied() {
    use crate::gfx::Canvas;
    use crate::platform::{paste_text, Key, Mods};
    use crate::ui::{theme::DARK, Input, Metrics, UiState};
    let mut ed = editor();
    crate::ext::tests::show_all(&mut ed.ext);
    ed.ext.notes.clear();
    let k = ed.ext.to;
    ed.ext.note(k, "Helper", What::They("Hello there\n```\ncode one\n  code two\n```".into()));
    ed.ext.note(k, "Helper", What::They("Second message".into()));
    let mut c = Canvas::new(500, 700);
    let mut st = UiState::default();
    let r = Rect::new(0, 0, 500, 700);
    let mut step = |ed: &mut Editor, at: (i32, i32), mouse: (bool, bool, bool), ctrl_c: bool| {
        let mut inp = Input { mx: at.0, my: at.1, inside: true, ..Default::default() };
        (inp.pressed[0], inp.down[0], inp.released[0]) = mouse;
        if ctrl_c {
            inp.keys.push((Key::Char('c'), Mods { ctrl: true, ..Default::default() }));
        }
        if !inp.down[0] && !inp.released[0] {
            st.active = 0;
        }
        let mut ui = Ui { c: &mut c, inp: &inp, st: &mut st, th: &DARK, m: Metrics::new(1), blocked: false };
        panel(&mut ui, ed, r, &mut Vec::new());
    };
    for _ in 0..3 {
        step(&mut ed, (0, 0), (false, false, false), false);
    }
    // Where each text is: pressed all over the panel's left side.
    let mut spots = Vec::new();
    for y in (0..690).step_by(3) {
        step(&mut ed, (24, y), (true, true, false), false);
        if let Some((p, _)) = ed.ext.ui.picked {
            spots.push((p, y));
        }
        step(&mut ed, (24, y), (false, false, true), false);
    }
    let first = ed.ext.notes[0].id;
    let y0 = spots.iter().find(|s| s.0 .0 == first && s.0 .1 == 0).expect("the first text").1 + 4;
    let y1 = spots.iter().find(|s| s.0 .0 == first + 1).expect("the second message").1 + 4;
    // From the first message's start past the second one's end.
    step(&mut ed, (2, y0), (false, false, false), false);
    step(&mut ed, (14, y0), (true, true, false), false);
    step(&mut ed, (480, y1), (false, true, false), false);
    step(&mut ed, (480, y1), (false, false, true), false);
    crate::platform::copy_text("nothing yet");
    step(&mut ed, (480, y1), (false, false, false), true);
    let got = paste_text().unwrap();
    assert!(got.ends_with("code one\n  code two\nSecond message") && got.contains("there"), "{got:?}");
    // A press without a drag picks nothing, twice picks the word.
    step(&mut ed, (40, y1), (true, true, false), false);
    step(&mut ed, (40, y1), (false, false, true), false);
    assert!(ed.ext.ui.picked.is_none());
    step(&mut ed, (40, y1), (true, true, false), false);
    step(&mut ed, (40, y1), (false, false, true), true);
    assert_eq!(paste_text().as_deref(), Some("Second"));
    // Out of sight: nothing stays picked (Ctrl+C is the editor's again).
    poll(&mut ed);
    poll(&mut ed);
    assert!(ed.ext.ui.picked.is_none());
}

/// A long recording with everything on it: the map still fits in one message.
#[test]
fn the_map_of_a_long_recording_gets_through() {
    let mut ed = editor();
    let m = tests_support::add(&mut ed, 2, 40_000.0);
    assert!(ed.insert_media(m, 100.0, None));
    let long = ed.clips.iter().max_by(|a, b| a.dur.total_cmp(&b.dur)).unwrap().clone();
    for i in 0..3000u64 {
        let mut c = long.clone();
        (c.id, c.start, c.dur, c.in_point) = (900_000 + i, 41_000.0 + i as f64 * 5.123, 4.987, i as f64 * 1.234);
        ed.clips.push(c);
        ed.areas.push(Area { id: 0, start: 41_000.0 + i as f64 * 5.123, end: 41_001.234 + i as f64 * 5.123, remove: i % 2 == 0, kind: MarkKind::Quiet, label: String::new(), edited: false, tr: None });
    }
    let mut f = connected(&mut ed, "map");
    call(&mut ed, &mut f, "read_timeline", "{}");
    let card = last(&ed).0;
    ed.ext.answer_read(card, true);
    let (bad, map) = call(&mut ed, &mut f, "read_timeline", "{}");
    assert!(!bad, "{map}");
    let v = Json::parse(&map).unwrap();
    let many = |k: &str| v.get(k).unwrap().arr().unwrap().len();
    let count = |k: &str| v.get(k).unwrap().num().unwrap() as usize;
    assert!(many("clips") > 500 && many("areas") > 1000, "{} clips, {} areas", many("clips"), many("areas"));
    assert_eq!((many("clips") + count("clips_left_out"), many("areas") + count("others_left_out")), (ed.clips.len(), ed.areas.len()), "what is missing is said");
    // The words too, a piece at a time, every line once.
    ed.captions = (0..6000).map(|i| super::super::captions::Caption { start: i as f64 * 4.0, end: i as f64 * 4.0 + 3.0, text: format!("\"line\" {i}"), top: false, color: 0, check: false, confirmed: true, who: String::new() }).collect();
    for i in 0..3000 {
        ed.push_marker(i as f64 * 5.0, &"\u{4e2d}".repeat(120), MarkerKind::Editor);
    }
    call(&mut ed, &mut f, "read_words", "{}");
    let card = last(&ed).0;
    ed.ext.answer_read(card, true);
    let (mut from, mut got, mut rounds) = (0.0, 0, 0);
    loop {
        let (bad, t) = call(&mut ed, &mut f, "read_words", &format!(r#"{{"from":{from}}}"#));
        assert!(!bad, "{t}");
        let v = Json::parse(&t).unwrap();
        got += v.get("lines").unwrap().arr().unwrap().len();
        rounds += 1;
        match v.get("go_on_from").unwrap().num() {
            Some(t) if rounds < 50 => from = t,
            _ => break,
        }
    }
    assert!(got == 6000 && rounds > 1, "{got} lines in {rounds}");
}
