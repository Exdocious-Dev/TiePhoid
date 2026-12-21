// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Reading and writing JSON (RFC 8259), for the platforms' answers. What
//! comes in is not trusted: nesting is limited and bad text is an error.

#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    List(Vec<Json>),
    Map(Vec<(String, Json)>),
}

const MAX_DEPTH: usize = 32;

impl Json {
    pub fn parse(text: &[u8]) -> Option<Json> {
        let t = std::str::from_utf8(text).ok()?;
        let mut p = Parser { b: t.as_bytes(), t, i: 0 };
        let v = p.value(0)?;
        p.space();
        (p.i == p.b.len()).then_some(v)
    }

    /// The value at `path` ("items.0.snippet.title").
    pub fn at(&self, path: &str) -> Option<&Json> {
        path.split('.').try_fold(self, |v, k| match v {
            Json::Map(m) => m.iter().find(|(n, _)| n == k).map(|(_, v)| v),
            Json::List(l) => l.get(k.parse::<usize>().ok()?),
            _ => None,
        })
    }

    pub fn text(&self, path: &str) -> Option<&str> {
        match self.at(path)? {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn num(&self, path: &str) -> Option<f64> {
        match self.at(path)? {
            Json::Num(n) => Some(*n),
            _ => None,
        }
    }
}

/// `s` as a JSON string, quotes included.
pub fn quoted(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

struct Parser<'a> {
    b: &'a [u8],
    t: &'a str,
    i: usize,
}

impl Parser<'_> {
    fn space(&mut self) {
        while matches!(self.b.get(self.i), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.i += 1;
        }
    }

    fn eat(&mut self, c: u8) -> bool {
        self.space();
        let yes = self.b.get(self.i) == Some(&c);
        self.i += yes as usize;
        yes
    }

    fn word(&mut self, w: &str, v: Json) -> Option<Json> {
        self.b[self.i..].starts_with(w.as_bytes()).then(|| {
            self.i += w.len();
            v
        })
    }

    fn value(&mut self, depth: usize) -> Option<Json> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.space();
        match *self.b.get(self.i)? {
            b'n' => self.word("null", Json::Null),
            b't' => self.word("true", Json::Bool(true)),
            b'f' => self.word("false", Json::Bool(false)),
            b'"' => self.string().map(Json::Str),
            b'[' => {
                self.i += 1;
                let mut l = Vec::new();
                if self.eat(b']') {
                    return Some(Json::List(l));
                }
                loop {
                    l.push(self.value(depth + 1)?);
                    if self.eat(b']') {
                        return Some(Json::List(l));
                    }
                    if !self.eat(b',') {
                        return None;
                    }
                }
            }
            b'{' => {
                self.i += 1;
                let mut m = Vec::new();
                if self.eat(b'}') {
                    return Some(Json::Map(m));
                }
                loop {
                    self.space();
                    let k = self.string()?;
                    if !self.eat(b':') {
                        return None;
                    }
                    m.push((k, self.value(depth + 1)?));
                    if self.eat(b'}') {
                        return Some(Json::Map(m));
                    }
                    if !self.eat(b',') {
                        return None;
                    }
                }
            }
            b'-' | b'0'..=b'9' => {
                let a = self.i;
                while matches!(self.b.get(self.i), Some(b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')) {
                    self.i += 1;
                }
                self.t[a..self.i].parse().ok().map(Json::Num)
            }
            _ => None,
        }
    }

    fn hex4(&mut self) -> Option<u32> {
        let h = self.t.get(self.i..self.i + 4)?;
        if !h.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        self.i += 4;
        u32::from_str_radix(h, 16).ok()
    }

    fn string(&mut self) -> Option<String> {
        if self.b.get(self.i) != Some(&b'"') {
            return None;
        }
        self.i += 1;
        let mut o = String::new();
        loop {
            let c = self.t.get(self.i..)?.chars().next()?;
            self.i += c.len_utf8();
            match c {
                '"' => return Some(o),
                '\\' => {
                    let e = *self.b.get(self.i)?;
                    self.i += 1;
                    o.push(match e {
                        b'n' => '\n',
                        b't' => '\t',
                        b'r' => '\r',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'"' | b'\\' | b'/' => e as char,
                        b'u' => {
                            let hi = self.hex4()?;
                            let code = if (0xD800..0xDC00).contains(&hi) {
                                if self.b.get(self.i..self.i + 2) != Some(b"\\u") {
                                    return None;
                                }
                                self.i += 2;
                                let lo = self.hex4()?;
                                0x10000 + ((hi - 0xD800) << 10) + lo.checked_sub(0xDC00).filter(|l| *l < 0x400)?
                            } else {
                                hi
                            };
                            char::from_u32(code)?
                        }
                        _ => return None,
                    });
                }
                c if (c as u32) < 0x20 => return None,
                c => o.push(c),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_answers_and_refuses_nonsense() {
        let j = Json::parse(r#" {"items":[{"id":"UC1","snippet":{"title":"Caf\u00e9 \ud83d\ude00 \"x\""}}],"n":-1.5e2,"ok":true,"z":null} "#.as_bytes()).unwrap();
        assert_eq!(j.text("items.0.snippet.title"), Some("Café 😀 \"x\""));
        assert_eq!(j.num("n"), Some(-150.0));
        assert_eq!(j.at("ok"), Some(&Json::Bool(true)));
        assert_eq!(j.at("items.1.id"), None);
        for bad in ["", "{", "[1,]", "{\"a\"}", "\"a", "nul", "[1] 2", "\"\\ud83d\"", "\"\\u00\u{e9}0\"", "{\"a\":1,}", "\"a\nb\""] {
            assert_eq!(Json::parse(bad.as_bytes()), None, "{bad}");
        }
        assert_eq!(Json::parse("[".repeat(100_000).as_bytes()), None, "deep nesting is refused, not a crash");
        assert_eq!(Json::parse(&[0xff, 0xfe]), None);
    }

    #[test]
    fn text_goes_out_and_comes_back_the_same() {
        let s = "A \"quote\", a \\ slash,\na line\tand é 😀 \u{1}";
        assert_eq!(Json::parse(quoted(s).as_bytes()), Some(Json::Str(s.into())));
    }
}
