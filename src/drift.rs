//! Where the database and the migrations say different things: what is
//! asked of the live database's own lists, and what differs from what
//! [`crate::schema`] read. Nothing here sends or shows anything.
//!
//! What the migrations leave unsure is not compared, and neither is what
//! PostgreSQL writes its own way, as the conditions of a policy are.

use std::collections::{BTreeMap, BTreeSet};

use crate::json::{self, Json};
use crate::live::{Ask, SUPABASE};
use crate::project::Project;
use crate::schema::{Column, Name, Place, Security, Table, TableKind, Verb};

/// A list of the live database's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum List {
    Tables,
    Policies,
    Functions,
    Buckets,
    Migrations,
}

impl List {
    pub const ALL: [List; 5] = [
        List::Tables,
        List::Policies,
        List::Functions,
        List::Buckets,
        List::Migrations,
    ];

    /// The question for it, of `project`, hosted as `reference`.
    pub fn ask(self, project: &Project, reference: &str) -> Ask {
        query(reference, &self.sql(&schemas(project)))
    }

    fn sql(self, schemas: &BTreeSet<&str>) -> String {
        let names: Vec<String> = schemas.iter().map(|s| literal(s)).collect();
        let names = names.join(", ");
        // What an extension brought is its own, not the project's.
        let own = |of: &str, oid: &str| {
            format!(
                "not exists (select 1 from pg_catalog.pg_depend d \
                 where d.classid = 'pg_catalog.{of}'::pg_catalog.regclass \
                 and d.objid = {oid} and d.deptype = 'e')"
            )
        };
        match self {
            List::Tables => format!(
                "select n.nspname::text as schema, c.relname::text as name, \
                 c.relkind::text as kind, c.relrowsecurity as secured, \
                 c.relispartition as part, \
                 (select json_agg(json_build_array(a.attname::text, \
                 pg_catalog.format_type(a.atttypid, a.atttypmod)) order by a.attnum) \
                 from pg_catalog.pg_attribute a where a.attrelid = c.oid \
                 and a.attnum > 0 and not a.attisdropped) as columns \
                 from pg_catalog.pg_class c \
                 join pg_catalog.pg_namespace n on n.oid = c.relnamespace \
                 where n.nspname in ({names}) and c.relkind in ('r', 'p', 'f', 'v', 'm') \
                 and {} order by 1, 2",
                own("pg_class", "c.oid")
            ),
            List::Policies => format!(
                "select schemaname::text as schema, tablename::text as of, \
                 policyname::text as name, cmd as verb, array_to_json(roles::text[]) as roles \
                 from pg_catalog.pg_policies \
                 where schemaname in ({names}) \
                 or (schemaname = 'storage' and tablename = 'objects') order by 1, 2, 3"
            ),
            List::Functions => format!(
                "select distinct n.nspname::text as schema, p.proname::text as name \
                 from pg_catalog.pg_proc p \
                 join pg_catalog.pg_namespace n on n.oid = p.pronamespace \
                 where n.nspname in ({names}) and p.prokind in ('f', 'p') \
                 and {} order by 1, 2",
                own("pg_proc", "p.oid")
            ),
            List::Buckets => {
                "select id::text as name, public from storage.buckets order by 1".into()
            }
            List::Migrations => "select version::text as version \
                 from supabase_migrations.schema_migrations order by 1"
                .into(),
        }
    }
}

/// `sql` asked of the database of `reference`, by one who may only read.
pub fn query(reference: &str, sql: &str) -> Ask {
    Ask {
        to: SUPABASE,
        path: format!("/v1/projects/{reference}/database/query/read-only"),
        query: Vec::new(),
        body: Some(format!("{{\"query\":{}}}", json::quoted(sql))),
    }
}

/// `text` as SQL writes a string.
pub fn literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// `name` as SQL writes a name that may be any text.
pub fn identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Supabase's own schemas, which no migration of a project makes.
const SUPABASES: [&str; 4] = ["auth", "storage", "realtime", "vault"];

/// Where the project's migrations make things.
pub fn schemas(project: &Project) -> BTreeSet<&str> {
    let tables = project.schema.tables.values().filter(|t| t.at.is_some());
    let tables = tables.map(|t| t.name.schema.as_str());
    let functions = project.schema.functions.keys().map(|n| n.schema.as_str());
    let made = tables.chain(functions).chain(["public"]);
    made.filter(|s| !SUPABASES.contains(s)).collect()
}

/// Whether the project's migrations say enough for the database to be
/// compared with: tables made on Supabase's own page are in none.
pub fn compares(project: &Project) -> bool {
    project.schema.tables.values().any(|t| t.at.is_some())
}

/// What a difference is of, in the order they are shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    Migrations,
    Security,
    Tables,
    Columns,
    Policies,
    Functions,
    Buckets,
    Edges,
}

impl Group {
    pub fn icon(self) -> &'static str {
        match self {
            Group::Migrations => "code",
            Group::Security => "lock",
            Group::Tables | Group::Columns => "table",
            Group::Policies => "shield",
            Group::Functions => "function",
            Group::Buckets => "bucket",
            Group::Edges => "cloud",
        }
    }
}

/// What one of the two says of a thing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Side {
    /// It is not there.
    No,
    Yes,
    /// It is, as this.
    Says(String),
}

/// What a difference is of, to be opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Of {
    Table(Name),
    Function(Name),
    Bucket(String),
    Edge(String),
    File(Place),
    /// Something the project's files do not have.
    Nothing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Difference {
    pub group: Group,
    /// What it is of, said so that it needs no heading: a column by its
    /// table, a policy by the table it is on.
    pub title: String,
    /// What the project's files say, and what is live.
    pub here: Side,
    pub live: Side,
    /// The live one lets through what the files say it does not.
    pub grave: bool,
    pub of: Of,
}

fn side(there: bool) -> Side {
    if there { Side::Yes } else { Side::No }
}

/// A table of the live database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveTable {
    /// A view has no security of its own.
    pub view: bool,
    pub secured: bool,
    /// It holds some of the rows of another, which the database may have
    /// made by itself.
    pub part: bool,
    pub columns: Vec<LiveColumn>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveColumn {
    pub name: String,
    pub kind: String,
    /// `kind` is told whole: not told so, `varchar(20)` is `varchar`.
    pub whole: bool,
}

/// The policies of each table, by name, with what each is for ([`scope`]).
pub type LivePolicies = BTreeMap<Name, BTreeMap<String, String>>;

/// What differs between the files of `project` and `list` as it is live.
pub fn differences(list: List, project: &Project, live: &Json) -> Vec<Difference> {
    let rows = live.list().iter();
    match list {
        List::Tables => tables(project, &rows.map(live_table).collect()),
        List::Policies => policies(project, &live_policies(live, "of", "verb")),
        List::Functions => functions(project, &rows.map(name_of).collect()),
        List::Buckets => buckets(project, live),
        List::Migrations => migrations(project, live),
    }
}

fn live_table(row: &Json) -> (Name, LiveTable) {
    let columns = row.get("columns").list().iter().filter_map(|c| {
        let [name, kind] = c.list() else { return None };
        Some(LiveColumn {
            name: name.text()?.to_string(),
            kind: kind.text()?.to_string(),
            whole: true,
        })
    });
    let table = LiveTable {
        view: matches!(row.said("kind"), "v" | "m"),
        secured: *row.get("secured") == Json::Bool(true),
        part: *row.get("part") == Json::Bool(true),
        columns: columns.collect(),
    };
    (name_of(row), table)
}

/// The policies that `live` lists, the table of each under `of` and what it
/// is for under `verb`.
pub fn live_policies(live: &Json, of: &str, verb: &str) -> LivePolicies {
    let mut on = LivePolicies::new();
    for row in live.list() {
        let table = Name {
            schema: row.said("schema").into(),
            name: row.said(of).into(),
        };
        let verb = match row.said(verb) {
            "SELECT" => Some(Verb::Read),
            "INSERT" => Some(Verb::Insert),
            "UPDATE" => Some(Verb::Update),
            "DELETE" => Some(Verb::Delete),
            _ => None,
        };
        let roles = row.get("roles").list().iter().filter_map(Json::text);
        let roles: BTreeSet<String> = roles.map(String::from).collect();
        let policies = on.entry(table).or_default();
        policies.insert(row.said("name").into(), scope(verb, &roles));
    }
    on
}

/// The names of `here` and of `live` that the other has not.
fn apart<'a, T: Ord>(
    here: impl IntoIterator<Item = &'a T>,
    live: impl IntoIterator<Item = &'a T>,
) -> Vec<(&'a T, bool)> {
    let here: BTreeSet<&T> = here.into_iter().collect();
    let live: BTreeSet<&T> = live.into_iter().collect();
    let only = here.symmetric_difference(&live);
    only.map(|name| (*name, here.contains(name))).collect()
}

pub fn name_of(row: &Json) -> Name {
    Name {
        schema: row.said("schema").into(),
        name: row.said("name").into(),
    }
}

pub fn tables(project: &Project, live: &BTreeMap<Name, LiveTable>) -> Vec<Difference> {
    let schemas = schemas(project);
    let all = project.schema.tables.iter();
    let here: BTreeMap<&Name, &Table> = all
        .filter(|(name, t)| t.at.is_some() && schemas.contains(name.schema.as_str()))
        .collect();

    let mut out = Vec::new();
    for (name, is_here) in apart(here.keys().copied(), live.keys()) {
        if live.get(name).is_some_and(|t| t.part) {
            continue;
        }
        out.push(Difference {
            group: Group::Tables,
            title: name.label(),
            here: side(is_here),
            live: side(!is_here),
            grave: false,
            of: match project.schema.tables.contains_key(name) {
                true => Of::Table(name.clone()),
                false => Of::Nothing,
            },
        });
    }
    for (name, table) in here {
        let Some(live) = live.get(name) else { continue };
        if live.view || table.kind != TableKind::Table {
            continue;
        }
        let secured = match table.security {
            Security::On => Some(true),
            Security::Off => Some(false),
            Security::Unknown => None,
        };
        if secured.is_some_and(|s| s != live.secured) {
            let says = |on: bool| Side::Says(if on { "On" } else { "Off" }.into());
            out.push(Difference {
                group: Group::Security,
                title: format!("Row-level security on {}", name.label()),
                here: says(!live.secured),
                live: says(live.secured),
                grave: !live.secured,
                of: Of::Table(name.clone()),
            });
        }
        out.extend(columns(name, table, &live.columns));
    }
    out
}

fn columns(name: &Name, table: &Table, live: &[LiveColumn]) -> Vec<Difference> {
    let difference = |title: &str, here: Side, live: Side| Difference {
        group: Group::Columns,
        title: format!("{}.{title}", name.label()),
        here,
        live,
        grave: false,
        of: Of::Table(name.clone()),
    };
    let here: BTreeMap<&str, &Column> =
        table.columns.iter().map(|c| (c.name.as_str(), c)).collect();
    let mut out = Vec::new();
    for LiveColumn { name, kind, whole } in live {
        match here.get(name.as_str()) {
            None if table.more_columns => {}
            None => out.push(difference(name, Side::No, Side::Yes)),
            Some(own) if own.kind.is_empty() || same_type(&own.kind, kind, *whole) => {}
            Some(own) => {
                let says = |kind: &str| Side::Says(kind.to_string());
                out.push(difference(name, says(&own.kind), says(kind)));
            }
        }
    }
    for column in &table.columns {
        if !live.iter().any(|c| c.name == column.name) {
            out.push(difference(&column.name, Side::Yes, Side::No));
        }
    }
    out
}

/// Whether `a`, as a migration may write a type, is the type `b`. Where `b`
/// is not told `whole`, what is in its parentheses is not compared, nor a
/// type the project made, which may be told as the one it stands for.
fn same_type(a: &str, b: &str, whole: bool) -> bool {
    let (a, b) = (plain_type(a), plain_type(b));
    if whole {
        return a == b;
    }
    const KNOWN: [&str; 24] = [
        "bigint",
        "bit",
        "bit varying",
        "boolean",
        "bytea",
        "character",
        "character varying",
        "date",
        "double precision",
        "inet",
        "integer",
        "interval",
        "json",
        "jsonb",
        "numeric",
        "real",
        "smallint",
        "text",
        "time with time zone",
        "time without time zone",
        "timestamp with time zone",
        "timestamp without time zone",
        "tsvector",
        "uuid",
    ];
    let bare = |t: &str| {
        let name = t.split('(').next().unwrap_or_default().to_string();
        (name, t.ends_with("[]"))
    };
    let (a, b) = (bare(&a), bare(&b));
    a == b || !KNOWN.contains(&a.0.as_str())
}

/// The type `written` is, in PostgreSQL's own words: `int8` is `bigint`.
fn plain_type(written: &str) -> String {
    let lower = written.to_lowercase().replace('"', "");
    // What is in its parentheses, and whether it is a list of them.
    let (mut name, mut within, mut depth) = (String::new(), String::new(), 0);
    for c in lower.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ if depth > 0 => {
                if !c.is_whitespace() {
                    within.push(c);
                }
            }
            c => name.push(c),
        }
    }
    let list = name.contains('[') || name.split_whitespace().any(|w| w == "array");
    let name = name.split('[').next().unwrap_or_default();
    let words: Vec<&str> = name.split_whitespace().filter(|w| *w != "array").collect();
    let name = words.join(" ");
    // The schema of a type an extension brought is as it was installed.
    let name = name.rsplit('.').next().unwrap_or_default().trim();
    let name = match name {
        "int" | "int4" | "serial" | "serial4" => "integer",
        "int8" | "bigserial" | "serial8" => "bigint",
        "int2" | "smallserial" | "serial2" => "smallint",
        "bool" => "boolean",
        "varchar" => "character varying",
        "char" | "bpchar" => "character",
        "float" | "float8" => "double precision",
        "float4" => "real",
        "decimal" => "numeric",
        "timestamptz" => "timestamp with time zone",
        "timestamp" => "timestamp without time zone",
        "timetz" => "time with time zone",
        "time" => "time without time zone",
        "varbit" => "bit varying",
        other => other,
    };
    // `char` alone is one of them, and `numeric(10)` has no more after its
    // point.
    let within = match (name, within.as_str()) {
        ("character" | "bit", "") => "1".to_string(),
        ("numeric", digits) if !digits.is_empty() && !digits.contains(',') => {
            format!("{digits},0")
        }
        (_, digits) => digits.to_string(),
    };
    let list = if list { "[]" } else { "" };
    format!("{name}({within}){list}")
}

/// What a policy is for, in a few words.
fn scope(verb: Option<Verb>, roles: &BTreeSet<String>) -> String {
    let verb = verb.map_or("All", Verb::title);
    let roles: Vec<&str> = roles.iter().map(String::as_str).collect();
    format!("{verb} for {}", roles.join(", "))
}

pub fn policies(project: &Project, on: &LivePolicies) -> Vec<Difference> {
    let none = BTreeMap::new();
    let mut out = Vec::new();
    for (name, table) in &project.schema.tables {
        let objects = name.schema == "storage" && name.name == "objects";
        if table.at.is_none() && !objects {
            continue;
        }
        let live = on.get(name).unwrap_or(&none);
        let difference = |title: &str, here: Side, there: Side| Difference {
            group: Group::Policies,
            title: format!("“{title}” on {}", name.label()),
            here,
            live: there,
            grave: false,
            of: match table.at {
                Some(_) => Of::Table(name.clone()),
                None => Of::Nothing,
            },
        };
        for policy in table.policies.iter().filter(|p| !p.doubtful) {
            let roles = policy.roles.iter().cloned();
            let mut roles: BTreeSet<String> = roles.collect();
            if roles.is_empty() {
                roles.insert("public".into());
            }
            let said = scope(policy.verb, &roles);
            match live.get(&policy.name) {
                None => out.push(difference(&policy.name, Side::Yes, Side::No)),
                Some(there) if *there != said => {
                    let there = Side::Says(there.clone());
                    out.push(difference(&policy.name, Side::Says(said), there));
                }
                Some(_) => {}
            }
        }
        if table.more_policies {
            continue;
        }
        for policy in live.keys() {
            if !table.policies.iter().any(|p| p.name == *policy) {
                out.push(difference(policy, Side::No, Side::Yes));
            }
        }
    }
    out
}

pub fn functions(project: &Project, live: &BTreeSet<Name>) -> Vec<Difference> {
    let schemas = schemas(project);
    let here = project.schema.functions.keys();
    let here = here.filter(|n| schemas.contains(n.schema.as_str()));
    let only = apart(here, live).into_iter();
    let one = |(name, is_here): (&Name, bool)| Difference {
        group: Group::Functions,
        title: format!("{}()", name.label()),
        here: side(is_here),
        live: side(!is_here),
        grave: false,
        of: match is_here {
            true => Of::Function(name.clone()),
            false => Of::Nothing,
        },
    };
    only.map(one).collect()
}

pub fn buckets(project: &Project, live: &Json) -> Vec<Difference> {
    let open = |row: &Json| *row.get("public") == Json::Bool(true);
    let rows = live.list().iter();
    let live: BTreeMap<String, bool> = rows
        .map(|row| (row.said("name").to_string(), open(row)))
        .collect();
    let here = &project.schema.buckets;
    let made = here.iter().filter(|(_, b)| b.at.is_some());
    let difference = |name: &str, here: Side, live: Side, grave: bool| Difference {
        group: Group::Buckets,
        title: name.to_string(),
        here,
        live,
        grave,
        of: match project.schema.buckets.contains_key(name) {
            true => Of::Bucket(name.to_string()),
            false => Of::Nothing,
        },
    };
    let only = apart(made.clone().map(|(name, _)| name), live.keys());
    let mut out: Vec<Difference> = only
        .into_iter()
        .map(|(name, is_here)| difference(name, side(is_here), side(!is_here), false))
        .collect();
    for (name, bucket) in made {
        let (Some(own), Some(live)) = (bucket.public, live.get(name)) else {
            continue;
        };
        if own != *live {
            let says = |open: bool| Side::Says(if open { "Public" } else { "Private" }.into());
            out.push(difference(name, says(own), says(*live), *live));
        }
    }
    out
}

/// The migration a file is, by the number its name begins with, as the
/// database keeps it.
fn version(path: &str) -> Option<&str> {
    let name = path.rsplit('/').next()?.strip_suffix(".sql")?;
    let end = name.find(|c: char| !c.is_ascii_digit());
    let digits = &name[..end.unwrap_or(name.len())];
    (!digits.is_empty()).then_some(digits)
}

fn migrations(project: &Project, live: &Json) -> Vec<Difference> {
    let applied: BTreeSet<String> = live
        .list()
        .iter()
        .map(|row| row.said("version").to_string())
        .filter(|v| !v.is_empty())
        .collect();
    let files: BTreeMap<String, &String> = project
        .migrations
        .iter()
        .filter_map(|path| Some((version(path)?.to_string(), path)))
        .collect();
    let only = apart(files.keys(), &applied).into_iter();
    let one = |(version, is_here): (&String, bool)| {
        let path = files.get(version);
        let name = path.and_then(|p| p.rsplit('/').next());
        Difference {
            group: Group::Migrations,
            title: name.unwrap_or(version).to_string(),
            here: side(is_here),
            live: side(!is_here),
            grave: false,
            of: path.map_or(Of::Nothing, |path| {
                Of::File(Place {
                    path: path.to_string(),
                    line: 1,
                })
            }),
        }
    };
    only.map(one).collect()
}

/// The edge functions that are not deployed, or are with no code here, and
/// the ones whose requests are not checked as `config.toml` says.
pub fn edges(project: &Project, live: &Json) -> Vec<Difference> {
    let checked = |row: &Json| match row.get("verify_jwt") {
        Json::Bool(checked) => Some(*checked),
        _ => None,
    };
    let rows = live.list().iter();
    let live: BTreeMap<String, Option<bool>> = rows
        .map(|row| (row.said("slug").to_string(), checked(row)))
        .collect();
    let here: BTreeSet<&String> = project.edges.iter().map(|e| &e.name).collect();
    let difference = |name: &str, here: Side, live: Side, grave: bool| Difference {
        group: Group::Edges,
        title: name.to_string(),
        here,
        live,
        grave,
        of: match project.edges.iter().any(|e| e.name == name) {
            true => Of::Edge(name.to_string()),
            false => Of::Nothing,
        },
    };
    let only = apart(here, live.keys()).into_iter();
    let mut out: Vec<Difference> = only
        .map(|(name, is_here)| difference(name, side(is_here), side(!is_here), false))
        .collect();
    for edge in &project.edges {
        let own = edge.unverified.is_none();
        if let Some(Some(live)) = live.get(&edge.name) {
            if own != *live {
                let says = |on: bool| {
                    let words = if on { "Key Checked" } else { "Key Not Checked" };
                    Side::Says(words.into())
                };
                out.push(difference(&edge.name, says(own), says(*live), !*live));
            }
        }
    }
    out
}

/// `all` as they are shown: the grave ones first, then by what they are.
pub fn in_order(mut all: Vec<Difference>) -> Vec<Difference> {
    all.sort_by_cached_key(|d| (!d.grave, d.group, d.title.clone()));
    all
}
