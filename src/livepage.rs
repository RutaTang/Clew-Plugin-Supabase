//! The pages of a project as it runs: its services, what fails, how much it
//! is used, what Supabase advises, and the rows of its tables. Where it
//! runs — on supabase.com, or on a server of the user's own — [`live`] and
//! [`own`] say what is asked and read the answers; Clew sends them, with a
//! token this plugin never sees.

use std::time::{SystemTime, UNIX_EPOCH};

use clew_plugin_sdk::net::{self, Request};
use clew_plugin_sdk::{
    Action, Cell, Chart, Item, Level, Outcome, Query, Row, Stat, Table, View, host, project as clew,
};

use crate::drift::{self, Difference, List, Side};
use crate::json::Json;
use crate::live::{
    self, Advice, Ask, Failure, Hosted, OWN, Of, Part, Read, SUPABASE, State, Unread, Weight,
};
use crate::own;
use crate::page::{self, open};
use crate::project::Project;
use crate::rows::{self, Held, Shape, Value};
use crate::schema::Name;

/// How many failures, and pieces of advice, the page has room for before
/// what follows them: the rest are on a page of their own.
const FIRST: usize = 5;

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| d.as_secs())
}

/// The answer to each of `asks`.
fn send(asks: Vec<Ask>) -> Vec<Read<Json>> {
    let requests = asks.into_iter().map(|ask| {
        let request = match ask.body {
            Some(body) => Request::post(ask.to, ask.path, body),
            None => Request::get(ask.to, ask.path),
        };
        let query = ask.query.into_iter();
        query.fold(request, |request, (name, value)| request.query(name, value))
    });
    let answers = net::send_all(requests.collect()).into_iter();
    let read = answers.map(|answer| match answer {
        Ok(answer) => live::answer(answer.status, &answer.body),
        Err(net::Failure::NotConnected) => Err(Unread::NotTaken),
        Err(net::Failure::NotAllowed(why)) => Err(Unread::Failed(why)),
        Err(net::Failure::Unreachable(why)) => Err(Unread::Down(why)),
    });
    read.collect()
}

/// The answers to `parts` of the project `reference`, by part, and why what
/// else was asked of its database was not answered.
struct Answers {
    parts: Vec<(Part, Read<Json>)>,
    database: Vec<Unread>,
}

/// What a token must be let read to ask the database anything.
const DATABASE: &str = "Database";

impl Answers {
    fn to(parts: &[Part], reference: &str, now: u64) -> Answers {
        Answers::with(parts, reference, now, Vec::new()).0
    }

    /// Them, and the answers to `more` sent along.
    fn with(
        parts: &[Part],
        reference: &str,
        now: u64,
        more: Vec<Ask>,
    ) -> (Answers, Vec<Read<Json>>) {
        let asks = parts.iter().map(|p| p.ask(reference, now)).chain(more);
        let mut answers = send(asks.collect());
        let more = answers.split_off(parts.len());
        let answers = Answers {
            parts: parts.iter().copied().zip(answers).collect(),
            database: Vec::new(),
        };
        (answers, more)
    }

    fn get(&self, part: Part) -> Option<&Json> {
        let answer = self.parts.iter().find(|(p, _)| *p == part);
        answer.and_then(|(_, read)| read.as_ref().ok())
    }

    /// What was not answered, by what the token is let read, and why.
    fn why(&self) -> impl Iterator<Item = (&'static str, &Unread)> {
        let parts = self.parts.iter();
        let parts = parts.filter_map(|(p, read)| Some((p.permission(), read.as_ref().err()?)));
        parts.chain(self.database.iter().map(|why| (DATABASE, why)))
    }

    fn not_taken(&self) -> bool {
        self.why().any(|(_, why)| *why == Unread::NotTaken)
    }

    /// `view` with what could not be read, and why.
    fn unread(&self, view: View, project: &Project) -> View {
        not_shown(view, project, SUPABASE, self.why())
    }

    /// Everything that failed: the API's, the edge functions' and the
    /// database's.
    fn failures(&self) -> [Vec<Failure>; 3] {
        let names = self.get(Part::Functions).map(live::functions);
        let names = names.unwrap_or_default();
        let mut edges = self.get(Part::Calls).map(live::calls).unwrap_or_default();
        let written = self.get(Part::Written);
        edges.extend(
            written
                .map(|w| live::written(w, &names))
                .unwrap_or_default(),
        );
        [
            self.get(Part::Requests)
                .map(live::requests)
                .unwrap_or_default(),
            live::in_order(edges),
            self.get(Part::Database)
                .map(live::database)
                .unwrap_or_default(),
        ]
    }

    fn advice(&self) -> Vec<Advice> {
        live::advice(
            [Part::Security, Part::Performance]
                .iter()
                .filter_map(|p| self.get(*p)),
        )
    }
}

/// `view` with what `to` did not answer, and why. What the token may not
/// read is named as where it is let, which a press of it opens.
fn not_shown<'a>(
    view: View,
    project: &Project,
    to: &str,
    why: impl Iterator<Item = (&'static str, &'a Unread)>,
) -> View {
    let mut items: Vec<Item> = Vec::new();
    let mut said: Vec<&Unread> = Vec::new();
    let mut named: Vec<&str> = Vec::new();
    for (name, why) in why {
        // One reason for all of them is said once, as is one name.
        let again = matches!(why, Unread::Failed(_) | Unread::Down(_)) && said.contains(&why);
        if again || named.contains(&name) {
            continue;
        }
        said.push(why);
        named.push(name);
        let item = Item::new(name).level(Level::Warning);
        items.push(match why {
            Unread::Failed(why) | Unread::Down(why) => {
                item.icon("warning").detail(live::capital(why))
            }
            _ => item
                .icon("lock")
                .detail(if to == OWN {
                    "The key has no access"
                } else {
                    "The token has no access"
                })
                .action(open("live-again", project, to)),
        });
    }
    match items.is_empty() {
        true => view,
        false => view.heading("Not Shown").items(items),
    }
}

/// What says where `project` runs, kept for this folder.
fn kept_as(project: &Project) -> String {
    format!("live:{}:{}", clew::info().name, project.base)
}

/// Where a project runs.
enum Home {
    /// On supabase.com, as this; and all the projects the token reaches.
    Hosted(String, Vec<Hosted>),
    /// On a server of the user's own, at this address.
    Own(String),
}

/// The hosted projects that the code of `project` connects to.
fn named(project: &Project) -> Vec<String> {
    let hits = clew::search(&Query::regex(r"[a-z]{20}\.supabase\.(co|in)\b")).unwrap_or_default();
    let here = |path: &str| project.base.is_empty() || path.starts_with(&project.base);
    let all = hits.iter().filter(|h| here(&h.path));
    let mut all: Vec<String> = all.flat_map(|h| live::references(&h.text)).collect();
    all.sort();
    all.dedup();
    all
}

/// Why a page says nothing of the live project.
enum Stop {
    /// There is no token: where it is given is shown, and the command that
    /// asked runs again once it is.
    NotConnected,
    /// The token of this connection will not do: why.
    Refused(&'static str, &'static str),
    /// It does not answer: why.
    Failed(&'static str, String),
    /// The user says which project it is.
    Which(View),
}

const NOT_TAKEN: &str = "Supabase no longer accepts the token";
const NO_PROJECT: &str = "The token reaches no project";
const KEY_NOT_TAKEN: &str = "The server does not accept the key";

impl Stop {
    /// What is shown of it, on the page `title` of `project`.
    fn shown(self, project: &Project, title: &str) -> Outcome {
        let wrong = |why: &str, level: Level, to: &str| {
            let why = Item::new(live::capital(why)).icon("warning").level(level);
            let mut items = vec![why];
            items.push(Item::new("Connect Again").icon("key").action(open(
                "live-again",
                project,
                to,
            )));
            items.push(Item::new("Another Project").icon("server").action(open(
                "live-projects",
                project,
                "",
            )));
            Outcome::Show(View::new(title).items(items))
        };
        match self {
            Stop::NotConnected => {
                net::connect(SUPABASE);
                Outcome::Nothing
            }
            Stop::Refused(to, why) => wrong(why, Level::Error, to),
            Stop::Failed(to, why) => wrong(&why, Level::Warning, to),
            Stop::Which(view) => Outcome::Show(view),
        }
    }
}

/// Where `project` runs, as far as what is connected says.
fn home(project: &Project) -> Result<Home, Stop> {
    let server = net::address(OWN);
    let hosted = net::connected(SUPABASE);
    if server.is_none() && !hosted {
        return Err(Stop::NotConnected);
    }
    let kept = host::load(&kept_as(project)).and_then(|b| String::from_utf8(b).ok());
    if let (Some(address), Some(OWN)) = (&server, kept.as_deref()) {
        return Ok(Home::Own(address.clone()));
    }
    let kept = kept.filter(|r| live::is_reference(r));
    if !hosted {
        // The one server there is, but for a project whose code says it is
        // on supabase.com: the user knows which is meant.
        let elsewhere = kept.is_some() || !named(project).is_empty();
        return match server {
            Some(address) if !elsewhere => Ok(Home::Own(address)),
            _ => Err(Stop::Which(pick(project, None))),
        };
    }
    let reached = match projects() {
        Err(Unread::NotTaken) => return Err(Stop::Refused(SUPABASE, NOT_TAKEN)),
        Err(Unread::Failed(why) | Unread::Down(why)) => return Err(Stop::Failed(SUPABASE, why)),
        Ok(reached) => reached,
        // What it may not list it may still read.
        Err(Unread::NotAllowed) => Vec::new(),
    };
    let there = |r: &String| reached.is_empty() || reached.iter().any(|p| p.reference == *r);
    if let Some(kept) = kept.filter(there) {
        return Ok(Home::Hosted(kept, reached));
    }
    // The one the code connects to; of several, the user knows which.
    let mut named = named(project);
    named.retain(there);
    match (named.as_slice(), reached.as_slice()) {
        ([one], _) => Ok(Home::Hosted(one.clone(), reached)),
        ([], [one]) if server.is_none() => Ok(Home::Hosted(one.reference.clone(), reached)),
        ([], []) if server.is_none() => Err(Stop::Refused(SUPABASE, NO_PROJECT)),
        _ => Err(Stop::Which(pick(project, Some(Ok(reached))))),
    }
}

/// The projects the token reaches on supabase.com.
fn projects() -> Read<Vec<Hosted>> {
    let all = Ask {
        to: SUPABASE,
        path: "/v1/projects".into(),
        query: Vec::new(),
        body: None,
    };
    let answer = send(vec![all]).pop();
    let answer = answer.unwrap_or_else(|| Err(Unread::Failed("it was not answered".into())));
    answer.map(|json| live::hosted(&json))
}

/// Where the token of `connection` is given is opened, for another in place
/// of the one that will not do: Clew then makes the page it was asked from
/// again.
pub fn again(connection: &str) -> Outcome {
    net::connect(if connection == OWN { OWN } else { SUPABASE });
    Outcome::Nothing
}

/// Where this project may run, for the user to say: what the token reaches
/// on supabase.com — `reached`, none where nothing is connected there — and
/// the server of their own.
fn pick(project: &Project, reached: Option<Read<Vec<Hosted>>>) -> View {
    const NOT: &str = "Not Connected";
    let item = |name: &str, icon: &str, detail: &str, is: &str| {
        let item = Item::new(name).icon(icon).detail(detail);
        item.action(open("live-use", project, is))
    };
    let mut items: Vec<Item> = match &reached {
        Some(Ok(all)) if !all.is_empty() => all
            .iter()
            .map(|p| item(&p.name, "database", &p.region, &p.reference))
            .collect(),
        None => vec![item("supabase.com", "globe", NOT, SUPABASE)],
        Some(answer) => {
            let why = match answer {
                Ok(_) => NO_PROJECT,
                Err(Unread::Failed(why) | Unread::Down(why)) => why,
                Err(_) => NOT_TAKEN,
            };
            let again = Item::new("supabase.com").icon("globe");
            let again = again.detail(live::capital(why));
            let again = again.level(Level::Warning);
            vec![again.action(open("live-again", project, SUPABASE))]
        }
    };
    items.push(match net::address(OWN) {
        Some(address) => item(own::name(&address), "server", "Self-Hosted", OWN),
        None => item("Your Own Server", "server", NOT, OWN),
    });
    View::new("Projects").items(items)
}

/// Where `project` runs is `this` from now on: a project of supabase.com,
/// or a connection, which is asked for where there is none.
pub fn choose(project: &Project, this: &str) -> Outcome {
    let keep = |this: &str| {
        // Not kept, it is asked for again: the page is shown all the same.
        let _ = host::save(&kept_as(project), this.as_bytes());
    };
    match this {
        OWN | SUPABASE if !net::connected(this) => return again(this),
        // The only project there; or which, is for the code to say.
        SUPABASE => match projects().as_deref() {
            Ok([one]) => keep(&one.reference),
            _ => keep(""),
        },
        OWN => keep(OWN),
        this if live::is_reference(this) => keep(this),
        _ => {}
    }
    live(project)
}

/// All there is to pick another from.
pub fn choices(project: &Project) -> Outcome {
    let reached = net::connected(SUPABASE).then(projects);
    Outcome::Show(pick(project, reached))
}

/// How many of the server's own page's differences are on it.
const DIFFERENCES: usize = 10;

/// The page of `project` as it runs on the user's server at `address`.
fn own(project: &Project, address: &str) -> Outcome {
    let title = "Live";
    let asks = own::List::ALL.map(|list| list.ask(project));
    let answers = own::Answers(send(asks.to_vec()));
    match answers.nothing() {
        Some(Unread::Failed(why) | Unread::Down(why)) => {
            let why = own::unreachable(address, why);
            return Stop::Failed(OWN, why).shown(project, title);
        }
        Some(_) => return Stop::Refused(OWN, KEY_NOT_TAKEN).shown(project, title),
        None => {}
    }
    let mut view = View::new(title);
    let held = answers.held();
    let drift = drift::compares(project).then(|| answers.differences(project));
    let mut stats = Vec::new();
    if let Some(held) = &held {
        let all = |of: fn(&Held) -> u64| held.iter().map(of).sum::<u64>();
        let opens = |stat: Stat| match held.is_empty() {
            true => stat,
            false => stat.action(open("live-tables", project, "")),
        };
        let tables = Stat::new(held.len().to_string(), "Tables").icon("table");
        stats.push(opens(tables));
        stats.push(Stat::new(live::short(all(|h| h.rows)), "Rows").icon("chart"));
        stats.push(Stat::new(live::size(all(|h| h.bytes)), "Size").icon("database"));
    }
    if let Some(drift) = drift.as_ref().filter(|_| answers.compared()) {
        stats.push(differing(project, drift));
    }
    if !stats.is_empty() {
        view = view.stats(stats);
    }
    view = services(view, &answers.health());
    if let Some(drift) = drift.filter(|d| !d.is_empty()) {
        view = view.heading("Schema Differences");
        view = view.table(beside(project, drift.iter().take(DIFFERENCES)));
        if drift.len() > DIFFERENCES {
            let title = format!("Show All {}", drift.len());
            let all = Item::new(title).action(open("live-schema", project, ""));
            view = view.items(vec![all]);
        }
    }
    view = fullest(view, project, &held.unwrap_or_default());
    view = not_shown(view, project, OWN, answers.unread()).heading("Project");
    let server = Item::new(own::name(address)).icon("server");
    let server = server.detail("Self-Hosted");
    let server = server.action(open("live-projects", project, ""));
    let studio = own::studio(address);
    let view = view.items(vec![server]);
    Outcome::Show(view.text(format!("[Open Studio]({studio})")))
}

/// `view` with the tables that hold the most, which open their rows.
fn fullest(view: View, project: &Project, held: &[Held]) -> View {
    if held.is_empty() {
        return view;
    }
    let first = held.iter().take(FIRST);
    let mut items: Vec<Item> = first.map(|h| holding(project, h)).collect();
    if held.len() > FIRST {
        let title = format!("Show All {}", held.len());
        items.push(Item::new(title).action(open("live-tables", project, "")));
    }
    view.heading("Tables").items(items)
}

/// A table and how much is in it, opening its rows.
fn holding(project: &Project, held: &Held) -> Item {
    let rows = match held.rows {
        0 => String::new(),
        1 => "1 row".into(),
        n => format!("{} rows", live::short(n)),
    };
    let size = match held.bytes {
        0 => String::new(),
        bytes => live::size(bytes),
    };
    let said: Vec<String> = [rows, size].into_iter().filter(|s| !s.is_empty()).collect();
    let label = held.name.label();
    Item::new(&label)
        .icon("table")
        .detail(said.join(", "))
        .action(open("live-rows", project, &label))
}

/// The page of every live table.
pub fn tables(project: &Project) -> Outcome {
    let title = "Live Tables";
    let (to, asks) = match home(project) {
        Ok(Home::Hosted(reference, _)) => (SUPABASE, vec![rows::held(&reference, project)]),
        Ok(Home::Own(_)) => (OWN, vec![own::List::Tables.ask(project)]),
        Err(stop) => return stop.shown(project, title),
    };
    let answers = send(asks);
    let view = View::new(title);
    let held = match answers.first() {
        Some(Ok(live)) if to == SUPABASE => rows::read_held(live),
        Some(Ok(_)) => own::Answers(answers).held().unwrap_or_default(),
        _ => {
            let why = answers.iter().filter_map(|read| read.as_ref().err());
            let why = why.map(|why| (DATABASE, why));
            return Outcome::Show(not_shown(view, project, to, why));
        }
    };
    let items = held.iter().map(|h| holding(project, h)).collect();
    Outcome::Show(view.items(items))
}

/// The live table `label` names, where it runs, and what its columns are;
/// or what is shown in its place.
fn shape(project: &Project, label: &str, title: &str) -> Result<(Home, Shape), Outcome> {
    let home = home(project).map_err(|stop| stop.shown(project, title))?;
    let name = Name::of_label(label);
    let says = |item: Item| Outcome::Show(View::new(title).items(vec![item]));
    let (to, asks) = match &home {
        Home::Hosted(reference, _) => (SUPABASE, vec![rows::shape(reference, &name)]),
        Home::Own(_) if name.schema != own::SERVED => {
            let why = "The server's API answers only for the public schema";
            return Err(says(Item::new(why).icon("info")));
        }
        Home::Own(_) => (OWN, own::shape(&name)),
    };
    let answers = send(asks);
    let shape = match (&home, answers.first()) {
        (Home::Own(_), _) => own::read_shape(&name, &answers),
        (_, Some(Ok(live))) => rows::read_shape(&name, live),
        _ => None,
    };
    if let Some(shape) = shape {
        return Ok((home, shape));
    }
    let why = answers.iter().filter_map(|read| read.as_ref().err());
    let why: Vec<(&'static str, &Unread)> = why.map(|why| (DATABASE, why)).collect();
    if why.is_empty() {
        let none = format!("{label} is not in the live database");
        return Err(says(Item::new(none).icon("table")));
    }
    let view = View::new(title);
    Err(Outcome::Show(not_shown(view, project, to, why.into_iter())))
}

/// What is said of a value that is not there.
const NULL: &str = "NULL";

/// How much of a row's key an action takes: it is found by no more.
const KEY: usize = 500;

/// A page of the rows of a live table: `what` is its label and, on a line
/// of its own, how many to pass.
pub fn rows(project: &Project, what: &str) -> Outcome {
    let (label, past) = what.split_once('\n').unwrap_or((what, "0"));
    let past: u64 = past.parse().unwrap_or(0);
    let title = format!("Rows of {label}");
    let (home, shape) = match shape(project, label, &title) {
        Ok(there) => there,
        Err(shown) => return shown,
    };
    let (to, ask) = match &home {
        Home::Hosted(reference, _) => (SUPABASE, shape.page(reference, past)),
        Home::Own(_) => (OWN, own::page(&shape, past)),
    };
    let mut view = View::new(&title);
    let mut page = match send(vec![ask]).pop() {
        Some(Ok(live)) => match to {
            OWN => rows::read_page_of(&shape, &live),
            _ => rows::read_page(&shape, &live),
        },
        answer => {
            let why = answer.and_then(|read| read.err());
            let why = why.iter().map(|why| (DATABASE, why));
            return Outcome::Show(not_shown(view, project, to, why));
        }
    };
    let more = page.len() as u64 > rows::PAGE;
    page.truncate(rows::PAGE as usize);
    if page.is_empty() {
        let none = if past > 0 { "No More Rows" } else { "No Rows" };
        view = view.items(vec![Item::new(none).icon("table")]);
    } else {
        let mut table = Table::new(shape.across().into_iter().take(COLUMNS));
        for (values, key) in &page {
            let glance = |value: &Value| value.as_deref().map(rows::glance);
            let cells = values.iter().take(COLUMNS);
            let cells = cells.map(|value| value_cell(&glance(value)));
            let row = Row::new(cells);
            let key = rows::key_said(key);
            table = table.row(match shape.key.is_empty() || key.len() > KEY {
                true => row,
                false => row.action(open("live-row", project, &format!("{label}\n{key}"))),
            });
        }
        view = view.table(table);
    }
    let turn = |title: &str, past: u64, about: Option<u64>| {
        let (first, last) = (past + 1, past + rows::PAGE);
        let (first, last) = (live::grouped(first), live::grouped(last));
        let said = match about {
            Some(all) => format!("{first} to {last} of about {}", live::short(all)),
            None => format!("{first} to {last}"),
        };
        let item = Item::new(title).detail(said);
        item.action(open("live-rows", project, &format!("{label}\n{past}")))
    };
    let mut turns = Vec::new();
    if more {
        let next = past + rows::PAGE;
        // Counted before they came, there may be more of them than that.
        let about = shape.about.filter(|all| *all > next + rows::PAGE);
        turns.push(turn("Next Rows", next, about));
    }
    if past > 0 {
        let before = past.saturating_sub(rows::PAGE);
        turns.push(turn("Previous Rows", before, None));
    }
    if !turns.is_empty() {
        view = view.items(turns);
    }
    Outcome::Show(view)
}

/// How many columns Clew shows side by side at most.
const COLUMNS: usize = 32;

fn value_cell(value: &Value) -> Cell {
    match value {
        None => Cell::new(NULL).quiet(),
        Some(value) => Cell::new(value),
    }
}

/// One row of a live table, whole: `what` is the table's label and the
/// row's key. A value that is another table's key opens that one's row.
pub fn row(project: &Project, what: &str) -> Outcome {
    let (label, key) = what.split_once('\n').unwrap_or((what, ""));
    let key = rows::key_of(key);
    let title = format!("Row of {label}");
    let (home, shape) = match shape(project, label, &title) {
        Ok(there) => there,
        Err(shown) => return shown,
    };
    let view = View::new(&title);
    let gone = || {
        Outcome::Show(
            view.clone()
                .items(vec![Item::new("No Such Row").icon("table")]),
        )
    };
    if shape.key.is_empty() || shape.key.len() != key.len() {
        return gone();
    }
    let (to, ask) = match &home {
        Home::Hosted(reference, _) => (SUPABASE, shape.row(reference, &key)),
        Home::Own(_) => (OWN, own::row(&shape, &key)),
    };
    let values = match send(vec![ask]).pop() {
        Some(Ok(live)) => match to {
            OWN => rows::read_row_of(&live),
            _ => rows::read_row(&shape, &live),
        },
        answer => {
            let why = answer.and_then(|read| read.err());
            let why = why.iter().map(|why| (DATABASE, why));
            return Outcome::Show(not_shown(view, project, to, why));
        }
    };
    let Some(values) = values else { return gone() };
    let own = project.schema.find(&shape.name);
    let mut table = Table::new(["Name", "Value", "Key"]);
    for (column, value) in &values {
        let refers = own.and_then(|t| t.columns.iter().find(|c| c.name == *column));
        let refers = refers.and_then(|c| c.refers.as_ref());
        let row = Row::new([
            Cell::new(column),
            value_cell(value),
            page::key_cell(shape.key.contains(column), refers),
        ]);
        // Of a key of several columns this is only one.
        let single = |of: &&Name| {
            let table = project.schema.find(of);
            table.is_some_and(|t| t.columns.iter().filter(|c| c.key).count() == 1)
        };
        table = table.row(match (refers.filter(single), value) {
            (Some(of), Some(value)) if value.len() <= KEY => {
                let key = rows::key_said(std::slice::from_ref(value));
                row.action(open("live-row", project, &format!("{}\n{key}", of.label())))
            }
            _ => row,
        });
    }
    Outcome::Show(view.table(table))
}

/// The page of `project` as it runs.
pub fn live(project: &Project) -> Outcome {
    const PARTS: [Part; 10] = [
        Part::Health,
        Part::Usage,
        Part::Hours,
        Part::Requests,
        Part::Calls,
        Part::Written,
        Part::Functions,
        Part::Database,
        Part::Security,
        Part::Performance,
    ];
    let title = "Live";
    let (reference, all) = match home(project) {
        Ok(Home::Hosted(reference, all)) => (reference, all),
        Ok(Home::Own(address)) => return own(project, &address),
        Err(stop) => return stop.shown(project, title),
    };
    let own = all.iter().find(|p| p.reference == reference);
    // Paused, it answers nothing, and all that can be done is to resume it.
    if own.is_some_and(|p| PAUSED.contains(&p.status.as_str())) {
        let view = View::new(title);
        return Outcome::Show(hosted(view, project, &reference, own));
    }
    let now = now();
    let mut asks = lists(project, &reference);
    let asked = !asks.is_empty();
    asks.push(rows::held(&reference, project));
    let (mut answers, mut lists) = Answers::with(&PARTS, &reference, now, asks);
    let held = lists.pop().and_then(Result::ok);
    let held = held.as_ref().map(rows::read_held).unwrap_or_default();
    let drift = Drift::of(project, lists, answers.get(Part::Functions));
    let differs = asked && drift.unread.is_empty();
    answers.database = drift.unread;
    if answers.not_taken() {
        return Stop::Refused(SUPABASE, NOT_TAKEN).shown(project, title);
    }
    let mut view = View::new(title);

    let hours = answers.get(Part::Hours).map(|h| live::hours(h, now));
    let mut used = answers.get(Part::Usage).map(|u| live::usage(u, now));
    if let (Some(used), Some(hours)) = (&mut used, &hours) {
        used.push(("Edge Functions", hours.calls));
    }
    let advice = answers.advice();
    let drift = differs.then_some(drift.all.as_slice());
    view = view.stats(stats(project, &answers, &used, &hours, &advice, drift));

    if let Some(health) = answers.get(Part::Health) {
        view = services(view, &live::health(health));
    }

    let mut failures: Vec<Failure> = answers.failures().into_iter().flatten().collect();
    failures = live::in_order(failures);
    if !failures.is_empty() {
        let first = failures.iter().take(FIRST);
        let mut items: Vec<Item> = first.map(|f| failure(project, f, now)).collect();
        if failures.len() > FIRST {
            let title = format!("Show All {}", failures.len());
            items.push(Item::new(title).action(open("live-errors", project, "")));
        }
        view = view.heading("Errors").items(items);
    }

    let used: Vec<_> = used.unwrap_or_default();
    let used = used
        .iter()
        .filter(|(_, hours)| hours.iter().any(|n| *n > 0));
    let charts: Vec<Chart> = used.map(|(name, hours)| chart(name, hours)).collect();
    if !charts.is_empty() {
        view = view.heading("Requests");
        for chart in charts {
            view = view.chart(chart);
        }
    }

    let groups = grouped(&advice);
    if !groups.is_empty() {
        let first = groups.iter().take(FIRST);
        let mut items: Vec<Item> = first.map(|of| advised(project, of)).collect();
        if groups.len() > FIRST {
            let title = format!("Show All {}", groups.len());
            items.push(Item::new(title).action(open("live-advice", project, "")));
        }
        view = view.heading("Advice").items(items);
    }
    view = fullest(view, project, &held);
    view = answers.unread(view, project).heading("Project");
    Outcome::Show(hosted(view, project, &reference, own))
}

/// The few numbers at the page's top.
fn stats(
    project: &Project,
    answers: &Answers,
    used: &Option<Vec<(&str, live::Hourly)>>,
    hours: &Option<live::Hours>,
    advice: &[Advice],
    drift: Option<&[Difference]>,
) -> Vec<Stat> {
    let mut out = Vec::new();
    if let Some(used) = used {
        let all: u64 = used.iter().flat_map(|(_, hours)| hours).sum();
        out.push(Stat::new(live::short(all), "Requests in 24 Hours").icon("chart"));
    }
    if let Some(hours) = hours {
        let failed: u64 = hours.failed.iter().sum();
        let refused: u64 = hours.refused.iter().sum();
        let mut stat = Stat::new(live::short(failed), "Errors in 24 Hours").icon("warning");
        if failed > 0 {
            stat = stat.level(Level::Error);
        }
        // What was refused is on the page of them too.
        if failed + refused > 0 {
            stat = stat.action(open("live-errors", project, ""));
        }
        out.push(stat);
    }
    if answers.get(Part::Security).is_some() || answers.get(Part::Performance).is_some() {
        let matters = advice.iter().filter(|a| a.weight != Weight::Info).count();
        let stat = Stat::new(matters.to_string(), "Advice").icon("shield");
        let stat = match advice.iter().any(|a| a.weight == Weight::Error) {
            true => stat.level(Level::Error),
            false => stat,
        };
        out.push(match advice.is_empty() {
            true => stat,
            false => stat.action(open("live-advice", project, "")),
        });
    }
    if let Some(drift) = drift {
        out.push(differing(project, drift));
    }
    out
}

/// How many differences there are, in the tiles at the page's top.
fn differing(project: &Project, drift: &[Difference]) -> Stat {
    let stat = Stat::new(drift.len().to_string(), "Schema Differences").icon("database");
    let stat = match drift.iter().any(|d| d.grave) {
        true => stat.level(Level::Error),
        false => stat,
    };
    match drift.is_empty() {
        true => stat,
        false => stat.action(open("live-schema", project, "")),
    }
}

/// `view` with how each service is, and what the ones that are down say.
fn services(view: View, health: &[(&str, State)]) -> View {
    if health.is_empty() {
        return view;
    }
    let heads = [""].into_iter().chain(health.iter().map(|(name, _)| *name));
    let cells = health.iter().map(|(_, state)| match state {
        State::Up => Cell::new("Up").icon_only("check"),
        State::Starting => Cell::new("Starting").icon_only("minus"),
        State::Down(_) => Cell::new("Down").icon_only("cross").level(Level::Error),
    });
    let row = Row::new([Cell::new("Status")].into_iter().chain(cells));
    let view = view.heading("Services").table(Table::new(heads).row(row));
    let down = health.iter().filter_map(|(name, state)| match state {
        State::Down(why) if !why.is_empty() => {
            let item = Item::new(format!("{name} is down")).detail(live::capital(why));
            Some(item.icon("server").level(Level::Error))
        }
        _ => None,
    });
    let down: Vec<Item> = down.collect();
    match down.is_empty() {
        true => view,
        false => view.items(down),
    }
}

/// How many requests `name` took in each hour.
fn chart(name: &str, hours: &live::Hourly) -> Chart {
    let all: u64 = hours.iter().sum();
    let chart = Chart::new(name, live::grouped(all));
    let bars = hours.iter().enumerate();
    bars.fold(chart, |chart, (n, count)| {
        let label = match live::HOURS - 1 - n {
            0 => "This Hour".to_string(),
            back => format!("{back} h ago"),
        };
        chart.bar(label, *count as f64)
    })
}

/// A failure, which opens what it is of.
fn failure(project: &Project, failure: &Failure, now: u64) -> Item {
    let schema = &project.schema;
    let (icon, action) = match &failure.of {
        Of::Table(name) => (
            "table",
            schema
                .find(name)
                .map(|t| open("table", project, &t.name.label())),
        ),
        Of::Function(name) => {
            let known = schema.functions.contains_key(name);
            (
                "function",
                known.then(|| open("function", project, &name.label())),
            )
        }
        Of::Edge(name) => {
            let known = project.edges.iter().any(|e| e.name == *name);
            ("cloud", known.then(|| open("edge", project, name)))
        }
        Of::Bucket(name) => {
            let known = schema.buckets.contains_key(name);
            ("bucket", known.then(|| open("bucket", project, name)))
        }
        Of::SignIn => ("users", None),
        Of::Storage => ("bucket", None),
        Of::Realtime => ("bell", None),
        Of::Database => ("database", None),
        Of::Api => ("globe", None),
    };
    let last = live::ago(now, failure.last);
    let often = match failure.times {
        0 | 1 => last,
        n => format!("{} times, last {last}", live::grouped(n)),
    };
    let detail = match failure.detail.as_str() {
        "" => often,
        said => format!("{said}, {often}"),
    };
    let level = if failure.grave {
        Level::Error
    } else {
        Level::Warning
    };
    let item = Item::new(&failure.title)
        .icon(icon)
        .detail(detail)
        .level(level);
    match action {
        Some(action) => item.action(action),
        None => item,
    }
}

/// Every failure of the last hours, by where it was.
pub fn errors(project: &Project) -> Outcome {
    const PARTS: [Part; 5] = [
        Part::Requests,
        Part::Calls,
        Part::Written,
        Part::Functions,
        Part::Database,
    ];
    let title = "Errors";
    let reference = match home(project) {
        Ok(Home::Hosted(reference, _)) => reference,
        // It keeps no logs that can be asked for.
        Ok(Home::Own(address)) => return own(project, &address),
        Err(stop) => return stop.shown(project, title),
    };
    let now = now();
    let answers = Answers::to(&PARTS, &reference, now);
    if answers.not_taken() {
        return Stop::Refused(SUPABASE, NOT_TAKEN).shown(project, title);
    }
    let mut view = View::new(title);
    let named = ["API", "Edge Functions", "Database"];
    for (name, failures) in named.into_iter().zip(answers.failures()) {
        if !failures.is_empty() {
            let items = failures.iter().map(|f| failure(project, f, now));
            view = view.heading(name).items(items.collect());
        }
    }
    Outcome::Show(answers.unread(view, project))
}

/// The differences between the database and the migrations, with what could
/// not be read for them.
struct Drift {
    all: Vec<Difference>,
    unread: Vec<Unread>,
}

/// The questions for them.
fn lists(project: &Project, reference: &str) -> Vec<Ask> {
    match drift::compares(project) {
        true => List::ALL.map(|l| l.ask(project, reference)).to_vec(),
        false => Vec::new(),
    }
}

impl Drift {
    /// What the answers to [`lists`] and the edge functions there are say.
    fn of(project: &Project, lists: Vec<Read<Json>>, edges: Option<&Json>) -> Drift {
        let mut all = Vec::new();
        let mut unread = Vec::new();
        for (list, read) in List::ALL.into_iter().zip(lists) {
            match read {
                Ok(live) => all.extend(drift::differences(list, project, &live)),
                // A database that was never migrated keeps no list of it.
                Err(_) if list == List::Migrations => {}
                Err(why) => unread.push(why),
            }
        }
        if let Some(edges) = edges.filter(|_| !project.edges.is_empty()) {
            all.extend(drift::edges(project, edges));
        }
        let all = drift::in_order(all);
        Drift { all, unread }
    }
}

/// What one of the two says: there, not there, or as what.
fn side_cell(side: &Side, level: Option<Level>) -> Cell {
    let cell = match side {
        Side::Yes => Cell::new("Yes").icon_only("check"),
        Side::No => Cell::new("No").icon_only("minus"),
        Side::Says(words) => Cell::new(words),
    };
    match level {
        Some(level) => cell.level(level),
        None => cell,
    }
}

/// The page of what differs between the live database and the project's
/// files, the one beside the other.
pub fn schema(project: &Project) -> Outcome {
    let title = "Schema Differences";
    let home = match home(project) {
        Ok(home) => home,
        Err(stop) => return stop.shown(project, title),
    };
    let (all, unread) = match &home {
        Home::Hosted(reference, _) => {
            let lists = lists(project, reference);
            let (mut answers, lists) = Answers::with(&[Part::Functions], reference, now(), lists);
            let drift = Drift::of(project, lists, answers.get(Part::Functions));
            answers.database = drift.unread;
            if answers.not_taken() {
                return Stop::Refused(SUPABASE, NOT_TAKEN).shown(project, title);
            }
            (
                drift.all,
                not_shown(View::new(""), project, SUPABASE, answers.why()),
            )
        }
        Home::Own(_) => {
            let asks = own::List::ALL.map(|list| list.ask(project));
            let answers = own::Answers(send(asks.to_vec()));
            let down = answers.0.iter().filter_map(|read| match read {
                Err(why @ Unread::Down(_)) => Some((DATABASE, why)),
                _ => None,
            });
            let why = answers.unread().chain(down);
            (
                answers.differences(project),
                not_shown(View::new(""), project, OWN, why),
            )
        }
    };
    let mut view = View::new(title);
    if !all.is_empty() {
        view = view.table(beside(project, all.iter()));
    } else if unread.blocks.is_empty() {
        let same = Item::new("The Database Matches the Migrations").icon("check");
        view = view.items(vec![same]);
    }
    view.blocks.extend(unread.blocks);
    Outcome::Show(view)
}

/// `all`, what the code and what the live database say side by side.
fn beside<'a>(project: &Project, all: impl Iterator<Item = &'a Difference>) -> Table {
    let mut table = Table::new(["Name", "Code", "Live"]);
    for d in all {
        let row = Row::new([
            Cell::new(&d.title).icon(d.group.icon()),
            side_cell(&d.here, None),
            side_cell(&d.live, d.grave.then_some(Level::Error)),
        ]);
        table = table.row(opening(row, project, &d.of));
    }
    table
}

/// `row`, opening what it is `of`, where the project has it.
fn opening(row: Row, project: &Project, of: &drift::Of) -> Row {
    match of {
        drift::Of::Table(name) => row.action(open("table", project, &name.label())),
        drift::Of::Function(name) => row.action(open("function", project, &name.label())),
        drift::Of::Bucket(name) => row.action(open("bucket", project, name)),
        drift::Of::Edge(name) => row.action(open("edge", project, name)),
        drift::Of::File(place) => row.at(&place.path, place.line),
        drift::Of::Nothing => row,
    }
}

/// `advice` in parts of one title each.
fn grouped(advice: &[Advice]) -> Vec<&[Advice]> {
    advice.chunk_by(|a, b| a.title == b.title).collect()
}

fn weight(advice: &Advice) -> Option<Level> {
    match advice.weight {
        Weight::Error => Some(Level::Error),
        Weight::Warning => Some(Level::Warning),
        Weight::Info => None,
    }
}

fn weighed(item: Item, advice: &Advice) -> Item {
    match weight(advice) {
        Some(level) => item.level(level),
        None => item,
    }
}

/// What opens what `advice` is about, where the project has it.
fn about(project: &Project, advice: &Advice) -> Option<Action> {
    let (name, function) = advice.about.as_ref()?;
    let (command, label) = match function {
        true => (
            "function",
            project.schema.functions.get(name).map(|f| f.name.label()),
        ),
        false => ("table", project.schema.find(name).map(|t| t.name.label())),
    };
    Some(open(command, project, &label?))
}

/// The row of the advice of one title: what it is said of, or, said of one
/// thing, what it says.
fn advised(project: &Project, of: &[Advice]) -> Item {
    let first = &of[0];
    let item = weighed(Item::new(&first.title).icon("shield"), first);
    let item = item.action(open("live-advice", project, &first.title));
    match of {
        [one] => item.detail(&one.detail),
        _ => {
            let names = of.iter().filter_map(|a| a.about.as_ref());
            let mut names: Vec<String> = names.map(|(name, _)| name.label()).collect();
            names.dedup();
            let item = item.tag(of.len().to_string());
            match names.is_empty() {
                true => item.detail(&first.detail),
                false => item.detail(page::cut(&names.join(", "), page::NAMES)),
            }
        }
    }
}

/// The page of the advice titled `title`, or of all of it.
pub fn advice(project: &Project, title: &str) -> Outcome {
    let heading = if title.is_empty() { "Advice" } else { title };
    let reference = match home(project) {
        Ok(Home::Hosted(reference, _)) => reference,
        // Nobody advises on it.
        Ok(Home::Own(address)) => return own(project, &address),
        Err(stop) => return stop.shown(project, heading),
    };
    let answers = Answers::to(&[Part::Security, Part::Performance], &reference, now());
    if answers.not_taken() {
        return Stop::Refused(SUPABASE, NOT_TAKEN).shown(project, heading);
    }
    let all = answers.advice();
    let mut view = View::new(heading);
    if title.is_empty() {
        let items = grouped(&all).into_iter().map(|of| advised(project, of));
        view = view.items(items.collect());
        return Outcome::Show(answers.unread(view, project));
    }
    let of: Vec<&Advice> = all.iter().filter(|a| a.title == title).collect();
    let items = of.iter().map(|a| {
        let (name, icon) = match &a.about {
            Some((name, true)) => (name.label(), "function"),
            Some((name, false)) => (name.label(), "table"),
            None => (a.title.clone(), "shield"),
        };
        let item = weighed(Item::new(name).icon(icon).detail(&a.detail), a);
        match about(project, a) {
            Some(action) => item.action(action),
            None => item,
        }
    });
    view = view.items(items.collect());
    if let Some(fix) = of.iter().map(|a| &a.fix).find(|fix| !fix.is_empty()) {
        view = view.text(format!("[How to Fix It]({fix})"));
    }
    Outcome::Show(answers.unread(view, project))
}

/// What a project that is paused, or on its way to be, says it is.
const PAUSED: [&str; 2] = ["INACTIVE", "PAUSING"];

/// `view` with which hosted project it is of: pressed, another is picked.
fn hosted(view: View, project: &Project, reference: &str, own: Option<&Hosted>) -> View {
    let mut item = Item::new(own.map_or(reference, |p| p.name.as_str())).icon("server");
    let paused = own.is_some_and(|p| PAUSED.contains(&p.status.as_str()));
    if let Some(p) = own {
        let version = match p.version.as_str() {
            "" => String::new(),
            version => format!("Postgres {version}"),
        };
        let said = [if paused { "Paused" } else { "" }, &p.region, &version];
        let said: Vec<&str> = said.into_iter().filter(|s| !s.is_empty()).collect();
        item = item.detail(said.join(", "));
    }
    if paused {
        item = item.level(Level::Warning);
    }
    item = item.action(open("live-projects", project, ""));
    let page = format!("https://supabase.com/dashboard/project/{reference}");
    let what = if paused {
        "Resume on Supabase"
    } else {
        "Open on Supabase"
    };
    view.items(vec![item]).text(format!("[{what}]({page})"))
}
