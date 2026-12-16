//! JSON, read: what Supabase answers. Kept as it was written; a value that
//! is not there, or not what it was taken for, is nothing.

/// A JSON value.
#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    /// A number as it was written: those too large for an `f64` are said as
    /// they came.
    Number(String),
    Text(String),
    List(Vec<Json>),
    Object(Vec<(String, Json)>),
}

/// How deep values may be in each other.
const DEEPEST: usize = 64;

impl Json {
    /// `text` read whole, or nothing where it is no JSON.
    pub fn read(text: &str) -> Option<Json> {
        let mut reader = Reader {
            text,
            at: 0,
            depth: 0,
        };
        let value = reader.value()?;
        reader.space();
        (reader.at == text.len()).then_some(value)
    }

    /// The value of `key`.
    pub fn get(&self, key: &str) -> &Json {
        match self {
            Json::Object(pairs) => pairs
                .iter()
                .find(|(k, _)| k == key)
                .map_or(&Json::Null, |(_, v)| v),
            _ => &Json::Null,
        }
    }

    /// The values of a list; none of anything else.
    pub fn list(&self) -> &[Json] {
        match self {
            Json::List(values) => values,
            _ => &[],
        }
    }

    pub fn pairs(&self) -> &[(String, Json)] {
        match self {
            Json::Object(pairs) => pairs,
            _ => &[],
        }
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            Json::Text(text) => Some(text),
            _ => None,
        }
    }

    /// The text of `key`; empty where there is none.
    pub fn said(&self, key: &str) -> &str {
        self.get(key).text().unwrap_or_default()
    }

    /// A count: a number, or one written as a text, as a database that
    /// counts past what a number holds writes them.
    pub fn count(&self) -> Option<u64> {
        let written = match self {
            Json::Number(n) => n,
            Json::Text(text) => text,
            _ => return None,
        };
        written.parse().ok().or_else(|| {
            let n: f64 = written.parse().ok()?;
            (n.is_finite() && n >= 0.0).then_some(n as u64)
        })
    }

    /// The value in a few words, for a cell of a table.
    pub fn words(&self) -> String {
        match self {
            Json::Null => String::new(),
            Json::Bool(b) => b.to_string(),
            Json::Number(n) => n.clone(),
            Json::Text(text) => text.clone(),
            other => other.written(),
        }
    }

    /// The value as JSON.
    pub fn written(&self) -> String {
        match self {
            Json::Null => "null".into(),
            Json::Bool(b) => b.to_string(),
            Json::Number(n) => n.clone(),
            Json::Text(text) => quoted(text),
            Json::List(values) => {
                let values: Vec<String> = values.iter().map(Json::written).collect();
                format!("[{}]", values.join(","))
            }
            Json::Object(pairs) => {
                let pair = |(k, v): &(String, Json)| format!("{}:{}", quoted(k), v.written());
                let pairs: Vec<String> = pairs.iter().map(pair).collect();
                format!("{{{}}}", pairs.join(","))
            }
        }
    }
}

/// `text` as a JSON string.
pub fn quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

struct Reader<'a> {
    text: &'a str,
    at: usize,
    depth: usize,
}

impl Reader<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    fn take(&mut self, word: &str) -> Option<()> {
        self.text[self.at..].starts_with(word).then(|| {
            self.at += word.len();
        })
    }

    fn value(&mut self) -> Option<Json> {
        self.space();
        if self.depth >= DEEPEST {
            return None;
        }
        self.depth += 1;
        let value = match self.peek()? {
            b'n' => self.take("null").map(|()| Json::Null),
            b't' => self.take("true").map(|()| Json::Bool(true)),
            b'f' => self.take("false").map(|()| Json::Bool(false)),
            b'"' => self.string().map(Json::Text),
            b'[' => self.many(b']', |r| r.value()).map(Json::List),
            b'{' => self
                .many(b'}', |r| {
                    let key = r.string()?;
                    r.space();
                    r.take(":")?;
                    Some((key, r.value()?))
                })
                .map(Json::Object),
            _ => self.number(),
        };
        self.depth -= 1;
        value
    }

    /// What stands between brackets, with commas between: each read by
    /// `one`, to the bracket `end`.
    fn many<T>(&mut self, end: u8, mut one: impl FnMut(&mut Self) -> Option<T>) -> Option<Vec<T>> {
        self.at += 1;
        let mut out = Vec::new();
        self.space();
        if self.peek()? == end {
            self.at += 1;
            return Some(out);
        }
        loop {
            self.space();
            out.push(one(self)?);
            self.space();
            let next = self.peek()?;
            self.at += 1;
            match next {
                b',' => {}
                next if next == end => return Some(out),
                _ => return None,
            }
        }
    }

    fn number(&mut self) -> Option<Json> {
        let rest = &self.text[self.at..];
        let in_number = |c: char| matches!(c, '0'..='9' | '-' | '+' | '.' | 'e' | 'E');
        let long = rest.find(|c| !in_number(c)).unwrap_or(rest.len());
        let written = &rest[..long];
        written.parse::<f64>().ok()?;
        self.at += long;
        Some(Json::Number(written.to_string()))
    }

    fn string(&mut self) -> Option<String> {
        self.take("\"")?;
        let mut out = String::new();
        loop {
            let rest = &self.text[self.at..];
            let next = rest.find(['"', '\\'])?;
            out.push_str(&rest[..next]);
            self.at += next + 1;
            if rest.as_bytes()[next] == b'"' {
                return Some(out);
            }
            let escaped = self.peek()?;
            self.at += 1;
            out.push(match escaped {
                b'"' => '"',
                b'\\' => '\\',
                b'/' => '/',
                b'b' => '\u{8}',
                b'f' => '\u{c}',
                b'n' => '\n',
                b'r' => '\r',
                b't' => '\t',
                b'u' => self.unit()?,
                _ => return None,
            });
        }
    }

    /// The character of a `\u` and its four digits, and of the second half
    /// after it for one written as two.
    fn unit(&mut self) -> Option<char> {
        let first = self.digits()?;
        if !(0xd800..0xdc00).contains(&first) {
            return Some(char::from_u32(first).unwrap_or(char::REPLACEMENT_CHARACTER));
        }
        let there = self.at;
        if self.take("\\u").is_some() {
            let second = self.digits()?;
            if (0xdc00..0xe000).contains(&second) {
                return char::from_u32(0x10000 + ((first - 0xd800) << 10) + (second - 0xdc00));
            }
        }
        self.at = there;
        Some(char::REPLACEMENT_CHARACTER)
    }

    fn digits(&mut self) -> Option<u32> {
        let four = self.text.get(self.at..self.at + 4)?;
        self.at += 4;
        let plain = four.bytes().all(|b| b.is_ascii_hexdigit());
        plain.then(|| u32::from_str_radix(four, 16).ok())?
    }
}
