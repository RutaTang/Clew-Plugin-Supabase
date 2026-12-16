//! What `supabase/config.toml` says that matters here: the schemas the API
//! serves, the edge functions and the storage buckets.

use std::collections::BTreeMap;

use crate::schema::Place;

/// An edge function's own section.
#[derive(Debug, Clone, Default)]
pub struct Function {
    /// Whether Supabase turns away a request without a valid token before
    /// the function runs. It does unless this says not to.
    pub verify: Option<bool>,
    pub entry: Option<String>,
    pub at: Place,
}

#[derive(Debug, Clone, Default)]
pub struct Config {
    /// The schemas the API serves, where the file says.
    pub schemas: Option<Vec<String>>,
    pub functions: BTreeMap<String, Function>,
    /// Each bucket, whether it is public, and where it says so.
    pub buckets: BTreeMap<String, (bool, Place)>,
}

impl Config {
    /// Read the file `path`, whose text is `toml`: its sections and the
    /// plain values in them, which is all it holds.
    pub fn read(path: &str, toml: &str) -> Config {
        let mut config = Config::default();
        let mut section: Vec<String> = Vec::new();
        let mut lines = toml.trim_start_matches(crate::lex::BOM).lines().enumerate();
        while let Some((n, line)) = lines.next() {
            let line = uncommented(line).trim();
            let at = Place {
                path: path.to_string(),
                line: n as u32 + 1,
            };
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                section = keys(name);
                let names: Vec<&str> = section.iter().map(String::as_str).collect();
                match names[..] {
                    ["functions", name] => {
                        config.functions.entry(name.into()).or_default().at = at;
                    }
                    ["storage", "buckets", name] => {
                        config.buckets.insert(name.into(), (false, at));
                    }
                    _ => {}
                }
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let mut value = value.trim().to_string();
            // A list may go on over the lines after it.
            while value.starts_with('[') && !value.contains(']') {
                let Some((_, more)) = lines.next() else { break };
                value.push_str(uncommented(more).trim());
            }
            let on = match value.as_str() {
                "true" => Some(true),
                "false" => Some(false),
                _ => None,
            };
            let names: Vec<&str> = section.iter().map(String::as_str).collect();
            match (&names[..], key.trim()) {
                (["api"], "schemas") => config.schemas = Some(strings(&value)),
                (["functions", name], "verify_jwt") => {
                    let function = config.functions.entry(name.to_string()).or_default();
                    function.verify = on;
                    function.at = at;
                }
                (["functions", name], "entrypoint") => {
                    let function = config.functions.entry(name.to_string()).or_default();
                    function.entry = strings(&value).pop();
                }
                (["storage", "buckets", name], "public") => {
                    config
                        .buckets
                        .insert(name.to_string(), (on == Some(true), at));
                }
                _ => {}
            }
        }
        config
    }
}

/// `line` up to its comment, if it has one.
fn uncommented(line: &str) -> &str {
    let mut quote = None;
    for (i, c) in line.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '#' => return &line[..i],
            None => {}
        }
    }
    line
}

/// The names of a section: `functions."send-mail"` is two.
fn keys(name: &str) -> Vec<String> {
    let (mut out, mut word, mut quote) = (Vec::new(), String::new(), false);
    for c in name.chars() {
        match c {
            '"' | '\'' => quote = !quote,
            '.' if !quote => out.push(std::mem::take(&mut word)),
            c if c.is_whitespace() && !quote => {}
            c => word.push(c),
        }
    }
    out.push(word);
    out
}

/// The strings in a value: one, or a list's.
fn strings(value: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = value;
    while let Some(i) = rest.find(['"', '\'']) {
        let quote = rest.as_bytes()[i] as char;
        let Some(len) = rest[i + 1..].find(quote) else {
            break;
        };
        out.push(rest[i + 1..i + 1 + len].to_string());
        rest = &rest[i + len + 2..];
    }
    out
}
