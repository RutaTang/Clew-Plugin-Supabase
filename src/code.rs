//! Where a project's code uses Supabase: the tables it reads and writes
//! (`supabase.from("invoices").insert(…)`), the database functions, edge
//! functions and buckets it names. The client libraries say it alike in
//! TypeScript, Python, Dart, Swift and Kotlin.

use crate::schema::{Name, Verb};

/// What a call does to the table it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Does {
    Verb(Verb),
    /// Inserts, or updates what is there.
    Upsert,
    /// Is told of its changes.
    Listen,
}

impl Does {
    pub fn title(self) -> &'static str {
        match self {
            Does::Verb(verb) => verb.title(),
            Does::Upsert => "Upsert",
            Does::Listen => "Realtime",
        }
    }

    /// What it must be allowed to do.
    pub fn needs(self) -> &'static [Verb] {
        match self {
            Does::Verb(Verb::Read) | Does::Listen => &[Verb::Read],
            Does::Verb(Verb::Insert) => &[Verb::Insert],
            Does::Verb(Verb::Update) => &[Verb::Update],
            Does::Verb(Verb::Delete) => &[Verb::Delete],
            Does::Upsert => &[Verb::Insert, Verb::Update],
        }
    }
}

/// What is used.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum What {
    /// A table or a view, and what is done to it, where the call says.
    Table(Name, Option<Does>),
    /// A database function.
    Function(Name),
    Edge(String),
    Bucket(String),
}

/// One place that uses one thing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Use {
    pub what: What,
    pub path: String,
    pub line: u32,
}

/// What a project's code is searched for, to find the files worth reading:
/// each as the app's search takes a regular expression.
pub const SIGNS: [&str; 5] = [
    r#"\.(from|from_|table|rpc|invoke|schema)\s*(<[^()]*>)?\(\s*(["'`]|$)"#,
    r"(?i)postgres_?change",
    r"functions/v1/",
    r"(?i)service_?(role|key)|supabase_secret_key",
    r"sb_secret_[A-Za-z0-9]|eyJ[A-Za-z0-9_-]{10,}\.eyJ",
];

/// Whether `path` is code that may use a client library.
pub fn is_code(path: &str) -> bool {
    const CODE: [&str; 13] = [
        "ts", "tsx", "js", "jsx", "mjs", "cjs", "mts", "vue", "svelte", "astro", "py", "dart",
        "swift",
    ];
    let end = path.rsplit('.').next().unwrap_or_default();
    (CODE.contains(&end) || end == "kt") && !path.ends_with(".d.ts") && !path.ends_with(".min.js")
}

/// The uses in the file `path`. `known` says whether a table is the
/// project's own: a call that names one is a use of it even where nothing
/// else in the file speaks of Supabase.
pub fn uses(path: &str, text: &str, known: &dyn Fn(&Name) -> bool) -> Vec<Use> {
    let says = text.to_ascii_lowercase().contains("supabase");
    let lines = Lines::of(text);
    let mut out = Vec::new();
    let mut add = |what: What, at: usize| {
        out.push(Use {
            what,
            path: path.to_string(),
            line: lines.at(at),
        });
    };
    let python = path.ends_with(".py");
    let comments = comments(path, text);
    let in_comment = |at: usize| {
        let before = comments.partition_point(|c| c.start <= at);
        before > 0 && comments[before - 1].contains(&at)
    };
    for (dot, _) in text.match_indices('.') {
        let Some((method, open)) = method(text, dot) else {
            continue;
        };
        if !["from", "from_", "table", "rpc", "invoke"].contains(&method) {
            continue;
        }
        let Some((name, after)) = argument(text, open) else {
            continue;
        };
        if name.is_empty() || in_comment(dot) {
            continue;
        }
        let of = receiver(text, dot);
        match method {
            "from" | "from_" | "table" if of == "storage" || of == "storage()" => {
                add(What::Bucket(name), dot)
            }
            "from" | "from_" | "table" => {
                if method == "table" && !python {
                    continue;
                }
                const OTHERS: [&str; 10] = [
                    "Array",
                    "Buffer",
                    "Uint8Array",
                    "Set",
                    "Map",
                    "Object",
                    "String",
                    "Readable",
                    "Observable",
                    "Iterator",
                ];
                // A table's name is one word, and no date.
                let word = !name.starts_with(|c: char| c.is_ascii_digit())
                    && name
                        .chars()
                        .all(|c| c.is_alphanumeric() || c == '_' || c == '-');
                if OTHERS.contains(&of.as_str()) || !word {
                    continue;
                }
                let schema = schema_before(text, dot).unwrap_or("public".into());
                let table = Name { schema, name };
                // A class makes something of what it is given
                // (`Duration.from("P1D")`), unless it is the client's own.
                let class = of.starts_with(|c: char| c.is_uppercase())
                    && of.contains(|c: char| c.is_lowercase())
                    && !of.to_lowercase().contains("supabase");
                if (!says || class) && !known(&table) {
                    continue;
                }
                let chain = chain(text, after);
                let does = chain.iter().find_map(|(call, _)| does(call));
                add(What::Table(table.clone(), does), dot);
                // What a read brings of other tables: `*, teams(name)`.
                let first = chain.first().filter(|(call, _)| *call == "select");
                let columns = first.and_then(|(_, open)| argument(text, *open));
                for name in columns.iter().flat_map(|(columns, _)| embedded(columns)) {
                    let other = Name {
                        schema: table.schema.clone(),
                        name,
                    };
                    if other != table && known(&other) {
                        add(What::Table(other, Some(Does::Verb(Verb::Read))), dot);
                    }
                }
            }
            "rpc" if says => {
                let schema = schema_before(text, dot).unwrap_or("public".into());
                add(What::Function(Name { schema, name }), dot)
            }
            "invoke" if of == "functions" || of == "functions()" => {
                let name = name.split(['/', '?']).next().unwrap_or_default();
                add(What::Edge(name.to_string()), dot)
            }
            _ => {}
        }
    }
    edge_addresses(text, &mut |name, at| {
        if !in_comment(at) {
            add(What::Edge(name), at);
        }
    });
    for (at, told) in listeners(text) {
        let Some(name) = named(told, "table") else {
            continue;
        };
        let schema = named(told, "schema").unwrap_or("public".into());
        let table = Name { schema, name };
        if !in_comment(at) && (says || known(&table)) {
            add(What::Table(table, Some(Does::Listen)), at);
        }
    }
    out.sort_by(|a, b| (a.line, &a.what).cmp(&(b.line, &b.what)));
    out.dedup();
    out
}

/// Where the lines of a text begin: the line of a place in it is looked up,
/// not counted from the top each time.
pub struct Lines(Vec<usize>);

impl Lines {
    pub fn of(text: &str) -> Lines {
        Lines(text.match_indices('\n').map(|(i, _)| i).collect())
    }

    /// The line `at` is on, from 1.
    pub fn at(&self, at: usize) -> u32 {
        self.0.partition_point(|end| *end < at) as u32 + 1
    }
}

/// Each place `text` asks to be told of a table's changes, and what it says
/// of which: `.on('postgres_changes', { table: 'messages' }, …)`,
/// `onPostgresChanges(table: 'messages', …)`,
/// `postgresChangeFlow<Insert>(schema = "public") { table = "messages" }`.
fn listeners(text: &str) -> Vec<(usize, &str)> {
    const CALLS: [&str; 4] = [
        "onPostgresChanges",
        "on_postgres_changes",
        "postgresChangeFlow",
        "postgresChange",
    ];
    let mut out = Vec::new();
    // In the client's own words for it too: `.on(X.POSTGRES_CHANGES, {…})`,
    // `.on(X.postgresChanges, ChannelFilter(…), …)`.
    const EVENTS: [&str; 3] = ["postgres_changes", "POSTGRES_CHANGES", "postgresChanges"];
    let part = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut found: Vec<usize> = text.match_indices("ostgres").map(|(at, _)| at).collect();
    found.extend(text.match_indices("OSTGRES").map(|(at, _)| at));
    found.sort_unstable();
    for at in found {
        let start = text[..at].trim_end_matches(part).len();
        let end = text.len() - text[start..].trim_start_matches(part).len();
        let open = if EVENTS.contains(&&text[start..end]) {
            // Past its closing quote and a comma, to what it is told of.
            let rest = text[end..].trim_start_matches(['"', '\'', '`', ',', ' ', '\n', '\r', '\t']);
            text.len() - rest.strip_prefix("ChannelFilter").unwrap_or(rest).len()
        } else if CALLS.contains(&&text[start..end]) {
            match text[end..].starts_with('<') {
                true => text[end..].find('(').map_or(text.len(), |i| end + i),
                false => end,
            }
        } else {
            continue;
        };
        if !text[open..].starts_with(['(', '{']) {
            continue;
        }
        let mut close = call_end(text, open);
        // A block after a call is its last argument, in Kotlin.
        let next = skip(text, close);
        if text[next..].starts_with('{') && text[open..].starts_with('(') {
            close = call_end(text, next);
        }
        out.push((start, text.get(open..close).unwrap_or_default()));
    }
    out
}

/// What `told` gives for `key`, where it is a string: `table: 'messages'`,
/// `table="messages"`.
fn named(told: &str, key: &str) -> Option<String> {
    let mut found = told.match_indices(key).filter_map(|(i, _)| {
        let part = |c: char| c.is_alphanumeric() || c == '_';
        if told[..i].ends_with(part) {
            return None;
        }
        let rest = told[i + key.len()..]
            .trim_start_matches(['"', '\''])
            .trim_start();
        let rest = rest.strip_prefix([':', '='])?.trim_start();
        quoted(rest, 0).map(|(name, _)| name)
    });
    found.next().filter(|name| !name.is_empty())
}

/// Each edge function `text` calls by its address
/// (`…/functions/v1/send-mail`), in code or in SQL.
pub fn edge_addresses(text: &str, found: &mut dyn FnMut(String, usize)) {
    const ADDRESS: &str = "functions/v1/";
    for (at, _) in text.match_indices(ADDRESS) {
        let name: String = text[at + ADDRESS.len()..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if !name.is_empty() {
            found(name, at);
        }
    }
}

fn does(call: &str) -> Option<Does> {
    Some(match call {
        "select" => Does::Verb(Verb::Read),
        "insert" => Does::Verb(Verb::Insert),
        "update" => Does::Verb(Verb::Update),
        "delete" => Does::Verb(Verb::Delete),
        "upsert" => Does::Upsert,
        "stream" | "on" => Does::Listen,
        _ => return None,
    })
}

/// The method called at the dot `dot`, and where its `(` is:
/// `.from<Row>(`.
fn method(text: &str, dot: usize) -> Option<(&str, usize)> {
    let rest = &text[dot + 1..];
    let len = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))?;
    let (name, mut at) = (&rest[..len], dot + 1 + len);
    if text[at..].starts_with('<') {
        // What a type has: nothing that ends a statement. A longer one is
        // no type, but two things compared.
        const LONGEST: usize = 300;
        let ends = |(i, c): (usize, char)| match c {
            '>' => text[at + i + 1..].starts_with('(').then_some(Some(i)),
            ';' | '\n' | '(' | ')' => Some(None),
            _ => None,
        };
        let end = text[at..].char_indices().take(LONGEST).find_map(ends)??;
        at += end + 1;
    }
    (len > 0 && text[at..].starts_with('(')).then_some((name, at))
}

/// The string that is the first argument of the call whose `(` is at
/// `open`, and the place after the call.
fn argument(text: &str, open: usize) -> Option<(String, usize)> {
    let (name, end) = quoted(text, skip(text, open + 1))?;
    let next = text[skip(text, end)..].chars().next()?;
    [',', ')']
        .contains(&next)
        .then(|| (name, call_end(text, open)))
}

/// The string literal at `at`, and where it ends; none for one that is
/// put together as it runs.
fn quoted(text: &str, at: usize) -> Option<(String, usize)> {
    let quote = text[at..].chars().next().filter(|c| "\"'`".contains(*c))?;
    let len = text[at + 1..].find(quote)?;
    let inner = &text[at + 1..at + 1 + len];
    (!inner.contains("${")).then(|| (inner.to_string(), at + len + 2))
}

/// `at`, past spaces and comments.
fn skip(text: &str, at: usize) -> usize {
    let mut at = at;
    loop {
        let rest = &text[at..];
        let next = rest.trim_start();
        at += rest.len() - next.len();
        let ended = if next.starts_with("//") {
            next.find('\n')
        } else if next.starts_with("/*") {
            next.find("*/").map(|i| i + 2)
        } else {
            return at;
        };
        match ended {
            Some(len) => at += len,
            None => return text.len(),
        }
    }
}

/// The place after the call whose `(` is at `open`, its strings and
/// comments stepped over.
fn call_end(text: &str, open: usize) -> usize {
    let b = text.as_bytes();
    let (mut depth, mut i) = (0usize, open);
    while i < b.len() {
        match b[i] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return i + 1;
                }
            }
            b'"' | b'\'' | b'`' => {
                i = string_end(b, i);
                continue;
            }
            b'/' if b[i..].starts_with(b"//") && i > 0 && b[i - 1] != b':' => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    b.len()
}

/// The calls that follow at `at`, one on what the other gives
/// (`.insert(…).select()`): each with the place of its `(`.
fn chain(text: &str, at: usize) -> Vec<(&str, usize)> {
    let (mut out, mut at) = (Vec::new(), at);
    loop {
        at = skip(text, at);
        // `\` at a line's end goes on, in Python.
        while text[at..].starts_with('\\') {
            at = skip(text, at + 1);
        }
        let rest = &text[at..];
        let dot = at + rest.starts_with(['?', '!']) as usize;
        if !text[dot..].starts_with('.') {
            return out;
        }
        let Some((name, open)) = method(text, dot) else {
            return out;
        };
        out.push((name, open));
        at = call_end(text, open).min(text.len());
        if !text.is_char_boundary(at) || at <= open {
            return out;
        }
    }
}

/// What the method at `dot` is called on: the last name before it, `x()`
/// for what a call gives.
fn receiver(text: &str, dot: usize) -> String {
    let before = text[..dot].trim_end().trim_end_matches(['?', '!']);
    let (before, called) = match before.strip_suffix("()") {
        Some(before) => (before, "()"),
        None => (before, ""),
    };
    let start = before
        .rfind(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .map_or(0, |i| {
            i + before[i..].chars().next().map_or(1, char::len_utf8)
        });
    format!("{}{called}", &before[start..])
}

/// The schema a call picks before it: `.schema("private").from(…)`.
fn schema_before(text: &str, dot: usize) -> Option<String> {
    let before = text[..dot].trim_end().strip_suffix(')')?;
    let open = before.rfind('(')?;
    let name = before[open + 1..].trim();
    let called = before[..open].ends_with(".schema");
    let plain = name.len() > 2 && name.starts_with(['"', '\'', '`']);
    (called && plain).then(|| name[1..name.len() - 1].to_string())
}

/// The tables a `select` names beside its own: `*, author:profiles!fk(name)`
/// names `profiles`.
fn embedded(columns: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (open, _) in columns.match_indices('(') {
        let before = columns[..open].trim_end();
        let start = before
            .rfind(|c: char| !(c.is_alphanumeric() || "_!-".contains(c)))
            .map_or(0, |i| i + 1);
        let name = before.get(start..).unwrap_or_default();
        let name = name.split('!').next().unwrap_or_default();
        if !name.is_empty() {
            out.push(name.to_string());
        }
    }
    out
}

/// Where the comments of the file `path` are, in order. A string that
/// stands by itself in Python, which says what a function does, is one.
fn comments(path: &str, text: &str) -> Vec<std::ops::Range<usize>> {
    let python = path.ends_with(".py");
    // Code in a page: its markup has comments of its own.
    let markup = [".vue", ".svelte", ".astro"]
        .iter()
        .any(|end| path.ends_with(end));
    let b = text.as_bytes();
    let line_end = |i: usize| text[i..].find('\n').map_or(b.len(), |n| i + n);
    let mut out = Vec::new();
    let (mut i, mut fresh) = (0, true);
    while i < b.len() {
        let rest = &b[i..];
        let began = fresh;
        fresh = b[i] == b'\n' || fresh && b[i].is_ascii_whitespace();
        let ended = |mark: &str| {
            text[i + mark.len()..]
                .find(mark)
                .map(|n| i + n + 2 * mark.len())
        };
        if python && b[i] == b'#' {
            out.push(i..line_end(i));
            i = line_end(i);
        } else if python && (rest.starts_with(b"\"\"\"") || rest.starts_with(b"\'\'\'")) {
            let end = ended(&text[i..i + 3]).unwrap_or(b.len());
            if began {
                out.push(i..end);
            }
            i = end;
        } else if !python && rest.starts_with(b"//") && (i == 0 || b[i - 1] != b':') {
            out.push(i..line_end(i));
            i = line_end(i);
        } else if !python && rest.starts_with(b"/*") {
            match text[i + 2..].find("*/") {
                Some(n) => {
                    out.push(i..i + n + 4);
                    i += n + 4;
                }
                None => i += 2,
            }
        } else if markup && rest.starts_with(b"<!--") {
            match text[i..].find("-->") {
                Some(n) => {
                    out.push(i..i + n + 3);
                    i += n + 3;
                }
                None => i += 4,
            }
        } else if matches!(b[i], b'"' | b'\'') || b[i] == b'`' && !python {
            i = string_end(b, i);
        } else {
            i += 1;
        }
    }
    out
}

/// The place after the string whose quote is at `i`. A quote left open ends
/// with its line, but for a template's.
fn string_end(b: &[u8], i: usize) -> usize {
    let q = b[i];
    let mut i = i + 1;
    while i < b.len() && b[i] != q {
        if b[i] == b'\n' && q != b'`' {
            return i;
        }
        i += 1 + (b[i] == b'\\') as usize;
    }
    (i + 1).min(b.len())
}

/// Whether `text` names the key that steps past every policy.
pub fn has_key(text: &str) -> bool {
    const NAMES: [&str; 5] = [
        "service_role",
        "servicerole",
        "service_key",
        "servicekey",
        "supabase_secret_key",
    ];
    let text = text.to_ascii_lowercase();
    NAMES.iter().any(|w| text.contains(w))
}

/// Whether the file `path`, whose text is `text`, names that key, or may
/// have it by another name: what it does is not held to the policies.
pub fn is_admin(path: &str, text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    // `SUPABASE_KEY` is either key, and on a server most often that one.
    let server = path.ends_with(".py") && lower.contains("supabase_key");
    has_key(text) || lower.contains("admin") || server
}

/// Whether `text`, of the file `from`, imports the file `path`:
/// `from "@/lib/db"`, `from app.db import client`.
pub fn imports(from: &str, text: &str, path: &str) -> bool {
    let (stem, end) = path.rsplit_once('.').unwrap_or((path, ""));
    let stem = stem.strip_suffix("/index").unwrap_or(stem);
    let stem = stem.strip_suffix("/__init__").unwrap_or(stem);
    // It ends as it is said to, from the start of a name on.
    let is = |said: &str| {
        let before = stem.strip_suffix(said);
        !said.is_empty() && before.is_some_and(|b| b.is_empty() || b.ends_with('/'))
    };
    let lines = text.lines().map(str::trim);
    if end == "py" {
        return lines
            .filter_map(|l| {
                let of = l
                    .strip_prefix("from ")
                    .or_else(|| l.strip_prefix("import "))?;
                let (of, names) = match of.split_once(" import ") {
                    Some((of, names)) => (of.trim(), names),
                    None => ("", of),
                };
                // The client's own package, not a file of its name.
                let of = of.trim_start_matches('.').replace('.', "/");
                (of != "supabase").then_some((of, names))
            })
            .any(|(of, names)| {
                let mut names = names.split(['(', ')', ',']).filter_map(|n| {
                    let name = n.split_whitespace().next()?.replace('.', "/");
                    Some(match of.is_empty() {
                        true => name,
                        false => format!("{of}/{name}"),
                    })
                });
                is(&of) || names.any(|n| n != "supabase" && is(&n))
            });
    }
    const WORDS: [&str; 4] = ["from", "import", "require", "export"];
    let folder = from.rsplit_once('/').map_or("", |(folder, _)| folder);
    lines
        .filter(|l| WORDS.iter().any(|w| l.contains(w)))
        .flat_map(|l| l.split(['"', '\'', '`']).skip(1).step_by(2))
        .any(|said| {
            let said = match said.rsplit_once('.') {
                Some((said, "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "dart")) => said,
                _ => said,
            };
            let said = said.strip_suffix("/index").unwrap_or(said);
            let dart = end == "dart" && !said.contains(':');
            if said.starts_with('.') || dart {
                return stem == beside(folder, said);
            }
            // By a short name for a folder of the project (`@/lib/db`,
            // `$lib/db`, `package:app/db`), or a package of it (`@app/db`).
            match said.split_once('/') {
                Some(("@supabase", _)) | None => false,
                Some((short, rest)) if short.starts_with(['@', '~', '#']) => is(rest),
                Some((short, rest)) if short.starts_with("package:") => is(rest),
                Some(_) => is(said.trim_start_matches('$')),
            }
        })
}

/// The path `said` is from `folder`: `../lib/db`.
fn beside(folder: &str, said: &str) -> String {
    let mut parts: Vec<&str> = folder.split('/').filter(|p| !p.is_empty()).collect();
    for part in said.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    parts.join("/")
}
