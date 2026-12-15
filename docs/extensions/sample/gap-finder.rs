//! Tiephoid's sample extension: finds long stretches without words and
//! suggests cutting them. One file, nothing but the standard library.
//!
//!     rustc --edition 2021 -O gap-finder.rs
//!
//! It talks in lines of JSON: requests go out on its output, answers come in on
//! its input. It sees only what the person at the editor agrees to, and nothing
//! it suggests happens until they press Apply.

use std::io::{BufRead, Write};

/// Stretches without words this long (seconds) are worth a cut.
const LONG: f64 = 2.0;
/// Left around the words, so nothing sounds clipped.
const AIR: f64 = 0.3;

struct Tiephoid {
    input: std::io::Lines<std::io::StdinLock<'static>>,
    n: u32,
}

impl Tiephoid {
    fn send(&mut self, method: &str, params: &str) -> String {
        self.n += 1;
        println!(r#"{{"jsonrpc":"2.0","id":{},"method":"{method}","params":{params}}}"#, self.n);
        let _ = std::io::stdout().flush();
        match self.input.next() {
            Some(Ok(l)) => l,
            _ => std::process::exit(0), // Tiephoid closed, or we were switched off
        }
    }

    /// One of the requests; the text of its answer, or why it was refused.
    fn call(&mut self, name: &str, arguments: &str) -> Result<String, String> {
        let l = self.send("tools/call", &format!(r#"{{"name":"{name}","arguments":{arguments}}}"#));
        // The answer's text is JSON inside JSON: taking off one layer of quoting
        // is all this sample needs. (A bigger extension would parse it properly.)
        let ok = l.contains(r#""isError":false"#);
        let t = l.replace(r#"\""#, "\"");
        if ok {
            Ok(t)
        } else {
            Err(t)
        }
    }

    fn say(&mut self, text: &str) {
        let _ = self.call("say", &format!(r#"{{"text":"{text}"}}"#));
    }
}

/// The number after `key` at the start of `t`.
fn number(t: &str, key: &str) -> Option<f64> {
    let t = t.strip_prefix(key)?;
    let end = t.find(|c: char| !c.is_ascii_digit() && !matches!(c, '.' | '-' | 'e')).unwrap_or(t.len());
    t[..end].parse().ok()
}

/// Where the lines of words start and end.
fn lines(t: &str) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    for (i, _) in t.match_indices(r#"{"from":"#) {
        let Some(from) = number(&t[i..], r#"{"from":"#) else { continue };
        let Some(j) = t[i..].find(r#""to":"#) else { continue };
        if let Some(to) = number(&t[i + j..], r#""to":"#) {
            out.push((from, to));
        }
    }
    out
}

fn look(t: &mut Tiephoid) {
    // Asks the person the first time: until they said yes, the answer is "not yet".
    let words = match t.call("read_words", "{}") {
        Ok(w) => w,
        Err(e) if e.contains("Not yet") => return t.say("May I read the words? Press Yes above, then write go again."),
        Err(_) => return t.say("I can't read the words, so I can't look for gaps."),
    };
    let revision = words.split(r#""revision":""#).nth(1).and_then(|r| r.split('"').next()).unwrap_or("").to_string();
    let all = lines(&words);
    let mut edits = Vec::new();
    let mut quiet = 0.0;
    let mut said_to = all.first().map_or(0.0, |l| l.1);
    for (from, to) in all.iter().skip(1) {
        let gap = from - said_to;
        if gap >= LONG && edits.len() < 300 {
            edits.push(format!(r#"{{"do":"cut","from":{:.3},"to":{:.3},"note":"{gap:.1} s without words"}}"#, said_to + AIR, from - AIR));
            quiet += gap - 2.0 * AIR;
        }
        said_to = said_to.max(*to);
    }
    if edits.is_empty() {
        return t.say("There are no long gaps between the words.");
    }
    let a = format!(r#"{{"title":"Cut the long gaps","why":"About {quiet:.0} seconds where nobody says a word. Untick what should stay.","revision":"{revision}","edits":[{}]}}"#, edits.join(","));
    if t.call("suggest_edits", &a).is_err() {
        t.say("That didn't work. Is my last suggestion still open? Answer that one first, then write go again.");
    }
}

fn main() {
    let mut t = Tiephoid { input: std::io::stdin().lines(), n: 0 };
    t.send("initialize", r#"{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"Gap finder","version":"1.0"}}"#);
    println!(r#"{{"jsonrpc":"2.0","method":"notifications/initialized"}}"#);
    t.say("Write go, and I'll look for long stretches without words.");
    loop {
        // Waits up to 45 seconds; no events: nothing was written, listen again.
        match t.call("wait_for_user", r#"{"seconds":45}"#) {
            Ok(e) if e.contains(r#""type":"message""#) => look(&mut t),
            Ok(_) => {}
            Err(_) => std::thread::sleep(std::time::Duration::from_secs(2)),
        }
    }
}
