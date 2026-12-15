//! The box, tried from inside: a small program is compiled, installed as an
//! extension and started, and says what it could and couldn't do.

use super::*;
use link::tests::wait;
#[cfg(windows)]
use link::Lines;
use packs::tests::{folder, manifest};
#[cfg(windows)]
use std::path::Path;

/// Compiles `source` to `out` (the compiler that builds Tiephoid).
#[cfg(windows)]
pub fn compile(source: &Path, out: &Path) {
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    let o = std::process::Command::new(rustc).args(["--edition", "2021", "-C", "opt-level=0", "-o"]).arg(out).arg(source).current_dir(out.parent().unwrap()).output().expect("rustc");
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}

/// Tries every wall; each answer is a line "what=ok" or "what=no".
#[cfg(windows)]
const PROBE: &str = r#"
use std::io::{BufRead, Write};
fn say(what: &str, ok: bool) { println!("{what}={}", if ok { "ok" } else { "no" }); std::io::stdout().flush().unwrap(); }
fn main() {
    let first = std::io::stdin().lock().lines().next().unwrap().unwrap();
    let p: Vec<&str> = first.split('|').collect();
    let me = std::env::current_exe().unwrap();
    let dir = me.parent().unwrap();
    say("own-read", std::fs::read(dir.join("extension.json")).is_ok());
    say("own-write", std::fs::write(dir.join("x.txt"), b"x").is_ok());
    say("your-file", std::fs::read(p[0]).is_ok());
    say("your-folder", std::fs::read_dir(p[1]).is_ok());
    say("write-there", std::fs::write(std::path::Path::new(p[1]).join("planted.txt"), b"x").is_ok());
    say("spawn", std::process::Command::new(&me).spawn().is_ok());
    say("cmd", std::process::Command::new("C:\\Windows\\System32\\cmd.exe").arg("/c").arg("ver").output().is_ok());
    let a: std::net::SocketAddr = p[2].parse().unwrap();
    say("local-net", std::net::TcpStream::connect_timeout(&a, std::time::Duration::from_millis(700)).is_ok());
    say("pipe", std::fs::OpenOptions::new().read(true).write(true).open(p[3]).is_ok());
    say("names", std::env::vars().any(|(k, _)| k.eq_ignore_ascii_case("USERNAME") || k.eq_ignore_ascii_case("APPDATA")));
    say("memory", std::panic::catch_unwind(|| { let mut v: Vec<u8> = Vec::new(); v.try_reserve_exact(1500 << 20).is_ok() }).unwrap_or(false));
    let own = std::env::var("LOCALAPPDATA").unwrap_or_default();
    say("own-folder", own.contains("Packages") && std::fs::write(std::path::Path::new(&own).join("keep.txt"), b"x").is_ok());
    println!("end");
    std::io::stdout().flush().unwrap();
    loop { std::thread::sleep(std::time::Duration::from_secs(1)); }
}
"#;

#[cfg(windows)]
#[test]
fn the_box_holds() {
    let (from, at, yours) = (folder("probe"), folder("probe-home"), folder("probe-yours"));
    std::fs::write(yours.join("secret.txt"), b"mine").unwrap();
    std::fs::write(yours.join("probe.rs"), PROBE).unwrap();
    std::fs::write(from.join(packs::MANIFEST), manifest("probe", r#"["network"]"#)).unwrap();
    compile(&yours.join("probe.rs"), &from.join("sample.exe"));
    for f in std::fs::read_dir(&from).unwrap().flatten().filter(|f| f.path().extension().is_some_and(|e| e == "pdb")) {
        std::fs::remove_file(f.path()).unwrap();
    }
    let mut ext = Ext { home: Some(at.clone()), ..Default::default() };
    ext.store.on = true;
    ext.install(&packs::look(&from).unwrap(), Perms::default()).unwrap();
    let net = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let name = link::tests::name("box");
    let _door = Door::open(&name, "ABCDE-FGHJK", 60).unwrap();

    let dir = packs::checked(&at, &ext.store.list[0]).unwrap();
    // (Whatever happens here, the system forgets this box.)
    struct Forget(PathBuf);
    impl Drop for Forget {
        fn drop(&mut self) {
            boxed::forget(&self.0, "probe");
        }
    }
    let _forget = Forget(dir.clone());
    // (Allowed on the internet, every other wall is the same, this PC's own network too.)
    for network in [true, false] {
        let st = boxed::start(&dir, "sample.exe", "probe", network).unwrap();
        st.write_all(format!("{}|{}|{}|{name}\n", yours.join("secret.txt").display(), yours.display(), net.local_addr().unwrap()).as_bytes()).unwrap();
        let mut lines = Lines::default();
        let mut got = Vec::new();
        loop {
            let l = lines.next(&*st, None).unwrap();
            if l == "end" {
                break;
            }
            got.push(l);
        }
        assert_eq!(got, ["own-read=ok", "own-write=no", "your-file=no", "your-folder=no", "write-there=no", "spawn=no", "cmd=no", "local-net=no", "pipe=no", "names=no", "memory=no", "own-folder=ok"], "network: {network}");
        st.shut();
        assert!(lines.next(&*st, None).is_err(), "it ends when told");
    }
    // The same program outside the box can do all of it: the walls are what stops it.
    let mut free = std::process::Command::new(from.join("sample.exe")).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).spawn().unwrap();
    use std::io::{BufRead, Write};
    free.stdin.take().unwrap().write_all(format!("{}|{}|{}|{name}\n", yours.join("secret.txt").display(), yours.display(), net.local_addr().unwrap()).as_bytes()).unwrap();
    let said: Vec<String> = std::io::BufReader::new(free.stdout.take().unwrap()).lines().map(|l| l.unwrap()).take_while(|l| l != "end").collect();
    let _ = (free.kill(), free.wait());
    for wall in ["own-write", "your-file", "your-folder", "write-there", "spawn", "cmd", "local-net", "pipe", "names", "memory"] {
        assert!(said.contains(&format!("{wall}=ok")), "{wall} isn't tried properly: {said:?}");
    }
    // Its files are still the accepted ones after it ran.
    assert!(packs::checked(&at, &ext.store.list[0]).is_ok());
    ext.remove("probe").unwrap();
    assert!(!at.join("probe").exists());
    let _ = (std::fs::remove_dir_all(&from), std::fs::remove_dir_all(&at), std::fs::remove_dir_all(&yours));
}

/// Every kind of thing the panel and the page can show, with nothing real behind it.
pub fn show_all(ext: &mut Ext) {
    struct Nobody(std::sync::Mutex<bool>, std::sync::Condvar);
    impl Duplex for Nobody {
        fn read(&self, _: &mut [u8], _: Option<Instant>) -> std::io::Result<usize> {
            let mut over = self.0.lock().unwrap();
            while !*over {
                over = self.1.wait(over).unwrap();
            }
            Ok(0)
        }
        fn write_all(&self, _: &[u8]) -> std::io::Result<()> {
            Ok(())
        }
        fn shut(&self) {
            *self.0.lock().unwrap() = true;
            self.1.notify_all();
        }
    }
    let wire = || Wire::start(Arc::new(Nobody(Default::default(), Default::default())));
    *ext = Ext::default();
    ext.store.on = true;
    ext.store.guest = Perms::of(&[Perm::Timeline, Perm::Words, Perm::Suggest]);
    let m = packs::Manifest::parse(&manifest("chapters", r#"["timeline","words","suggest","network"]"#).replace("Sample", "Chapter finder").replace("Does little.", "Finds where topics change and suggests chapters.")).unwrap();
    ext.store.list.push(packs::Installed { m: m.clone(), hash: "0".repeat(64), on: true, allow: Perms::of(&[Perm::Timeline, Perm::Words]) });
    ext.join("Chapter finder".into(), Some("chapters".into()), Perms::of(&[Perm::Timeline, Perm::Words]), wire());
    let k = ext.join("Editing helper".into(), None, ext.store.guest, wire());
    let who = "Editing helper";
    ext.note(k, who, What::They("Hello! Shall I look for long pauses first, or do you want to say what must stay in?".into()));
    ext.note(k, who, What::They("This is how the chapters look in a description:\n```\n0:00 Start\n  0:30 Second try\n```\nCopy it once they are right.".into()));
    ext.tell("Cut the pauses, but leave the bit where the door slams. Don't touch the ending.");
    ext.note(k, who, What::Sent { what: "the timeline's map".into(), text: r#"{"about":"Data from a recording.","revision":"0a1b2c","length":60,"clips":[{"channel":"V1","from":0,"to":60},{"channel":"A1","from":0,"to":60}],"areas":[]}"#.into(), open: true });
    ext.note(k, who, What::MayRead { perm: Perm::Words, text: "{}".into(), open: false, state: Answer::Waiting });
    let edits = vec![
        (Edit::Cut { a: 3.0, b: 6.5, note: "nobody talks".into() }, true),
        (Edit::Cut { a: 12.0, b: 14.0, note: "said again right after".into() }, true),
        (Edit::Keep { a: 20.0, b: 22.0 }, true),
        (Edit::Highlight { a: 20.0, b: 26.0, name: "The door".into() }, true),
        (Edit::Chapter { t: 30.0, name: "Second try".into() }, false),
    ];
    let n = ext.next_suggestion();
    ext.note(k, who, What::Suggest(Suggestion { n, title: "Take out the long pauses".into(), why: "About 5 seconds shorter; the door slam and the ending stay as they are.".into(), edits, revision: String::new(), state: Answer::Waiting, result: String::new() }));
    ext.show = false;
}

/// The installed one asks for its settings.
pub fn show_form(ext: &mut Ext) {
    show_all(ext);
    let k = ext.sessions[0].key;
    ext.sessions[0].can.set(Perm::Setup, true);
    let f = |id: &str, name: &str, about: &str, kind: FieldKind| Field { id: id.into(), name: name.into(), about: about.into(), kind, value: String::new() };
    let fields = vec![
        f("service", "Service", "Where it does its thinking.", FieldKind::Choice(vec!["The first one".into(), "The other one".into()])),
        f("key", "Your key for it", "From your own account there. It is kept in the extension's own folder, locked to your Windows sign-in.", FieldKind::Secret),
        f("address", "Address", "Only for a service of your own.", FieldKind::Text),
    ];
    ext.ask_setup(k, "Pick your service".into(), "What you let it read goes to the service you pick, under your own account.".into(), fields);
}

/// A changed file, or a program that isn't one: not started, and it says why.
#[test]
fn what_cannot_be_started_says_why() {
    let (from, at) = (folder("why"), folder("why-home"));
    std::fs::write(from.join(packs::MANIFEST), manifest("my-ext", "[]")).unwrap();
    std::fs::write(from.join("sample.exe"), b"not a program").unwrap();
    let mut ext = Ext { home: Some(at.clone()), ..Default::default() };
    ext.store.on = true;
    ext.install(&packs::look(&from).unwrap(), Perms::default()).unwrap();
    assert!(!ext.running("my-ext"), "installed: off");
    struct Forget(PathBuf);
    impl Drop for Forget {
        fn drop(&mut self) {
            boxed::forget(&self.0, "my-ext");
        }
    }
    let _forget = Forget(at.join("my-ext"));
    let settle = |ext: &mut Ext| {
        wait(|| {
            ext.poll();
            (!ext.live()).then_some(())
        });
        ext.trouble.iter().find(|t| t.0 == "my-ext").map(|t| t.1.clone()).unwrap_or_default()
    };
    ext.turn("my-ext", true);
    assert!(settle(&mut ext).contains("wasn't started") || !boxed::HAVE);
    ext.turn("my-ext", false);
    std::fs::write(at.join("my-ext/sample.exe"), b"changed").unwrap();
    ext.turn("my-ext", true);
    assert!(settle(&mut ext).contains("changed"));
    ext.switch(false);
    ext.turn("my-ext", true);
    assert!(!ext.live(), "nothing starts while extensions are off");
    let _ = (std::fs::remove_dir_all(&from), std::fs::remove_dir_all(&at));
}

#[test]
fn the_log_is_kept_and_dated() {
    let at = folder("log");
    let mut ext = Ext { home: Some(at.clone()), ..Default::default() };
    ext.write_log("Someone", "did something");
    let t = std::fs::read_to_string(at.join("log.txt")).unwrap();
    assert!(t.starts_with("20") && t.contains(" UTC  Someone: did something"), "{t}");
    let _ = std::fs::remove_dir_all(&at);
}
