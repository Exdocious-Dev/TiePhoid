//! JSON for the extension messages (RFC 8259), strict on purpose: what comes
//! in is written by programs we don't trust. Depth, count of values and size
//! are limited, a key given twice is refused, and nothing is ever guessed.

use std::fmt::Write;

/// How deep values may sit in each other.
const MAX_DEPTH: usize = 16;
/// How many values a message may hold.
const MAX_VALUES: usize = 20_000;

#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(v) => v.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn num(&self) -> Option<f64> {
        match self {
            Json::Num(n) => Some(*n),
            _ => None,
        }
    }
    pub fn bool(&self) -> Option<bool> {
        match self {
            Json::Bool(b) => Some(*b),
            _ => None,
        }
    }
    pub fn arr(&self) -> Option<&[Json]> {
        match self {
            Json::Arr(v) => Some(v),
            _ => None,
        }
    }

    /// Reads one value filling all of `text`.
    pub fn parse(text: &str) -> Result<Json, &'static str> {
        let mut p = Parser { b: text.as_bytes(), text, at: 0, values: 0 };
        let v = p.value(0)?;
        p.space();
        if p.at != p.b.len() {
            return Err("something follows the value");
        }
        Ok(v)
    }

    /// One line of text (no line breaks: they are escaped inside strings).
    pub fn text(&self) -> String {
        let mut s = String::new();
        self.write(&mut s);
        s
    }

    fn write(&self, out: &mut String) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            // (No JSON number for infinity / NaN.)
            Json::Num(n) if !n.is_finite() => out.push_str("null"),
            // (Very large and very small ones with an exponent: never hundreds of digits.)
            Json::Num(n) if *n != 0.0 && !(1e-6..1e15).contains(&n.abs()) => {
                let _ = write!(out, "{n:e}");
            }
            Json::Num(n) => {
                let _ = write!(out, "{n}");
            }
            Json::Str(s) => write_str(s, out),
            Json::Arr(v) => {
                out.push('[');
                for (i, x) in v.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    x.write(out);
                }
                out.push(']');
            }
            Json::Obj(v) => {
                out.push('{');
                for (i, (k, x)) in v.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_str(k, out);
                    out.push(':');
                    x.write(out);
                }
                out.push('}');
            }
        }
    }
}

/// An object from its fields.
pub fn obj<const N: usize>(fields: [(&str, Json); N]) -> Json {
    Json::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

pub fn s(text: impl Into<String>) -> Json {
    Json::Str(text.into())
}

/// A number rounded to thousandths (times in seconds).
pub fn secs(t: f64) -> Json {
    Json::Num((t * 1000.0).round() / 1000.0)
}

fn write_str(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c == '\u{7f}' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

struct Parser<'a> {
    b: &'a [u8],
    text: &'a str,
    at: usize,
    values: usize,
}

impl Parser<'_> {
    fn space(&mut self) {
        while matches!(self.b.get(self.at), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    fn word(&mut self, w: &str, v: Json) -> Result<Json, &'static str> {
        if self.b[self.at..].starts_with(w.as_bytes()) {
            self.at += w.len();
            Ok(v)
        } else {
            Err("not a value")
        }
    }

    fn value(&mut self, depth: usize) -> Result<Json, &'static str> {
        if depth > MAX_DEPTH {
            return Err("nested too deep");
        }
        self.values += 1;
        if self.values > MAX_VALUES {
            return Err("too many values");
        }
        self.space();
        match self.b.get(self.at) {
            Some(b'{') => {
                self.at += 1;
                let mut v: Vec<(String, Json)> = Vec::new();
                self.space();
                if self.b.get(self.at) == Some(&b'}') {
                    self.at += 1;
                    return Ok(Json::Obj(v));
                }
                loop {
                    self.space();
                    let k = self.string()?;
                    if v.len() >= 64 {
                        return Err("too many fields");
                    }
                    if v.iter().any(|(o, _)| *o == k) {
                        return Err("a field is given twice");
                    }
                    self.space();
                    if self.b.get(self.at) != Some(&b':') {
                        return Err("a : is missing");
                    }
                    self.at += 1;
                    let x = self.value(depth + 1)?;
                    v.push((k, x));
                    self.space();
                    match self.b.get(self.at) {
                        Some(b',') => self.at += 1,
                        Some(b'}') => {
                            self.at += 1;
                            return Ok(Json::Obj(v));
                        }
                        _ => return Err("an object isn't closed"),
                    }
                }
            }
            Some(b'[') => {
                self.at += 1;
                let mut v = Vec::new();
                self.space();
                if self.b.get(self.at) == Some(&b']') {
                    self.at += 1;
                    return Ok(Json::Arr(v));
                }
                loop {
                    v.push(self.value(depth + 1)?);
                    self.space();
                    match self.b.get(self.at) {
                        Some(b',') => self.at += 1,
                        Some(b']') => {
                            self.at += 1;
                            return Ok(Json::Arr(v));
                        }
                        _ => return Err("a list isn't closed"),
                    }
                }
            }
            Some(b'"') => Ok(Json::Str(self.string()?)),
            Some(b't') => self.word("true", Json::Bool(true)),
            Some(b'f') => self.word("false", Json::Bool(false)),
            Some(b'n') => self.word("null", Json::Null),
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Err("not a value"),
        }
    }

    fn digits(&mut self) -> usize {
        let a = self.at;
        while self.b.get(self.at).is_some_and(|c| c.is_ascii_digit()) {
            self.at += 1;
        }
        self.at - a
    }

    fn number(&mut self) -> Result<Json, &'static str> {
        let a = self.at;
        if self.b[self.at] == b'-' {
            self.at += 1;
        }
        let first = self.b.get(self.at).copied();
        let n = self.digits();
        if n == 0 || (first == Some(b'0') && n > 1) {
            return Err("not a number");
        }
        if self.b.get(self.at) == Some(&b'.') {
            self.at += 1;
            if self.digits() == 0 {
                return Err("not a number");
            }
        }
        if matches!(self.b.get(self.at), Some(b'e' | b'E')) {
            self.at += 1;
            if matches!(self.b.get(self.at), Some(b'+' | b'-')) {
                self.at += 1;
            }
            if self.digits() == 0 {
                return Err("not a number");
            }
        }
        if self.at - a > 40 {
            return Err("a number is too long");
        }
        match self.text[a..self.at].parse::<f64>() {
            Ok(n) if n.is_finite() => Ok(Json::Num(n)),
            _ => Err("a number is out of range"),
        }
    }

    fn hex4(&mut self) -> Result<u32, &'static str> {
        let h = self.b.get(self.at..self.at + 4).ok_or("a \\u is cut short")?;
        let mut v = 0;
        for c in h {
            v = v * 16 + (*c as char).to_digit(16).ok_or("a \\u is not hex")?;
        }
        self.at += 4;
        Ok(v)
    }

    fn string(&mut self) -> Result<String, &'static str> {
        if self.b.get(self.at) != Some(&b'"') {
            return Err("a name is missing");
        }
        self.at += 1;
        let mut out = String::new();
        loop {
            let a = self.at;
            while self.b.get(self.at).is_some_and(|c| *c != b'"' && *c != b'\\' && *c >= 0x20) {
                self.at += 1;
            }
            // (Stops only at ASCII bytes, so always on a character's edge.)
            out.push_str(&self.text[a..self.at]);
            match self.b.get(self.at) {
                Some(b'"') => {
                    self.at += 1;
                    return Ok(out);
                }
                Some(b'\\') => {
                    self.at += 1;
                    let c = *self.b.get(self.at).ok_or("text isn't closed")?;
                    self.at += 1;
                    out.push(match c {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let mut v = self.hex4()?;
                            if (0xD800..0xDC00).contains(&v) {
                                if self.b.get(self.at..self.at + 2) != Some(b"\\u") {
                                    return Err("half a character");
                                }
                                self.at += 2;
                                let lo = self.hex4()?;
                                if !(0xDC00..0xE000).contains(&lo) {
                                    return Err("half a character");
                                }
                                v = 0x10000 + ((v - 0xD800) << 10) + (lo - 0xDC00);
                            }
                            char::from_u32(v).ok_or("half a character")?
                        }
                        _ => return Err("an unknown escape"),
                    });
                }
                _ => return Err("text isn't closed"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_writes() {
        let t = r#"{"a":[1,-2.5,1e3,true,false,null],"b":{"c":"x\n\"\u00e9\ud83d\ude00"},"e":[],"o":{}}"#;
        let v = Json::parse(t).unwrap();
        assert_eq!(v.get("b").unwrap().get("c").unwrap().str(), Some("x\n\"\u{e9}\u{1f600}"));
        assert_eq!(v.get("a").unwrap().arr().unwrap()[2].num(), Some(1000.0));
        assert_eq!(Json::parse(&v.text()).unwrap(), v, "its own text reads back the same");
        assert!(!v.text().contains('\n'), "always one line");
        assert_eq!(Json::Num(f64::NAN).text(), "null");
    }

    #[test]
    fn refuses_what_is_not_json() {
        for t in ["", " ", "{", "[1,]", "{\"a\":1,}", "{a:1}", "01", "1.", "+1", ".5", "1e", "\"\\x\"", "\"a", "\"\n\"", "\"\\ud800\"", "\"\\ud800\\u0041\"", "\"\\udc00\"", "nul", "1 2", "{\"a\":1,\"a\":2}", "1e999", "\"\\u12\"", "NaN", "'a'", "\u{feff}1"] {
            assert!(Json::parse(t).is_err(), "{t:?} must be refused");
        }
        assert!(Json::parse(&"[".repeat(100_000)).is_err(), "deep nesting stops early");
        assert!(Json::parse(&format!("[{}1]", "1,".repeat(MAX_VALUES))).is_err(), "too many values");
    }

    /// Damaged and random messages are refused or read, never a crash.
    #[test]
    fn survives_damage() {
        let good = r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"say","arguments":{"text":"h\u00e9 \ud83d\ude00 \\ ok","n":[1.5e-3,{"x":null}]}}}"#;
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        for _ in 0..40_000 {
            let mut b = good.as_bytes().to_vec();
            for _ in 0..1 + next() % 4 {
                let i = next() as usize % b.len();
                match next() % 3 {
                    0 => b[i] = next() as u8,
                    1 => drop(b.remove(i)),
                    _ => b.insert(i, b"\"\\{}[]:,0eu-"[next() as usize % 12]),
                }
            }
            let t = String::from_utf8_lossy(&b).into_owned();
            if let Ok(v) = Json::parse(&t) {
                assert_eq!(Json::parse(&v.text()).as_ref(), Ok(&v), "{t}");
            }
        }
    }
}
