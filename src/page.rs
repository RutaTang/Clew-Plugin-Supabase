//! What Clew shows: the sidebar's view of the project's Supabase, and the
//! page each of its rows opens.

use std::collections::{BTreeMap, BTreeSet};

use clew_plugin_sdk::{
    Action, Cell, Diagram, DiagramCard, Item, Level, Query, Row, Stat, Symbol, Table, View,
    project as clew,
};

use crate::code::{Use, What};
use crate::map::{self, Map, Thing};
use crate::project::{Files, Finding, Gate, Kind, Project};
use crate::schema::{self, Name, Place, Security, TableKind, Verb, Who};

/// The open project, as Clew gives it.
pub struct Open;

/// The most lines Clew's search tells of.
const SEARCH_CAP: usize = 2000;

impl Files for Open {
    fn paths(&self) -> Vec<String> {
        clew::files()
    }

    fn read(&self, path: &str) -> Option<String> {
        clew::read(path).ok()
    }

    fn with(&self, sign: &str) -> Option<Vec<String>> {
        let hits = clew::search(&Query::regex(sign).case_sensitive()).ok()?;
        (hits.len() < SEARCH_CAP).then(|| {
            let mut paths: Vec<String> = hits.into_iter().map(|h| h.path).collect();
            paths.dedup();
            paths
        })
    }
}

fn at(item: Item, place: &Place) -> Item {
    item.at(&place.path, place.line)
}

/// The view in the sidebar: what there is, to look up beside the code. What
/// is open now has its mark in red, and the page of it says why.
pub fn sidebar(projects: &[Project]) -> View {
    let mut view = View::new("Supabase");
    let several = projects.len() > 1;
    // Which of several projects a row is of.
    let of = |item: Item, project: &Project| match several {
        true if project.base.is_empty() => item.detail("supabase"),
        true => item.detail(&project.base),
        false => item,
    };

    let (mut tables, mut edges, mut functions, mut buckets) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for project in projects {
        for table in listed(project) {
            let label = table.name.label();
            let item = Item::new(&label)
                .icon("table")
                .action(open("table", project, &label));
            let item = reached(item, project.label(table));
            let item = red(item, project.is_grave(&label));
            tables.push(of(item, project));
        }
        for edge in &project.edges {
            let item = Item::new(&edge.name)
                .icon("cloud")
                .action(open("edge", project, &edge.name));
            let item = reached(item, edge.gate.label());
            let item = red(item, project.is_grave(&edge.name));
            edges.push(of(item, project));
        }
        for (name, definer) in callable(project) {
            let label = name.label();
            let item = Item::new(&label)
                .icon("function")
                .action(open("function", project, &label));
            let item = match definer {
                Some(true) => item.tag("Skips Policies").tag_icon("bolt"),
                Some(false) => item,
                None => reached(item, "Unknown"),
            };
            functions.push(of(item, project));
        }
        for bucket in project.schema.buckets.values() {
            let item = Item::new(&bucket.name).icon("bucket").action(open(
                "bucket",
                project,
                &bucket.name,
            ));
            let item = reached(item, reach(bucket.public));
            buckets.push(of(item, project));
        }
    }
    let lives = projects.iter().map(|p| of(live_row(p), p));
    view = view.items(lives.collect());
    for (title, items) in [
        ("Tables", tables),
        ("Edge Functions", edges),
        ("Database Functions", functions),
        ("Storage Buckets", buckets),
    ] {
        if !items.is_empty() {
            view = view.heading(title).items(items);
        }
    }
    view
}

/// What opens the page of `project` as it runs.
fn live_row(project: &Project) -> Item {
    Item::new("Live")
        .icon("server")
        .action(open("live", project, ""))
}

/// From how many on, findings of one kind are one row; and how many rows
/// they have before the tables do. The rest are on a page of their own.
const TOGETHER: usize = 3;
const FIRST: usize = 5;

/// What is worth a look, in few rows: what is open now before the rest.
fn first(projects: &[Project]) -> Vec<Item> {
    let mut rows: Vec<(bool, Item)> = Vec::new();
    let every = found(projects);
    for kind in Kind::ALL {
        let of: Vec<&&Finding> = every.iter().filter(|f| f.kind == kind).collect();
        if of.len() < TOGETHER {
            rows.extend(of.iter().map(|f| (f.grave, finding(f))));
            continue;
        }
        let mut names: Vec<&str> = of.iter().map(|f| f.of.as_str()).collect();
        names.dedup();
        let grave = of.iter().any(|f| f.grave);
        let item = Item::new(kind.several(of.len()))
            .icon(kind.icon())
            .detail(cut(&names.join(", "), NAMES))
            .action(Action::new("findings").input(kind.several(of.len())));
        rows.push((grave, item.level(matters(grave))));
    }
    rows.sort_by_key(|(grave, _)| !grave);
    let more = rows.len() > FIRST;
    let mut items: Vec<Item> = rows.into_iter().take(FIRST).map(|(_, i)| i).collect();
    if more {
        let title = format!("Show All {}", every.len());
        items.push(Item::new(title).action(Action::new("findings")));
    }
    items
}

/// What is worth a look in all of `projects`.
fn found(projects: &[Project]) -> Vec<&Finding> {
    projects.iter().flat_map(|p| &p.findings).collect()
}

/// How much a finding matters: what is open now is in red, and nothing
/// else: were every finding, none would stand out.
fn matters(grave: bool) -> Level {
    match grave {
        true => Level::Error,
        false => Level::Warning,
    }
}

/// `item` with its mark in red for what is open now.
fn red(item: Item, grave: bool) -> Item {
    match grave {
        true => item.level(Level::Error),
        false => item,
    }
}

/// A finding, which opens where it is.
fn finding(finding: &Finding) -> Item {
    let item = Item::new(&finding.title)
        .icon(finding.kind.icon())
        .detail(&finding.detail)
        .level(matters(finding.grave));
    at(item, &finding.at)
}

/// `view` with what is worth a look in `name`, but for what it `said`.
fn look(view: View, project: &Project, name: &str, said: &[Kind]) -> View {
    let findings = project.findings.iter();
    let of: Vec<Item> = findings
        .filter(|f| f.of == name && !said.contains(&f.kind))
        .map(finding)
        .collect();
    match of.is_empty() {
        true => view,
        false => view.items(of),
    }
}

/// The page of the findings: of the kind a row of the sidebar said
/// (`title`), or every one, by its kind.
pub fn findings(projects: &[Project], title: &str) -> View {
    let every = found(projects);
    let kinds = Kind::ALL.into_iter().filter_map(|kind| {
        let of: Vec<&&Finding> = every.iter().filter(|f| f.kind == kind).collect();
        (!of.is_empty()).then(|| (kind.several(of.len()), of))
    });
    let kinds: Vec<(String, Vec<&&Finding>)> = kinds.collect();
    let rows = |of: &[&&Finding]| -> Vec<Item> { of.iter().map(|f| finding(f)).collect() };
    if let Some((said, of)) = kinds.iter().find(|(said, _)| said == title) {
        return View::new(said).items(rows(of));
    }
    let mut view = View::new("Look At First");
    for (said, of) in &kinds {
        if of.len() > 1 {
            view = view.heading(said);
        }
        view = view.items(rows(of));
    }
    view
}

fn reach(public: Option<bool>) -> &'static str {
    match public {
        Some(true) => "Public",
        Some(false) => "Private",
        None => "Unknown",
    }
}

/// The database functions the API calls, and whether each runs as its
/// owner: the project's own, and the ones only its code names.
fn callable(project: &Project) -> BTreeMap<Name, Option<bool>> {
    let mut out: BTreeMap<Name, Option<bool>> = project
        .schema
        .functions
        .values()
        .filter(|f| !f.trigger && project.served.contains(&f.name.schema))
        .map(|f| (f.name.clone(), Some(f.definer)))
        .collect();
    for used in &project.uses {
        if let What::Function(name) = &used.what {
            let known = project.schema.functions.get(name).map(|f| f.definer);
            out.entry(name.clone()).or_insert(known);
        }
    }
    out
}

/// The page of all of `projects`: what is worth a look, then every table
/// with who may do what to it, which the sidebar has no width for.
pub fn overview(projects: &[Project]) -> View {
    let mut view = View::new("Supabase");
    let stats = counted(projects);
    // One alone sums nothing up: the page is it.
    if stats.len() > 1 {
        view = view.stats(stats);
    }
    let findings = first(projects);
    if !findings.is_empty() {
        view = view.heading("Look At First").items(findings);
    }
    for project in projects {
        // Which of several projects it is, in what heads its tables.
        let named = |title: &str| match projects.len() {
            1 => title.to_string(),
            _ if project.base.is_empty() => format!("{title} in supabase"),
            _ => format!("{title} in {}", project.base),
        };
        if let Some(diagram) = drawn(project, Map::of(project).folded(FOLDED), None, FEW) {
            view = view.heading(named("Connections")).diagram(diagram);
        }
        let mut grid = Table::new(["Name", "Read", "Insert", "Update", "Delete", "Files"]);
        for table in listed(project) {
            let kept = project.serves(table);
            let who = |verb: Verb| match table.kind {
                _ if !kept => "Private",
                TableKind::Table => project.who(table, verb),
                _ if verb == Verb::Read => project.label(table),
                _ => "",
            };
            let label = table.name.label();
            let uses =
                project.uses_of(|what| matches!(what, What::Table(n, _) if *n == table.name));
            let grave = project.is_grave(&label);
            let mut cells = vec![Cell::new(&label)];
            cells.extend(Verb::ALL.map(|v| reach_cell(who(v), grave)));
            cells.push(files_cell(&uses));
            grid = grid.row(Row::new(cells).action(open("table", project, &label)));
        }
        if !grid.rows.is_empty() {
            view = view.heading(named("Tables")).table(grid);
        }
        let mut grid = Table::new(["Name", "Access", "Skips Policies", "Files"]);
        for edge in &project.edges {
            let calls = project.uses_of(|what| *what == What::Edge(edge.name.clone()));
            let skips = match edge.admin {
                true => Cell::new("Yes").icon_only("check"),
                false => Cell::new(""),
            };
            let row = Row::new([
                Cell::new(&edge.name),
                reach_cell(edge.gate.label(), project.is_grave(&edge.name)),
                skips,
                files_cell(&calls),
            ]);
            grid = grid.row(row.action(open("edge", project, &edge.name)));
        }
        if !grid.rows.is_empty() {
            view = view.heading(named("Edge Functions")).table(grid);
        }
    }
    view
}

/// How many of each kind of thing there are in all of `projects`.
fn counted(projects: &[Project]) -> Vec<Stat> {
    let sum = |of: fn(&Project) -> usize| projects.iter().map(of).sum::<usize>();
    let kinds = [
        ("Table", "table", sum(|p| p.schema.tables.len())),
        ("Edge Function", "cloud", sum(|p| p.edges.len())),
        ("Database Function", "function", sum(|p| callable(p).len())),
        ("Storage Bucket", "bucket", sum(|p| p.schema.buckets.len())),
    ];
    let some = kinds.into_iter().filter(|(_, _, n)| *n > 0);
    some.map(|(name, icon, n)| {
        let many = if n == 1 { "" } else { "s" };
        Stat::new(n.to_string(), format!("{name}{many}")).icon(icon)
    })
    .collect()
}

// -- what uses what -----------------------------------------------------------

/// How many cards the app's own code has at the most before its files
/// stand together by their folders, and how many each kind has: on the page
/// of it all, on a thing's own page, and on the page of the connections.
const FOLDED: usize = 9;
const FEW: usize = 12;
const SOME: usize = 30;
const MANY: usize = 70;

/// `map` as Clew draws it, `about` picked where the page is about one. Of
/// each kind `most` cards at the most: the ones joined to the most others,
/// and one that stands for the rest.
fn drawn(project: &Project, map: Map, about: Option<&Thing>, most: usize) -> Option<Diagram> {
    // The tables on either side of the one the page is about: what it
    // refers to, and what refers to it.
    let own = match about {
        Some(Thing::Table(name)) => Some(name),
        _ => None,
    };
    let mut links = map.0;
    for (from, column, to) in own.map(|name| keys(project, name)).unwrap_or_default() {
        let said = links.entry((Thing::Table(from), Thing::Table(to)));
        said.or_default().push(column);
    }
    if links.is_empty() {
        return None;
    }

    // The tables that use the one the page is about.
    let uses_own = |thing: &Thing| match (thing, own) {
        (Thing::Table(name), Some(own)) => {
            name != own && links.contains_key(&(thing.clone(), Thing::Table(own.clone())))
        }
        _ => false,
    };
    // What an edge function uses stands after them; what none does, under
    // them: a column less for the lines to go past.
    let after_edges = |is: &dyn Fn(&Thing) -> bool| {
        let mut ends = links.keys();
        1 + ends.any(|(from, to)| matches!(from, Thing::Edge(_)) && is(to)) as u32
    };
    let functions_at = after_edges(&|to| matches!(to, Thing::Function(_)));
    let users_at = after_edges(&uses_own).max(functions_at);

    let mut diagram = Diagram::new();
    let code = diagram.group("Code", "code", 0);
    let edges = diagram.group("Edge Functions", "cloud", 1);
    let functions = diagram.group("Database Functions", "function", functions_at);
    let users = diagram.group("Tables", "table", users_at);
    let tables = diagram.group("Tables", "table", 3);
    let buckets = diagram.group("Storage", "bucket", 3);
    let used = diagram.group("Tables", "table", 4);
    let group = |thing: &Thing| match thing {
        Thing::File(_) | Thing::Folder(_) => code,
        Thing::Edge(_) => edges,
        Thing::Function(_) => functions,
        Thing::Bucket(_) => buckets,
        Thing::Table(name) => match own {
            Some(own) if own != name => match uses_own(thing) {
                true => users,
                false => used,
            },
            _ => tables,
        },
    };

    let mut joined: BTreeMap<&Thing, usize> = BTreeMap::new();
    for (from, to) in links.keys() {
        *joined.entry(from).or_default() += 1;
        *joined.entry(to).or_default() += 1;
    }
    let mut kinds: BTreeMap<u32, Vec<&Thing>> = BTreeMap::new();
    for thing in joined.keys() {
        kinds.entry(group(thing)).or_default().push(thing);
    }
    let mut places: BTreeMap<&Thing, u32> = BTreeMap::new();
    let mut cards = Vec::new();
    let names = Names::of(joined.keys().copied());
    for (kind, mut things) in kinds {
        let rest = match things.len() > most {
            true => {
                things.sort_by_key(|t| (Some(*t) != about, std::cmp::Reverse(joined[t])));
                things.split_off(most - 1)
            }
            false => Vec::new(),
        };
        things.sort();
        for thing in things {
            places.insert(thing, cards.len() as u32);
            cards.push(card(project, thing, kind, &names));
        }
        if !rest.is_empty() {
            let more = DiagramCard::new(kind, format!("{} More", rest.len()));
            places.extend(rest.into_iter().map(|thing| (thing, cards.len() as u32)));
            cards.push(more.action(Action::new("connections").input(&project.base)));
        }
    }
    for card in cards {
        diagram.card(card);
    }
    if let Some(place) = about.and_then(|thing| places.get(thing)) {
        diagram.about(*place);
    }
    for ((from, to), does) in &links {
        diagram.line(places[from], places[to], in_short(does));
    }
    Some(diagram)
}

/// What is done, in the few words a line has room for: two kinds of change
/// are said as one.
fn in_short(does: &[&str]) -> String {
    let changes = ["Insert", "Update", "Delete", "Upsert"];
    let kept = does.iter().filter(|d| !changes.contains(d));
    let mut said: Vec<&str> = kept.copied().collect();
    match does.len() - said.len() {
        0 | 1 => does.join(", "),
        _ => {
            said.push("Write");
            said.join(", ")
        }
    }
}

/// The foreign keys from `name`'s table and to it: the table each is in,
/// its column, and the table it refers to.
fn keys(project: &Project, name: &Name) -> Vec<(Name, &'static str, Name)> {
    let mut out = Vec::new();
    for table in project.schema.tables.values() {
        for column in &table.columns {
            let Some(to) = column
                .refers
                .as_ref()
                .and_then(|to| project.schema.find(to))
            else {
                continue;
            };
            let (from, to) = (&table.name, &to.name);
            if from != to && (from == name || to == name) {
                // A page is built once and its run is over: what it names
                // lives as long.
                out.push((from.clone(), &*column.name.clone().leak(), to.clone()));
            }
        }
    }
    out
}

/// What the files and folders of a map are called among each other.
struct Names<'a>(BTreeMap<&'a str, String>);

impl<'a> Names<'a> {
    fn of(things: impl Iterator<Item = &'a Thing>) -> Self {
        let paths: Vec<&str> = things
            .filter_map(|thing| match thing {
                Thing::File(path) | Thing::Folder(path) => Some(path.as_str()),
                _ => None,
            })
            .collect();
        Names(map::names(&paths))
    }
}

/// The card of `thing`.
fn card(project: &Project, thing: &Thing, kind: u32, names: &Names) -> DiagramCard {
    let named = |path: &str| names.0.get(path).cloned().unwrap_or_default();
    let signed = |card: DiagramCard, who: &str| card.tag(who, sign(who));
    let red = |card: DiagramCard, name: &str| match project.is_grave(name) {
        true => card.level(Level::Error),
        false => card,
    };
    match thing {
        Thing::File(path) => {
            let uses = project.uses.iter().filter(|u| u.path == *path);
            let line = uses.map(|u| u.line).min().unwrap_or(1);
            DiagramCard::new(kind, named(path)).at(path, line)
        }
        Thing::Folder(folder) => {
            let name = match folder.as_str() {
                "" => "Project Root".to_string(),
                folder => named(folder),
            };
            DiagramCard::new(kind, name).action(open("folder", project, folder))
        }
        Thing::Edge(name) => {
            let card = DiagramCard::new(kind, name).action(open("edge", project, name));
            let edge = project.edges.iter().find(|e| e.name == *name);
            let card = match edge {
                Some(edge) => signed(card, edge.gate.label()),
                None => card,
            };
            red(card, name)
        }
        Thing::Function(name) => {
            let label = name.label();
            let card = DiagramCard::new(kind, &label).action(open("function", project, &label));
            match project.schema.functions.get(name).map(|f| f.definer) {
                Some(true) => card.tag("Skips Policies", "bolt"),
                _ => card,
            }
        }
        Thing::Table(name) => {
            let label = name.label();
            let card = DiagramCard::new(kind, &label).action(open("table", project, &label));
            let card = match project.schema.tables.get(name) {
                Some(table) => signed(card, project.label(table)),
                None => card,
            };
            red(card, &label)
        }
        Thing::Bucket(name) => {
            let card = DiagramCard::new(kind, name).action(open("bucket", project, name));
            let public = project.schema.buckets.get(name).and_then(|b| b.public);
            signed(card, reach(public))
        }
    }
}

/// `view` with what `thing` uses and what uses it, where that is anything.
fn connected(view: View, project: &Project, thing: Thing) -> View {
    let map = Map::of(project).about(&thing).folded(FEW);
    match drawn(project, map, Some(&thing), SOME) {
        Some(diagram) => view.heading("Connections").diagram(diagram),
        None => view,
    }
}

/// The page of all that uses anything in `project`.
pub fn connections(project: &Project) -> View {
    let map = Map::of(project).folded(MANY);
    match drawn(project, map, None, MANY) {
        Some(diagram) => View::new("Connections").diagram(diagram),
        None => View::new("Connections"),
    }
}

/// The page of the app's code under `folder`: what each file of it uses.
pub fn folder(project: &Project, folder: &str) -> Option<View> {
    let map = Map::of(project).within(folder);
    let title = if folder.is_empty() {
        "Project Root"
    } else {
        folder
    };
    Some(View::new(title).diagram(drawn(project, map, None, MANY)?))
}

/// Who may do a thing, as its icon: said in words, a page of tables was a
/// wall of them. `grave`: the thing is open now, so anyone who may is in red.
fn reach_cell(who: &str, grave: bool) -> Cell {
    match who {
        "" => Cell::new(who),
        "Anyone" if grave => Cell::new(who).icon_only(sign(who)).level(Level::Error),
        who => Cell::new(who).icon_only(sign(who)),
    }
}

/// The icon of who may reach a thing.
fn sign(who: &str) -> &'static str {
    match who {
        "Anyone" | "Public" => "globe",
        "Signed In" => "users",
        "Own Rows" => "user",
        "Some Rows" => "filter",
        "Any Key" => "key",
        "Own Check" => "shield",
        "Private" => "lock",
        // Whoever can read what it reads.
        "View" => "eye",
        "Write Only" => "pencil",
        "No One" => "minus",
        _ => "question",
    }
}

/// `item` with the icon of who may reach it at its end.
fn reached(item: Item, who: &str) -> Item {
    item.tag(who).tag_icon(sign(who))
}

/// In how many files `uses` are.
fn files_cell(uses: &[&Use]) -> Cell {
    let files: BTreeSet<&str> = uses.iter().map(|u| u.path.as_str()).collect();
    let many = match files.len() {
        0 => String::new(),
        n => n.to_string(),
    };
    Cell::new(many).quiet()
}

/// The tables of `project`, the ones of the schema an app's are in before
/// the others.
fn listed(project: &Project) -> Vec<&schema::Table> {
    let mut tables: Vec<&schema::Table> = project.schema.tables.values().collect();
    tables.sort_by_key(|t| (t.name.schema != "public", &t.name));
    tables
}

fn asks_for(gate: Gate) -> &'static str {
    match gate {
        Gate::User => "A signed-in user",
        Gate::Own => "Its own secret or signature",
        Gate::Key => "Any key of the project",
        Gate::Open => "Nothing",
    }
}

/// The project and the thing that a row's action names.
pub fn named<'a>(projects: &'a [Project], input: &str) -> Option<(&'a Project, String)> {
    let (base, what) = input.split_once('\n')?;
    let project = projects.iter().find(|p| p.base == base)?;
    Some((project, what.to_string()))
}

/// What a column is for beside its value: part of the `primary` key, and
/// the table whose rows it is of.
pub fn key_cell(primary: bool, refers: Option<&Name>) -> Cell {
    match (primary, refers.map(Name::label)) {
        (true, Some(to)) => Cell::new(to).icon("key"),
        (true, None) => Cell::new("Primary").icon_only("key"),
        (false, Some(to)) => Cell::new(to),
        (false, None) => Cell::new(""),
    }
}

/// The page of the table `label`.
pub fn table(project: &Project, label: &str) -> Option<View> {
    let table = project.schema.tables.get(&Name::of_label(label))?;
    let mut view = View::new(label);
    let granted = |who| Verb::ALL.iter().any(|v| table.grants.allows(who, *v));
    let notice = if !project.serves(table) {
        Some((Level::Info, "The API does not serve this schema"))
    } else if table.at.is_none() {
        Some((Level::Info, "No migration here makes this table"))
    } else if !Who::BOTH.into_iter().any(granted) {
        Some((Level::Info, "Not granted to the API"))
    } else if table.kind != TableKind::Table {
        (!table.invoker).then_some((
            Level::Warning,
            "Runs as its owner, past its tables' policies",
        ))
    } else {
        match table.security {
            Security::Off => Some((Level::Error, "Row-level security is off")),
            Security::Unknown => Some((Level::Info, "A migration sets its security as it runs")),
            Security::On => None,
        }
    };
    if let Some((level, words)) = notice {
        view = view.notice(level, words);
    }

    // What else is worth a look in it: the notice has said the rest.
    view = look(view, project, &label, &[Kind::OpenTable, Kind::OpenView]);
    let rows = Item::new("Rows").icon("database");
    view = view.items(vec![rows.action(open("live-rows", project, label))]);

    if table.at.is_some() && project.serves(table) {
        let mut who = Table::new(["", "Not Signed In", "Signed In"]);
        let verbs: &[Verb] = match table.kind {
            TableKind::Table => &Verb::ALL,
            _ => &[Verb::Read],
        };
        for verb in verbs {
            let cell = |who| match project.access(table, who, *verb).words() {
                // The rule itself is under the table, with its policy.
                words if words.chars().count() > CELL => Cell::new("Some rows").icon("filter"),
                // The icons of the other pages, here beside their words.
                words => match words.as_str() {
                    "No" => Cell::new("No").icon("minus").quiet(),
                    "All rows" if who == Who::Anon => Cell::new(words).icon("globe"),
                    "All rows" => Cell::new(words).icon("users"),
                    "Own rows" => Cell::new(words).icon("user"),
                    "Unknown" => Cell::new(words).icon("question"),
                    _ => Cell::new(words).icon("filter"),
                },
            };
            who = who.row(Row::new([
                Cell::new(verb.title()),
                cell(Who::Anon),
                cell(Who::User),
            ]));
        }
        view = view.heading("Who Can Do What").table(who);
    }

    view = connected(view, project, Thing::Table(table.name.clone()));

    if !table.columns.is_empty() {
        let mut columns = Table::new(["Name", "Type", "Key"]);
        for column in &table.columns {
            let note = key_cell(column.key, column.refers.as_ref());
            let row = Row::new([
                Cell::new(&column.name),
                Cell::new(&column.kind).quiet(),
                note,
            ]);
            // A column of another table's values opens that table.
            let to = column.refers.as_ref();
            let there = to.is_some_and(|to| project.schema.tables.contains_key(to));
            let refers = column.refers.as_ref().map(Name::label);
            columns = columns.row(match refers.filter(|_| there) {
                Some(to) => row.action(open("table", project, &to)),
                None => row,
            });
        }
        view = view.heading("Columns").table(columns);
    }

    if !table.policies.is_empty() {
        let policies = table.policies.iter().map(|p| {
            let verb = p.verb.map_or("All", Verb::title);
            let item = Item::new(&p.name).tag(verb);
            let rule = cut(&p.rule(), RULE);
            let item = match p.restrictive {
                true => item.detail(format!("Only where {rule}")),
                false => item.detail(rule),
            };
            at(item, &p.at)
        });
        view = view.heading("Policies").items(policies.collect());
    }
    if !table.reads.is_empty() {
        let reads = table.reads.iter().map(|name| {
            let item = Item::new(name.label());
            match project.schema.find(name) {
                Some(of) => reached(item, project.label(of)).action(open(
                    "table",
                    project,
                    &of.name.label(),
                )),
                None => item,
            }
        });
        view = view.heading("Reads").items(reads.collect());
    }
    let uses = project.uses_of(|what| matches!(what, What::Table(name, _) if *name == table.name));
    view = used(view, project, "Used in Code", uses);
    let kind = match table.kind {
        TableKind::Table => "Table",
        TableKind::View => "View",
        TableKind::Materialized => "Materialized View",
    };
    Some(made(view, kind, table.at.as_ref()))
}

pub fn open(command: &str, project: &Project, what: &str) -> Action {
    Action::new(command).input(format!("{}\n{what}", project.base))
}

/// The page of the edge function `name`.
pub fn edge(project: &Project, name: &str) -> Option<View> {
    let edge = project.edges.iter().find(|e| e.name == name)?;
    let check = match edge.unverified {
        Some(_) => "Off",
        None => "On",
    };
    let skips = match edge.admin {
        true => "Yes",
        false => "No",
    };
    let view = look(View::new(name), project, name, &[]);
    let mut view = view.facts([
        ("Asks For", asks_for(edge.gate)),
        ("JWT Check", check),
        ("Skips Policies", skips),
    ]);
    view = connected(view, project, Thing::Edge(name.to_string()));
    let calls = project.uses_of(|what| *what == What::Edge(name.to_string()));
    view = used(view, project, "Called From", calls);
    Some(made(view, "Edge Function", Some(&edge.at)))
}

/// The page of the database function `label`.
pub fn function(project: &Project, label: &str) -> Option<View> {
    let name = Name::of_label(label);
    let function = project.schema.functions.get(&name);
    let mut view = View::new(label);
    if let Some(function) = function {
        let skips = match function.definer {
            true => "Yes",
            false => "No",
        };
        view = view.facts([("Skips Policies", skips)]);
    }
    let calls = project.uses_of(|what| matches!(what, What::Function(n) if *n == name));
    if function.is_none() && calls.is_empty() {
        return None;
    }
    view = connected(view, project, Thing::Function(name));
    view = used(view, project, "Called From", calls);
    Some(made(view, "Database Function", function.map(|f| &f.at)))
}

/// The page of the storage bucket `name`.
pub fn bucket(project: &Project, name: &str) -> Option<View> {
    let bucket = project.schema.buckets.get(name)?;
    let files = match bucket.public {
        Some(true) => "Anyone with the address",
        Some(false) => "By its policies",
        None => "Unknown",
    };
    let view = View::new(name).facts([("Files Open To", files)]);
    let uses = project.uses_of(|what| *what == What::Bucket(name.to_string()));
    let view = connected(view, project, Thing::Bucket(name.to_string()));
    let view = used(view, project, "Used in Code", uses);
    Some(made(view, "Bucket", bucket.at.as_ref()))
}

/// Where a thing, a `kind`, is made: at the foot of its page.
fn made(view: View, kind: &str, place: Option<&Place>) -> View {
    let Some(place) = place else { return view };
    view.heading("Defined In")
        .items(vec![at(Item::new(kind), place)])
}

/// The places that use a thing, each by the name of the code it is in.
fn used(view: View, project: &Project, title: &str, uses: Vec<&Use>) -> View {
    if uses.is_empty() {
        return view;
    }
    let mut outlines: BTreeMap<&str, Vec<Symbol>> = BTreeMap::new();
    let items = uses.into_iter().map(|u| {
        let outline = outlines
            .entry(&u.path)
            .or_insert_with(|| clew::outline(&u.path).unwrap_or_default());
        let mut item = Item::new(within(outline, u)).at(&u.path, u.line);
        if let What::Table(_, Some(does)) = &u.what {
            item = item.tag(does.title());
        }
        match project.may_skip(&u.path) {
            true => item.detail("May skip policies"),
            false => item,
        }
    });
    let items = items.collect();
    view.heading(title).items(items)
}

/// The name of the innermost code around a use, or its file's.
fn within(outline: &[Symbol], used: &Use) -> String {
    let around = outline.iter().filter(|s| {
        // On one line, only a function is around anything: a value made
        // there is what the use gives.
        let many = s.line != s.end_line || s.kind.contains("func") || s.kind.contains("method");
        many && s.line <= used.line && used.line <= s.end_line
    });
    match around.min_by_key(|s| s.end_line - s.line) {
        Some(symbol) => symbol.name.clone(),
        None => file_name(&used.path),
    }
}

/// What the file `path` is known by: its name, or its folder's for an
/// `index.ts`, which says nothing.
fn file_name(path: &str) -> String {
    let mut parts = path.rsplit('/');
    let file = parts.next().unwrap_or(path);
    match parts.next() {
        Some(folder) if file.starts_with("index.") => folder.into(),
        _ => file.into(),
    }
}

/// The longest that a table's cell, a policy's rule and the names of what a
/// row is about are said.
const CELL: usize = 60;
const RULE: usize = 200;
pub const NAMES: usize = 60;

/// `words`, cut after a whole one where they are longer than `longest`.
pub fn cut(words: &str, longest: usize) -> String {
    let Some((end, _)) = words.char_indices().nth(longest) else {
        return words.to_string();
    };
    let end = words[..end].rfind(' ').unwrap_or(end);
    format!("{}…", words[..end].trim_end_matches([',', ' ']))
}
