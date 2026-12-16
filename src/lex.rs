//! PostgreSQL's SQL as tokens, each with the line it is on, and the
//! statements they make. Comments are left out; a dollar-quoted body is one
//! token, read as SQL of its own where that is wanted.

/// What a token is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// An unquoted word: a keyword, a name, `true`.
    Word,
    /// A name in double quotes.
    Quoted,
    /// A string in single quotes.
    Text,
    /// What stands between dollar quotes.
    Body,
    Number,
    /// An operator or a punctuation mark: `(`, `::`, `->>`.
    Mark,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: Kind,
    /// What it says: a name or a string without its quotes.
    pub text: String,
    /// The line it starts on, from 1.
    pub line: u32,
}

impl Token {
    /// Whether it is the keyword `word`, in any case.
    pub fn is_word(&self, word: &str) -> bool {
        self.kind == Kind::Word && self.text.eq_ignore_ascii_case(word)
    }

    /// Whether it is the operator or mark `mark`.
    pub fn is_mark(&self, mark: &str) -> bool {
        self.kind == Kind::Mark && self.text == mark
    }

    /// The name it is, as PostgreSQL keeps it: an unquoted one in lowercase.
    pub fn name(&self) -> Option<String> {
        match self.kind {
            Kind::Word => Some(self.text.to_lowercase()),
            Kind::Quoted => Some(self.text.clone()),
            _ => None,
        }
    }
}

/// What some editors write at a file's start, to say how it is kept.
pub const BOM: &str = "\u{feff}";

/// Operators of more than one character, the longest first.
const OPERATORS: [&str; 14] = [
    "->>", "#>>", "::", "->", "#>", "<>", "!=", "<=", ">=", "||", "&&", "@>", "<@", ":=",
];

/// The tokens of `sql`, whose first line is `line`.
pub fn tokens(sql: &str, line: u32) -> Vec<Token> {
    let b = sql.as_bytes();
    let mut out = Vec::new();
    // The mark some editors begin a file with is no part of it.
    let (mut i, mut line) = (if sql.starts_with(BOM) { BOM.len() } else { 0 }, line);
    let lines = |s: &str| s.bytes().filter(|c| *c == b'\n').count() as u32;
    while i < b.len() {
        let rest = &sql[i..];
        let c = b[i];
        if c == b'\n' {
            line += 1;
            i += 1;
        } else if c.is_ascii_whitespace() {
            i += 1;
        } else if rest.starts_with("--") || (c == b'\\' && at_line_start(b, i)) {
            // A comment, or one of psql's own commands in a dump.
            i += rest.find('\n').unwrap_or(rest.len());
        } else if rest.starts_with("/*") {
            let end = comment_end(b, i);
            line += lines(&sql[i..end]);
            i = end;
        } else if c == b'"' || c == b'\'' {
            let escapes = c == b'\'' && escaped(b, i);
            let (text, end) = quoted(sql, i, c, escapes);
            if escapes {
                out.pop();
            }
            let kind = if c == b'"' { Kind::Quoted } else { Kind::Text };
            out.push(Token { kind, text, line });
            line += lines(&sql[i..end]);
            i = end;
        } else if let Some((body, end)) = dollar_quoted(sql, i) {
            let text = sql[body.0..body.1].to_string();
            out.push(Token {
                kind: Kind::Body,
                text,
                line,
            });
            line += lines(&sql[i..end]);
            i = end;
        } else if c.is_ascii_digit() {
            let len = rest
                .bytes()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == b'.')
                .count();
            out.push(Token {
                kind: Kind::Number,
                text: rest[..len].to_string(),
                line,
            });
            i += len;
        } else if word_byte(c) {
            let len = rest
                .bytes()
                .take_while(|c| word_byte(*c) || c.is_ascii_digit() || *c == b'$')
                .count();
            out.push(Token {
                kind: Kind::Word,
                text: rest[..len].to_string(),
                line,
            });
            i += len;
        } else {
            let mark = OPERATORS.iter().find(|op| rest.starts_with(**op));
            let len = mark.map_or(1, |op| op.len());
            out.push(Token {
                kind: Kind::Mark,
                text: rest[..len].to_string(),
                line,
            });
            i += len;
        }
    }
    out
}

/// A letter of a name: `_`, an ASCII letter, or any byte of another one.
fn word_byte(c: u8) -> bool {
    c == b'_' || c.is_ascii_alphabetic() || c >= 0x80
}

fn at_line_start(b: &[u8], i: usize) -> bool {
    i == 0 || b[i - 1] == b'\n'
}

/// Whether the string starting at `i` is an `E'…'`, whose backslashes
/// escape.
fn escaped(b: &[u8], i: usize) -> bool {
    i > 0
        && matches!(b[i - 1], b'e' | b'E')
        && (i < 2 || !(word_byte(b[i - 2]) || b[i - 2].is_ascii_digit()))
}

/// The end of the comment at `i`; they nest.
fn comment_end(b: &[u8], i: usize) -> usize {
    let (mut depth, mut j) = (0, i);
    while j < b.len() {
        if b[j..].starts_with(b"/*") {
            depth += 1;
            j += 2;
        } else if b[j..].starts_with(b"*/") {
            depth -= 1;
            j += 2;
            if depth == 0 {
                return j;
            }
        } else {
            j += 1;
        }
    }
    b.len()
}

/// What the quotes `q` at `i` hold, and where they end. A quote doubled is
/// one of the text's own.
fn quoted(sql: &str, i: usize, q: u8, escapes: bool) -> (String, usize) {
    let b = sql.as_bytes();
    let (mut text, mut from, mut j) = (String::new(), i + 1, i + 1);
    while j < b.len() {
        if escapes && b[j] == b'\\' {
            j += 2;
        } else if b[j] == q {
            if b.get(j + 1) != Some(&q) {
                text.push_str(&sql[from..j]);
                return (text, j + 1);
            }
            text.push_str(&sql[from..=j]);
            j += 2;
            from = j;
        } else {
            j += 1;
        }
    }
    text.push_str(sql.get(from..).unwrap_or_default());
    (text, b.len())
}

/// Where the body of the dollar-quoted text at `i` starts and ends, and
/// where the whole of it ends: `$$…$$`, `$function$…$function$`.
fn dollar_quoted(sql: &str, i: usize) -> Option<((usize, usize), usize)> {
    let rest = sql[i..].strip_prefix('$')?;
    let len = rest.find('$')?;
    let tag = &rest[..len];
    let named = tag.bytes().all(|c| word_byte(c) || c.is_ascii_digit());
    if !named || tag.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let fence = &sql[i..i + len + 2];
    let body = i + fence.len();
    let end = sql[body..].find(fence).map(|n| body + n);
    Some(match end {
        Some(end) => ((body, end), end + fence.len()),
        None => ((body, sql.len()), sql.len()),
    })
}

/// The statements of `tokens`: what stands between semicolons.
pub fn statements(tokens: &[Token]) -> Vec<&[Token]> {
    let mut depth = 0usize;
    tokens
        .split(|t| {
            match t.text.as_str() {
                "(" if t.kind == Kind::Mark => depth += 1,
                ")" if t.kind == Kind::Mark => depth = depth.saturating_sub(1),
                _ => {}
            }
            depth == 0 && t.is_mark(";")
        })
        .filter(|s| !s.is_empty())
        .collect()
}

/// Where the parentheses opened at `i` end: the place after the closing one.
pub fn group_end(t: &[Token], i: usize) -> usize {
    let mut depth = 0usize;
    for (n, token) in t.iter().enumerate().skip(i) {
        if token.is_mark("(") {
            depth += 1;
        } else if token.is_mark(")") {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return n + 1;
            }
        }
    }
    t.len()
}

/// Where in `t` a token outside parentheses (and `CASE … END`) is one that
/// `wanted` takes, the first from `from`.
pub fn find_outside(t: &[Token], from: usize, wanted: impl Fn(&Token) -> bool) -> Option<usize> {
    let mut depth = 0usize;
    for (n, token) in t.iter().enumerate().skip(from) {
        if depth == 0 && wanted(token) {
            return Some(n);
        }
        if token.is_mark("(") || token.is_mark("[") || token.is_word("case") {
            depth += 1;
        } else if token.is_mark(")") || token.is_mark("]") || token.is_word("end") {
            depth = depth.saturating_sub(1);
        }
    }
    None
}

/// `t` written out again, on one line: names without quotes they do not
/// need, and the spaces a reader expects.
pub fn written(t: &[Token]) -> String {
    let mut out = String::new();
    for (n, token) in t.iter().enumerate() {
        let before = n.checked_sub(1).map(|n| &t[n]);
        if before.is_some_and(|before| spaced(before, token)) {
            out.push(' ');
        }
        match token.kind {
            Kind::Text => {
                out.push('\'');
                out.push_str(&token.text.replace('\'', "''"));
                out.push('\'');
            }
            Kind::Quoted if !plain_name(&token.text) => {
                out.push('"');
                out.push_str(&token.text);
                out.push('"');
            }
            Kind::Body => out.push('…'),
            _ => out.push_str(&token.text),
        }
    }
    out
}

/// Whether a name is one PostgreSQL reads the same without quotes.
fn plain_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c == '_' || c.is_ascii_lowercase())
        && chars.all(|c| c == '_' || c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// Whether a space stands between two tokens as they are written.
fn spaced(before: &Token, token: &Token) -> bool {
    const TIGHT: [&str; 6] = ["(", ")", ",", ".", "::", "["];
    /// Words a parenthesis stands apart from.
    const APART: [&str; 12] = [
        "and", "or", "not", "in", "exists", "select", "from", "where", "any", "as", "on", "is",
    ];
    if token.kind == Kind::Mark && TIGHT.contains(&token.text.as_str()) {
        return token.text == "("
            && match before.kind {
                Kind::Word => APART.iter().any(|w| before.is_word(w)),
                Kind::Mark => !TIGHT.contains(&before.text.as_str()),
                _ => false,
            };
    }
    if token.is_mark("]") {
        return false;
    }
    !(before.kind == Kind::Mark && ["(", ".", "::", "["].contains(&before.text.as_str()))
}
