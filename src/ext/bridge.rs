//! `tiephoid --extension-bridge`: what an assistant program starts to talk to
//! the Tiephoid that is open. It speaks the Model Context Protocol on its
//! input and output and passes checked requests on over the local link.
//!
//! It can do nothing by itself: until the person presses Connect in Tiephoid
//! and gives the assistant the code shown there, there is nobody to pass to.
//! The code is used once and kept nowhere.

use super::json::{obj, s, Json};
use super::link::{self, Duplex, Lines};
use super::rules::{answer, basics, check, clean, fail, only, open_message, Msg, MAX_LINE};
use std::io::{BufRead, Read, Write};
use std::sync::{Arc, Mutex};

const CONNECT: &str = r#"{"name":"connect","description":"Connects to the Tiephoid that is open on this PC. The person presses Connect in Tiephoid (Options > Extensions) and gives you the code shown there. Ask them for it; never guess it: a few wrong codes close the link.","inputSchema":{"type":"object","properties":{"code":{"type":"string","maxLength":20}},"required":["code"],"additionalProperties":false}}"#;

/// The link while there is one, and the ids whose answers are still to come.
#[derive(Default)]
struct State {
    far: Option<Arc<dyn Duplex>>,
    waiting: Vec<Json>,
}

type Out = Arc<Mutex<Box<dyn Write + Send>>>;

fn put(out: &Out, m: &Json) {
    let mut o = out.lock().unwrap_or_else(|e| e.into_inner());
    // (The assistant left: its input ends too, and with it this program.)
    let _ = writeln!(o, "{}", m.text()).and_then(|_| o.flush());
}

/// Passes on what Tiephoid answers until the link ends.
fn listen(far: Arc<dyn Duplex>, state: Arc<Mutex<State>>, out: Out) {
    let mut lines = Lines::default();
    while let Ok(l) = lines.next(&*far, None) {
        let Ok(m) = Json::parse(&l) else { break };
        let known = {
            let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
            let i = m.get("id").and_then(|id| st.waiting.iter().position(|w| w == id));
            i.map(|i| st.waiting.remove(i)).is_some()
        };
        if known {
            put(&out, &m);
        }
    }
    far.shut();
    let left = {
        let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
        if st.far.as_ref().is_some_and(|f| Arc::ptr_eq(f, &far)) {
            st.far = None;
        }
        std::mem::take(&mut st.waiting)
    };
    for id in left {
        put(&out, &answer(&id, "The person disconnected you in Tiephoid, or closed it. Ask them before connecting again (they get a new code).".into(), true));
    }
}

/// Runs until the input ends.
fn run(input: &mut dyn BufRead, out: Out, door: &str) {
    let state = Arc::new(Mutex::new(State::default()));
    let mut who = "An assistant".to_string();
    loop {
        let mut line = Vec::new();
        match input.take(MAX_LINE as u64 + 2).read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        if line.len() > MAX_LINE {
            put(&out, &fail(&Json::Null, -32700, "the message is too long"));
            break;
        }
        let Ok(line) = String::from_utf8(line) else { continue };
        if line.trim().is_empty() {
            continue;
        }
        let (id, method, params) = match open_message(&line) {
            Ok(v) => v,
            Err(Msg::Reply(r)) => {
                put(&out, &r);
                continue;
            }
            Err(_) => continue,
        };
        if method == "initialize" {
            if let Some(n) = params.get("clientInfo").and_then(|c| c.get("name")).and_then(Json::str) {
                who = clean(n, 40);
            }
        }
        if let Some(r) = basics(&id, &method, &params, Json::parse(CONNECT).ok()) {
            put(&out, &r);
            continue;
        }
        if method == "tools/call" && params.get("name").and_then(Json::str) == Some("connect") {
            let args = params.get("arguments").cloned().unwrap_or(Json::Null);
            let code = args.get("code").and_then(Json::str).unwrap_or("");
            let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
            let r = match only(&args, &["code"]) {
                Err(e) => Err(e),
                Ok(()) if st.far.is_some() => Err("You are connected already".to_string()),
                Ok(()) => link::knock(door, code, &who),
            };
            let (text, bad) = match r {
                Ok(far) => {
                    st.far = Some(far.clone());
                    let (state, out) = (state.clone(), out.clone());
                    std::thread::spawn(move || listen(far, state, out));
                    ("Connected. Say hello in the Assistant panel (say), then wait_for_user.".to_string(), false)
                }
                Err(e) => (e, true),
            };
            drop(st);
            put(&out, &answer(&id, text, bad));
            continue;
        }
        // Checked here as well, so nonsense never even crosses the link.
        let m = check(&line);
        let far = match &m {
            // (Noted as waiting while the link is known to be there: whatever happens
            // to it from now on, `listen` sees that every request gets an answer.)
            Msg::Ask(..) => {
                let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
                let far = st.far.clone();
                if far.is_some() {
                    st.waiting.push(id.clone());
                }
                far
            }
            Msg::Reply(r) => {
                put(&out, r);
                continue;
            }
            Msg::Nothing => continue,
        };
        let Some(far) = far else {
            put(&out, &answer(&id, "Not connected. Ask the person to press Connect in Tiephoid (Options > Extensions) and to give you the code, then use connect.".into(), true));
            continue;
        };
        let again = obj([("jsonrpc", s("2.0")), ("id", id), ("method", s(method)), ("params", params)]).text() + "\n";
        if far.write_all(again.as_bytes()).is_err() {
            far.shut(); // `listen` answers what is waiting
        }
    }
    let far = state.lock().unwrap_or_else(|e| e.into_inner()).far.take();
    if let Some(far) = far {
        far.shut();
    }
}

/// The command-line entry.
pub fn main() -> i32 {
    let door = match link::door_name() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let stdin = std::io::stdin();
    run(&mut stdin.lock(), Arc::new(Mutex::new(Box::new(std::io::stdout()))), &door);
    0
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::sync::mpsc::{channel, Receiver, Sender};
    use std::time::Duration;

    /// An assistant's side of the bridge, on threads.
    pub struct Fake {
        tx: Option<Sender<Vec<u8>>>,
        rx: Receiver<String>,
        n: u32,
    }
    struct ChanIn(Receiver<Vec<u8>>, Vec<u8>);
    impl Read for ChanIn {
        fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
            if self.1.is_empty() {
                self.1 = self.0.recv().unwrap_or_default();
            }
            let n = self.1.len().min(b.len());
            b[..n].copy_from_slice(&self.1[..n]);
            self.1.drain(..n);
            Ok(n)
        }
    }
    struct ChanOut(Sender<String>, Vec<u8>);
    impl Write for ChanOut {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.1.extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            let _ = self.0.send(String::from_utf8(std::mem::take(&mut self.1)).unwrap());
            Ok(())
        }
    }
    impl Fake {
        pub fn new(door: &str) -> Fake {
            let (tx, in_rx) = channel();
            let (out_tx, rx) = channel();
            let door = door.to_string();
            std::thread::spawn(move || run(&mut std::io::BufReader::new(ChanIn(in_rx, Vec::new())), Arc::new(Mutex::new(Box::new(ChanOut(out_tx, Vec::new())))), &door));
            let f = Fake { tx: Some(tx), rx, n: 0 };
            f.raw(r#"{"jsonrpc":"2.0","id":"i","method":"initialize","params":{"protocolVersion":"2025-06-18","clientInfo":{"name":"Test helper","version":"1"}}}"#);
            assert!(f.next().contains("tiephoid"));
            f.raw(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
            f
        }
        pub fn raw(&self, l: &str) {
            self.tx.as_ref().unwrap().send(format!("{l}\n").into_bytes()).unwrap();
        }
        pub fn next(&self) -> String {
            self.rx.recv_timeout(Duration::from_secs(15)).expect("an answer")
        }
        /// Asks without waiting for the answer.
        pub fn ask(&mut self, tool: &str, args: &str) {
            self.n += 1;
            self.raw(&format!(r#"{{"jsonrpc":"2.0","id":{},"method":"tools/call","params":{{"name":"{tool}","arguments":{args}}}}}"#, self.n));
        }
        /// The answer that came, if any: (refused, text).
        pub fn got(&self) -> Option<(bool, String)> {
            self.rx.try_recv().ok().map(|l| Self::open(&l))
        }
        pub fn open(l: &str) -> (bool, String) {
            let v = Json::parse(l.trim()).unwrap();
            let r = v.get("result").unwrap_or_else(|| panic!("{l}")).clone();
            (r.get("isError").and_then(Json::bool).unwrap(), r.get("content").unwrap().arr().unwrap()[0].get("text").unwrap().str().unwrap().to_string())
        }
        pub fn leave(&mut self) {
            self.tx = None;
        }
    }

    /// What `the_real_bridge` starts: this very program as the bridge (run by itself, nothing).
    #[test]
    fn as_the_bridge() {
        if let Ok(door) = std::env::var("TIEPHOID_TEST_BRIDGE") {
            run(&mut std::io::stdin().lock(), Arc::new(Mutex::new(Box::new(std::io::stdout()))), &door);
        }
    }

    /// The bridge as a program of its own, over the real pipes and the real link.
    #[test]
    fn the_real_bridge() {
        use std::process::{Command, Stdio};
        let door = link::tests::name("real");
        let code = link::new_code().unwrap();
        let open = link::Door::open(&door, &code, 60).unwrap();
        let mut p = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "ext::bridge::tests::as_the_bridge", "--nocapture"])
            .env("TIEPHOID_TEST_BRIDGE", &door)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut to = p.stdin.take().unwrap();
        // (The test program's own lines come first on the same output.)
        let mut from = std::io::BufReader::new(p.stdout.take().unwrap()).lines().map(|l| l.unwrap()).filter_map(|l| l.find("{\"jsonrpc\"").map(|i| l[i..].to_string()));
        writeln!(to, r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"clientInfo":{{"name":"Real"}}}}}}"#).unwrap();
        assert!(from.next().unwrap().contains("protocolVersion"));
        writeln!(to, r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"connect","arguments":{{"code":"{code}"}}}}}}"#).unwrap();
        assert!(!Fake::open(&from.next().unwrap()).0);
        let wire = link::tests::wait(|| match open.poll() {
            Some(link::AtDoor::In(name, w)) => {
                assert_eq!(name, "Real");
                Some(w)
            }
            _ => None,
        });
        writeln!(to, r#"{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{{"name":"status","arguments":{{}}}}}}"#).unwrap();
        let asked = link::tests::wait(|| match wire.poll() {
            Some(link::In::Line(l)) => Some(l),
            _ => None,
        });
        assert!(matches!(check(&asked), Msg::Ask(id, _) if id == Json::Num(3.0)));
        // The link ends with a request still open: it gets an answer.
        drop(wire);
        assert!(Fake::open(&from.next().unwrap()).1.contains("disconnected"));
        drop(to);
        assert!(p.wait().unwrap().success(), "it ends with its input");
    }

    #[test]
    fn nothing_works_without_the_code() {
        let mut f = Fake::new(&link::tests::name("nobody"));
        f.raw(r#"{"jsonrpc":"2.0","id":9,"method":"tools/list"}"#);
        assert!(f.next().contains(r#""name":"connect""#));
        f.ask("read_timeline", "{}");
        assert!(matches!(Fake::open(&f.next()), (true, t) if t.contains("Not connected")));
        f.ask("connect", r#"{"code":"ABCDE-FGHJK"}"#);
        assert!(matches!(Fake::open(&f.next()), (true, t) if t.contains("isn't waiting")));
        f.ask("connect", r#"{"code":"a","path":"x"}"#);
        assert!(Fake::open(&f.next()).0);
        f.ask("run", "{}");
        assert!(Fake::open(&f.next()).0);
        f.raw("nonsense");
        assert!(f.next().contains("error"));
    }
}
