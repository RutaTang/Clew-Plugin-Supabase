//! What Supabase says of a project it hosts as it runs: which questions are
//! asked of its Management API, and what the answers say. Nothing here sends or
//! shows anything, so that all of it is tested without a network.
//!
//! Every question reads and changes nothing; the paths are the ones that
//! `plugin.toml` lists. Times are seconds since 1970, in UTC.

use std::collections::BTreeMap;

use crate::json::Json;
use crate::schema::Name;

pub const HOUR: u64 = 3600;
/// How many hours back is looked: what one question about the logs may
/// span, and all that a free project keeps.
pub const HOURS: usize = 24;

/// The `[[connection]]`s of `plugin.toml`: Supabase's own service, and a
/// server the user runs.
pub const SUPABASE: &str = "supabase";
pub const OWN: &str = "own";

/// A question: a GET of `path`, or a POST of `body`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    pub to: &'static str,
    pub path: String,
    pub query: Vec<(&'static str, String)>,
    pub body: Option<String>,
}

/// What can be asked of a project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// Whether each service is up.
    Health,
    /// How many requests each service took, over the hours.
    Usage,
    /// How many requests failed, and calls the edge functions took.
    Hours,
    /// The API's requests that failed, and the edge functions'.
    Requests,
    Calls,
    /// What the edge functions wrote as they failed, and their names.
    Written,
    Functions,
    /// The database's errors.
    Database,
    /// What Supabase itself advises.
    Security,
    Performance,
}

impl Part {
    /// What the token must be let read for it, as Supabase's own page for
    /// tokens names it.
    pub fn permission(self) -> &'static str {
        match self {
            Part::Health => "Project Settings",
            Part::Usage => "Usage Analytics",
            Part::Functions => "Edge Functions",
            Part::Security | Part::Performance => "Advisors",
            Part::Hours | Part::Requests | Part::Calls | Part::Written | Part::Database => "Logs",
        }
    }

    /// The question, of the project `reference` at the time `now`.
    pub fn ask(self, reference: &str, now: u64) -> Ask {
        let of = |rest: &str| format!("/v1/projects/{reference}/{rest}");
        let get = |rest: &str, query: &[(&'static str, &str)]| Ask {
            to: SUPABASE,
            path: of(rest),
            query: query.iter().map(|(k, v)| (*k, v.to_string())).collect(),
            body: None,
        };
        match self {
            Part::Health => get(
                "health",
                &[
                    ("services", "db,rest,auth,storage,realtime,pooler"),
                    ("timeout_ms", "5000"),
                ],
            ),
            Part::Usage => get(
                "analytics/endpoints/usage.api-counts",
                &[("interval", "1day")],
            ),
            Part::Functions => get("functions", &[]),
            Part::Security => get("advisors/security", &[]),
            Part::Performance => get("advisors/performance", &[]),
            Part::Hours | Part::Requests | Part::Calls | Part::Written | Part::Database => {
                let (start, end) = window(now);
                get(
                    "analytics/endpoints/logs",
                    &[
                        ("sql", &self.sql()),
                        ("iso_timestamp_start", &iso(start)),
                        ("iso_timestamp_end", &iso(end)),
                    ],
                )
            }
        }
    }

    /// The question to the logs, in the SQL they are asked in
    /// (ClickHouse's).
    fn sql(self) -> String {
        const STATUS: &str = "toInt32OrZero(log_attributes['response.status_code'])";
        const FAILED: &str =
            "log_attributes['parsed.error_severity'] in ('ERROR', 'FATAL', 'PANIC')";
        const LAST: &str = "toUnixTimestamp(max(timestamp)) as last";
        match self {
            Part::Hours => format!(
                "select toUnixTimestamp(toStartOfHour(timestamp)) as hour, source, \
                 multiIf(source = 'postgres_logs' or {STATUS} >= 500, 'failed', \
                 {STATUS} >= 400, 'refused', 'answered') as kind, count() as times \
                 from logs where source = 'function_edge_logs' \
                 or (source = 'edge_logs' and {STATUS} >= 400) \
                 or (source = 'postgres_logs' and {FAILED}) \
                 group by hour, source, kind limit 1000"
            ),
            Part::Requests => format!(
                "select log_attributes['request.method'] as method, \
                 log_attributes['request.path'] as path, {STATUS} as status, \
                 count() as times, {LAST} from logs \
                 where source = 'edge_logs' and {STATUS} >= 400 \
                 group by method, path, status order by times desc limit 500"
            ),
            Part::Calls => format!(
                "select log_attributes['request.method'] as method, \
                 log_attributes['request.pathname'] as path, {STATUS} as status, \
                 count() as times, {LAST} from logs \
                 where source = 'function_edge_logs' and {STATUS} >= 400 \
                 group by method, path, status order by times desc limit 200"
            ),
            Part::Written => format!(
                "select log_attributes['function_id'] as id, event_message as message, \
                 count() as times, {LAST} from logs \
                 where source = 'function_logs' and log_attributes['level'] = 'error' \
                 group by id, message order by times desc limit 100"
            ),
            _ => format!(
                "select event_message as message, count() as times, {LAST} from logs \
                 where source = 'postgres_logs' and {FAILED} \
                 group by message order by times desc limit 100"
            ),
        }
    }
}

/// Why a part is not known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unread {
    /// The token is no longer taken.
    NotTaken,
    /// The token may not read it.
    NotAllowed,
    Failed(String),
    /// What was to answer is down, or not there.
    Down(String),
}

pub type Read<T> = Result<T, Unread>;

/// What an answer of `status` says, or why it says nothing.
pub fn answer(status: u16, body: &str) -> Read<Json> {
    let json = Json::read(body);
    match status {
        200..=299 => {
            let json = json.ok_or_else(|| Unread::Failed("its answer could not be read".into()))?;
            // The logs answer with what is wrong with the question.
            let error = json.get("error");
            match error.text().or(error.get("message").text()) {
                Some(why) if !why.is_empty() => Err(Unread::Failed(cut(why, 200))),
                _ => Ok(json),
            }
        }
        401 => Err(Unread::NotTaken),
        403 => Err(Unread::NotAllowed),
        429 => Err(Unread::Failed(
            "too many requests, try again in a minute".into(),
        )),
        status => {
            let json = json.unwrap_or(Json::Null);
            let said = [json.said("message"), json.said("error")];
            let why = match said.into_iter().find(|why| !why.is_empty()) {
                None => format!("it answered {status}"),
                Some(why) => cut(why, 200),
            };
            Err(match status {
                500.. => Unread::Down(why),
                _ => Unread::Failed(why),
            })
        }
    }
}

/// A project the token reaches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hosted {
    pub reference: String,
    pub name: String,
    pub region: String,
    /// The database's version.
    pub version: String,
    /// It is not running: paused, or on its way up or down.
    pub status: String,
}

pub fn hosted(json: &Json) -> Vec<Hosted> {
    let one = |p: &Json| Hosted {
        reference: p.said("ref").to_string(),
        name: p.said("name").to_string(),
        region: p.said("region").to_string(),
        version: p.get("database").said("version").to_string(),
        status: p.said("status").to_string(),
    };
    let all = json.list().iter().map(one);
    all.filter(|p| is_reference(&p.reference)).collect()
}

/// Whether `text` is a project's reference: what a path may hold of it.
pub fn is_reference(text: &str) -> bool {
    text.len() == 20 && text.bytes().all(|b| b.is_ascii_lowercase())
}

/// The references of the projects that `text` connects to:
/// `https://abcdefghijklmnopqrst.supabase.co`.
pub fn references(text: &str) -> Vec<String> {
    let hosts = [".supabase.co", ".supabase.in"];
    let ends = hosts.iter().flat_map(|host| text.match_indices(host));
    let named = ends.filter_map(|(end, _)| {
        let before = &text[..end];
        // `db.<reference>.supabase.co` too.
        let start = before.rfind(|c: char| !c.is_ascii_lowercase());
        let name = &before[start.map_or(0, |at| at + 1)..];
        is_reference(name).then(|| name.to_string())
    });
    named.collect()
}

/// How a service is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Up,
    Starting,
    /// What it says is wrong.
    Down(String),
}

/// The services, in the order they are asked for, by name.
pub fn health(json: &Json) -> Vec<(&'static str, State)> {
    const NAMES: [(&str, &str); 6] = [
        ("db", "Database"),
        ("rest", "API"),
        ("auth", "Sign-In"),
        ("storage", "Storage"),
        ("realtime", "Realtime"),
        ("pooler", "Pooler"),
    ];
    let of = |name: &str| json.list().iter().find(|s| s.said("name") == name);
    let states = NAMES.iter().filter_map(|(id, name)| {
        let service = of(id)?;
        let state = match service.said("status") {
            "ACTIVE_HEALTHY" => State::Up,
            "COMING_UP" => State::Starting,
            _ => State::Down(cut(service.said("error"), 120)),
        };
        Some((*name, state))
    });
    states.collect()
}

/// A number for each of the last hours, the one under way last.
pub type Hourly = [u64; HOURS];

/// The place of `time` among the hours up to `now`.
fn hour_of(time: u64, now: u64) -> Option<usize> {
    let back = (now / HOUR).checked_sub(time / HOUR)? as usize;
    (HOURS - 1).checked_sub(back)
}

/// The requests each service took, over the hours.
pub fn usage(json: &Json, now: u64) -> Vec<(&'static str, Hourly)> {
    const COUNTS: [(&str, &str); 4] = [
        ("total_rest_requests", "API"),
        ("total_auth_requests", "Sign-In"),
        ("total_storage_requests", "Storage"),
        ("total_realtime_requests", "Realtime"),
    ];
    let count = |key: &str| {
        let mut hours = [0; HOURS];
        for row in json.get("result").list() {
            let at = read_iso(row.said("timestamp")).and_then(|t| hour_of(t, now));
            if let (Some(at), Some(n)) = (at, row.get(key).count()) {
                hours[at] += n;
            }
        }
        hours
    };
    COUNTS.map(|(key, name)| (name, count(key))).to_vec()
}

/// What went wrong over the hours, and the calls the edge functions took.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hours {
    pub failed: Hourly,
    pub refused: Hourly,
    pub calls: Hourly,
}

pub fn hours(json: &Json, now: u64) -> Hours {
    let mut out = Hours::default();
    for row in json.get("result").list() {
        let at = row.get("hour").count().and_then(|t| hour_of(t, now));
        let (Some(at), Some(n)) = (at, row.get("times").count()) else {
            continue;
        };
        if row.said("source") == "function_edge_logs" {
            out.calls[at] += n;
        }
        match row.said("kind") {
            "failed" => out.failed[at] += n,
            "refused" => out.refused[at] += n,
            _ => {}
        }
    }
    out
}

/// What a failure is of.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Of {
    Table(Name),
    Function(Name),
    Edge(String),
    Bucket(String),
    SignIn,
    Storage,
    Realtime,
    Database,
    Api,
}

/// Something that failed, as often as it did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub of: Of,
    pub title: String,
    /// What is said of it but how often and when.
    pub detail: String,
    /// It failed there, rather than being refused to whoever asked.
    pub grave: bool,
    pub times: u64,
    pub last: u64,
}

/// What a request to `path` was for, and how that is said.
fn asked(path: &str) -> (Of, String) {
    let path = path.split('?').next().unwrap_or_default();
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    let named = |name: &str| Name::of_label(name);
    match parts.as_slice() {
        ["rest", _, "rpc", name, ..] => (Of::Function(named(name)), name.to_string()),
        ["rest", _, name, ..] => (Of::Table(named(name)), name.to_string()),
        ["auth", _, rest @ ..] => {
            let what = rest.first().copied().unwrap_or("auth");
            (Of::SignIn, format!("auth/{what}"))
        }
        ["storage", _, "object", rest @ ..] => {
            // What is done to the file, where the address says it, then the
            // bucket.
            const HOW: [&str; 8] = [
                "public",
                "sign",
                "authenticated",
                "info",
                "list",
                "list-v2",
                "upload",
                "move",
            ];
            let bucket = rest.iter().find(|part| !HOW.contains(part));
            match bucket {
                Some(bucket) => (Of::Bucket(bucket.to_string()), bucket.to_string()),
                None => (Of::Storage, "storage".into()),
            }
        }
        ["storage", ..] => (Of::Storage, "storage".into()),
        ["realtime", ..] => (Of::Realtime, "realtime".into()),
        ["functions", _, name, ..] => (Of::Edge(name.to_string()), name.to_string()),
        ["graphql", ..] => (Of::Api, "graphql".into()),
        _ => (Of::Api, cut(path, 60)),
    }
}

/// The requests that failed. Those that differ in no more than the row or
/// the file they were for are one.
pub fn requests(json: &Json) -> Vec<Failure> {
    let mut all: BTreeMap<(Of, String, u64), (u64, u64)> = BTreeMap::new();
    for row in json.get("result").list() {
        let (of, name) = asked(row.said("path"));
        let title = format!("{} {name}", row.said("method"));
        let status = row.get("status").count().unwrap_or_default();
        let (times, last) = all.entry((of, title, status)).or_default();
        *times += row.get("times").count().unwrap_or_default();
        *last = (*last).max(row.get("last").count().unwrap_or_default());
    }
    let one = |((of, title, status), (times, last))| Failure {
        of,
        title,
        detail: format!("{status} {}", reason(status))
            .trim_end()
            .to_string(),
        grave: status >= 500,
        times,
        last,
    };
    in_order(all.into_iter().map(one).collect())
}

/// The edge functions that failed, each a call of it by its name.
pub fn calls(json: &Json) -> Vec<Failure> {
    let mut all = requests(json);
    for failure in &mut all {
        // Their own log names a function by the path alone: `/send-digest`.
        if let Of::Api = failure.of {
            let (method, path) = failure.title.split_once(' ').unwrap_or_default();
            let mut parts = path.split('/').filter(|p| !p.is_empty());
            if let Some(name) = parts.next() {
                failure.of = Of::Edge(name.to_string());
                failure.title = format!("{method} {name}");
            }
        }
    }
    all
}

/// The names of the edge functions, by their ids.
pub fn functions(json: &Json) -> BTreeMap<String, String> {
    let all = json.list().iter();
    all.map(|f| (f.said("id").to_string(), f.said("slug").to_string()))
        .collect()
}

/// What the edge functions wrote as they failed.
pub fn written(json: &Json, names: &BTreeMap<String, String>) -> Vec<Failure> {
    let rows = json.get("result").list().iter();
    let one = |row: &Json| {
        let name = names.get(row.said("id")).cloned().unwrap_or_default();
        Failure {
            of: match name.as_str() {
                "" => Of::Api,
                name => Of::Edge(name.to_string()),
            },
            detail: name,
            ..failure(row)
        }
    };
    together(rows.map(one).collect())
}

/// The database's errors.
pub fn database(json: &Json) -> Vec<Failure> {
    together(json.get("result").list().iter().map(failure).collect())
}

/// A row of a log's messages.
fn failure(row: &Json) -> Failure {
    let message = row.said("message").trim();
    let first = message.lines().next().unwrap_or_default();
    Failure {
        of: Of::Database,
        title: cut(first, 160),
        detail: String::new(),
        grave: true,
        times: row.get("times").count().unwrap_or_default(),
        last: row.get("last").count().unwrap_or_default(),
    }
}

/// `all`, those that say the same as one.
fn together(all: Vec<Failure>) -> Vec<Failure> {
    let mut out: Vec<Failure> = Vec::new();
    for one in all.into_iter().filter(|f| !f.title.is_empty()) {
        let same = |f: &&mut Failure| f.title == one.title && f.detail == one.detail;
        match out.iter_mut().find(same) {
            Some(there) => {
                there.times += one.times;
                there.last = there.last.max(one.last);
            }
            None => out.push(one),
        }
    }
    in_order(out)
}

/// The grave ones first, then those that failed the most.
pub fn in_order(mut all: Vec<Failure>) -> Vec<Failure> {
    all.sort_by_key(|f| {
        (
            !f.grave,
            std::cmp::Reverse(f.times),
            std::cmp::Reverse(f.last),
        )
    });
    all
}

/// How much a piece of advice matters, the most first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Weight {
    Error,
    Warning,
    Info,
}

/// A piece of Supabase's own advice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Advice {
    /// What it is about: one title for every thing it is said of.
    pub title: String,
    pub weight: Weight,
    /// The table, view or function it is said of, and whether it is a
    /// function.
    pub about: Option<(Name, bool)>,
    pub detail: String,
    /// The page that says what to do.
    pub fix: String,
}

/// The advice of both `lists`, the weightiest first, each title's together.
pub fn advice<'a>(lists: impl IntoIterator<Item = &'a Json>) -> Vec<Advice> {
    let lints = lists.into_iter().flat_map(|l| l.get("lints").list());
    let one = |lint: &Json| {
        let about = lint.get("metadata");
        let name = about.said("name");
        Advice {
            title: cut(lint.said("title"), 100),
            weight: match lint.said("level") {
                "ERROR" => Weight::Error,
                "WARN" => Weight::Warning,
                _ => Weight::Info,
            },
            about: (!name.is_empty() && !about.said("schema").is_empty()).then(|| {
                let name = Name {
                    schema: about.said("schema").into(),
                    name: name.into(),
                };
                (name, about.said("type") == "function")
            }),
            // Its names are in backticks, which a line does not draw.
            detail: cut(&lint.said("detail").replace(['`', '\\'], ""), 300),
            fix: match lint.said("remediation") {
                page if page.starts_with("https://supabase.com/") => page.to_string(),
                _ => String::new(),
            },
        }
    };
    let mut all: Vec<Advice> = lints.map(one).filter(|a| !a.title.is_empty()).collect();
    let mut many: BTreeMap<(Weight, String), usize> = BTreeMap::new();
    for a in &all {
        *many.entry((a.weight, a.title.clone())).or_default() += 1;
    }
    all.sort_by_cached_key(|a| {
        let key = (a.weight, a.title.clone());
        let count = std::cmp::Reverse(many[&key]);
        (key.0, count, key.1, a.about.clone())
    });
    all
}

// -- words and times ----------------------------------------------------------

/// What an HTTP status is called.
fn reason(status: u64) -> &'static str {
    match status {
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        406 => "Not Acceptable",
        408 => "Request Timeout",
        409 => "Conflict",
        413 => "Too Large",
        416 => "Range Not Satisfiable",
        422 => "Unprocessable",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "",
    }
}

/// `n` in three figures and a letter, for where there is no room for more.
pub fn short(n: u64) -> String {
    let (over, letter) = match n {
        0..=9_999 => return grouped(n),
        10_000..=999_499 => (1_000.0, "K"),
        999_500..=999_499_999 => (1_000_000.0, "M"),
        _ => (1_000_000_000.0, "B"),
    };
    let n = n as f64 / over;
    let said = if n < 99.95 {
        format!("{n:.1}")
    } else {
        format!("{n:.0}")
    };
    format!("{}{letter}", said.trim_end_matches(".0"))
}

/// `words` with a capital first, as what stands on a line of its own has.
pub fn capital(words: &str) -> String {
    let mut letters = words.chars();
    let first = letters.next().map(|c| c.to_uppercase().to_string());
    first.unwrap_or_default() + letters.as_str()
}

/// So many bytes, as a file's size is said: `4.2 MB`.
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} bytes");
    }
    let (mut n, mut unit) = (bytes as f64 / 1024.0, 0);
    while n >= 999.5 && unit + 1 < UNITS.len() {
        n /= 1024.0;
        unit += 1;
    }
    let said = if n < 99.95 {
        format!("{n:.1}")
    } else {
        format!("{n:.0}")
    };
    format!("{} {}", said.trim_end_matches(".0"), UNITS[unit])
}

/// `n` with its thousands apart.
pub fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let threes = digits.as_bytes().rchunks(3).rev();
    let threes: Vec<&str> = threes.filter_map(|t| std::str::from_utf8(t).ok()).collect();
    threes.join(",")
}

/// How long before `now` the time `then` is.
pub fn ago(now: u64, then: u64) -> String {
    match now.saturating_sub(then) {
        0..=59 => "just now".into(),
        s if s < HOUR => format!("{} min ago", s / 60),
        s => format!("{} h ago", s / HOUR),
    }
}

/// The first 24 hours back of what is kept, to the minute, as the logs take
/// it.
pub fn window(now: u64) -> (u64, u64) {
    let end = now / 60 * 60;
    (end - HOURS as u64 * HOUR, end)
}

/// `time` as `2026-12-16T09:30:00Z`.
pub fn iso(time: u64) -> String {
    let (days, rest) = (time / 86_400, time % 86_400);
    let (year, month, day) = date(days as i64);
    let (hour, minute, second) = (rest / 3600, rest / 60 % 60, rest % 60);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// The date `days` after 1970-01-01 (Howard Hinnant's `civil_from_days`).
fn date(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

/// The time `text` says: a date and a time of UTC, whatever it says after
/// its seconds, or with no seconds.
pub fn read_iso(text: &str) -> Option<u64> {
    let number = |from: usize, to: usize| text.get(from..to)?.parse::<i64>().ok();
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute) = (number(11, 13)?, number(14, 16)?);
    let second = number(17, 19).unwrap_or(0);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Hinnant's `days_from_civil`.
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days * 86_400 + hour * 3600 + minute * 60 + second).ok()
}

/// `words`, cut where they are longer than `longest`.
pub fn cut(words: &str, longest: usize) -> String {
    match words.char_indices().nth(longest) {
        Some((end, _)) => format!("{}…", words[..end].trim_end()),
        None => words.to_string(),
    }
}
