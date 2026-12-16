//! A Supabase the user runs: which questions are asked of the server, and
//! what the answers say of its services and its schema. Its gateway is one
//! address for all of them — the database's own lists (`/pg/`), the API, the
//! sign-in and the storage — whether it was set up with Docker or runs on
//! this computer (`supabase start`).
//!
//! Every question is a GET, which changes nothing: the key that such a
//! server has can do everything, and there is none that only reads. What
//! only the service of supabase.com keeps — logs, usage, advice, which
//! migrations ran — is not asked for.

use std::collections::{BTreeMap, BTreeSet};

use crate::drift::{self, Difference, LiveColumn, LiveTable};
use crate::json::Json;
use crate::live::{self, Ask, OWN, Read, State, Unread};
use crate::project::Project;
use crate::rows::{self, Held, Shape};
use crate::schema::Name;

/// What is asked of the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum List {
    Tables,
    Views,
    Materialized,
    Policies,
    Functions,
    Extensions,
    Buckets,
    SignIn,
    Api,
}

impl List {
    pub const ALL: [List; 9] = [
        List::Tables,
        List::Views,
        List::Materialized,
        List::Policies,
        List::Functions,
        List::Extensions,
        List::Buckets,
        List::SignIn,
        List::Api,
    ];

    /// What of the server answers it.
    pub fn of(self) -> &'static str {
        match self {
            List::Buckets => "Storage",
            List::SignIn => "Sign-In",
            List::Api => "API",
            _ => "Database",
        }
    }

    pub fn ask(self, project: &Project) -> Ask {
        let schemas: Vec<&str> = drift::schemas(project).into_iter().collect();
        let mut schemas = schemas.join(",");
        if self == List::Policies {
            // The ones on the files of the storage are the project's too.
            schemas.push_str(",storage");
        }
        let listed = |path: &str, more: &[(&'static str, &str)]| {
            let mut query = vec![("included_schemas", schemas.clone())];
            query.extend(more.iter().map(|(k, v)| (*k, v.to_string())));
            get(path, query)
        };
        let columns = [("include_columns", "true")];
        match self {
            List::Tables => listed("/pg/tables", &columns),
            List::Views => listed("/pg/views", &[("include_columns", "false")]),
            List::Materialized => listed("/pg/materialized-views", &[("include_columns", "false")]),
            List::Policies => listed("/pg/policies", &[]),
            List::Functions => listed("/pg/functions", &[]),
            List::Extensions => get("/pg/extensions", Vec::new()),
            List::Buckets => get("/storage/v1/bucket", Vec::new()),
            List::SignIn => get("/auth/v1/health", Vec::new()),
            // Nothing of a table, or of one there is not: either says that
            // it answers.
            List::Api => {
                let made = project.schema.tables.values();
                let mut made = made.filter(|t| t.at.is_some() && t.name.schema == "public");
                let table = made.next().map_or("-", |t| t.name.name.as_str());
                get(&format!("/rest/v1/{table}"), vec![("limit", "0".into())])
            }
        }
    }
}

pub fn get(path: &str, query: Vec<(&'static str, String)>) -> Ask {
    Ask {
        to: OWN,
        path: path.to_string(),
        query,
        body: None,
    }
}

/// What the server answered to each of [`List::ALL`].
pub struct Answers(pub Vec<Read<Json>>);

impl Answers {
    pub fn get(&self, list: List) -> Option<&Read<Json>> {
        let at = List::ALL.iter().position(|l| *l == list)?;
        self.0.get(at)
    }

    fn read(&self, list: List) -> Option<&Json> {
        self.get(list)?.as_ref().ok()
    }

    /// Why nothing at all was answered, where nothing was: the server is
    /// not there, or does not take the key.
    pub fn nothing(&self) -> Option<&Unread> {
        let why: Option<Vec<&Unread>> = self.0.iter().map(|read| read.as_ref().err()).collect();
        let why = why?;
        let same = why.iter().all(|w| w == &why[0]);
        why.first().copied().filter(|_| same)
    }

    /// What was not answered, by what it was asked of, and why. What is
    /// down is said as that ([`Answers::health`]), and whether the sign-in
    /// and the API are up is all that was asked of them.
    pub fn unread(&self) -> impl Iterator<Item = (&'static str, &Unread)> {
        let all = List::ALL.into_iter().zip(&self.0);
        all.filter_map(|(list, read)| match (list, read.as_ref().err()?) {
            (_, Unread::Down(_)) | (List::SignIn | List::Api, Unread::Failed(_)) => None,
            (_, why) => Some((list.of(), why)),
        })
    }

    /// Whether all that the files are compared with was answered: with less,
    /// how many differences there are is not known.
    pub fn compared(&self) -> bool {
        let apart = [List::SignIn, List::Api];
        let mut all = List::ALL.into_iter().zip(&self.0);
        all.all(|(list, read)| read.is_ok() || apart.contains(&list))
    }

    /// Whether each service is up.
    pub fn health(&self) -> Vec<(&'static str, State)> {
        let services = [List::Tables, List::Api, List::SignIn, List::Buckets];
        let state = |list| match self.get(list)? {
            // What says no is there to say it.
            Err(Unread::Down(why)) => Some(State::Down(why.clone())),
            _ => Some(State::Up),
        };
        let all = services.into_iter();
        all.filter_map(|list| Some((list.of(), state(list)?)))
            .collect()
    }

    /// How much is in each table, the fullest first; none where it was not
    /// told.
    pub fn held(&self) -> Option<Vec<Held>> {
        let tables = self.read(List::Tables)?.list().iter();
        let all = tables.map(|row| Held::read(row, "live_rows_estimate"));
        Some(rows::fullest(all.collect()))
    }

    /// What differs between the files of `project` and the server's
    /// database, as far as it was told.
    pub fn differences(&self, project: &Project) -> Vec<Difference> {
        let mut out = Vec::new();
        if let (Some(tables), Some(views), Some(materialized)) = (
            self.read(List::Tables),
            self.read(List::Views),
            self.read(List::Materialized),
        ) {
            let tables = tables.list().iter().map(|row| table(row, false));
            let views = views.list().iter().chain(materialized.list());
            let mut all: BTreeMap<Name, LiveTable> =
                tables.chain(views.map(|row| table(row, true))).collect();
            // PostGIS and the query statistics bring tables of their own.
            all.retain(|name, _| !BROUGHT.contains(&name.name.as_str()));
            parts(&mut all);
            out.extend(drift::tables(project, &all));
        }
        if let Some(policies) = self.read(List::Policies) {
            let live = drift::live_policies(policies, "table", "command");
            out.extend(drift::policies(project, &live));
        }
        if let (Some(functions), Some(extensions)) =
            (self.read(List::Functions), self.read(List::Extensions))
        {
            // Which are an extension's is not told: those written in C are,
            // and any that no file makes may be, where one is installed.
            let own = |row: &&Json| !matches!(row.said("language"), "c" | "internal");
            let live = functions.list().iter().filter(own).map(drift::name_of);
            let installed = extensions.list().iter();
            let installed = installed.filter(|e| *e.get("installed_version") != Json::Null);
            let shared: BTreeSet<&str> = installed.map(|e| e.said("schema")).collect();
            let known = |name: &Name| {
                let here = project.schema.functions.contains_key(name);
                here || !shared.contains(name.schema.as_str())
            };
            let live: BTreeSet<Name> = live.filter(known).collect();
            out.extend(drift::functions(project, &live));
        }
        if let Some(buckets) = self.read(List::Buckets) {
            out.extend(drift::buckets(project, buckets));
        }
        drift::in_order(out)
    }
}

/// What the usual extensions make among the project's own tables.
const BROUGHT: [&str; 5] = [
    "spatial_ref_sys",
    "geography_columns",
    "geometry_columns",
    "pg_stat_statements",
    "pg_stat_statements_info",
];

/// Mark the tables of `all` that are parts of another, which the server
/// does not say: named after it, with its very columns.
fn parts(all: &mut BTreeMap<Name, LiveTable>) {
    let whole: Vec<(Name, Vec<LiveColumn>)> = all
        .iter()
        .map(|(name, t)| (name.clone(), t.columns.clone()))
        .collect();
    for (name, table) in all.iter_mut().filter(|(_, t)| !t.view) {
        table.part = whole.iter().any(|(of, columns)| {
            let rest = name.name.strip_prefix(of.name.as_str());
            let after = rest.is_some_and(|rest| rest.starts_with("_"));
            after && of.schema == name.schema && *columns == table.columns
        });
    }
}

fn table(row: &Json, view: bool) -> (Name, LiveTable) {
    let column = |c: &Json| {
        // A list is told by the type in it, as `_int4`; one the project or
        // an extension made, by its name.
        let kind = match c.said("data_type") {
            "ARRAY" => format!("{}[]", c.said("format").trim_start_matches('_')),
            "USER-DEFINED" => c.said("format").to_string(),
            known => known.to_string(),
        };
        LiveColumn {
            name: c.said("name").to_string(),
            kind,
            whole: false,
        }
    };
    let table = LiveTable {
        view,
        secured: *row.get("rls_enabled") == Json::Bool(true),
        part: false,
        columns: row.get("columns").list().iter().map(column).collect(),
    };
    (drift::name_of(row), table)
}

/// Where the server's own pages are: at its address, but for one on this
/// computer started by `supabase start`, which serves them at a port of
/// their own.
pub fn studio(address: &str) -> String {
    match address.strip_suffix(":54321") {
        Some(host) => format!("{host}:54323"),
        None => address.to_string(),
    }
}

/// The server as its user knows it: `localhost:8000`.
pub fn name(address: &str) -> &str {
    let name = address.split_once("://").map(|(_, name)| name);
    name.unwrap_or(address)
}

/// The schema whose tables the server's API answers with no more said.
pub const SERVED: &str = "public";

/// The questions for the shape of `name`, whichever kind of table it is.
pub fn shape(name: &Name) -> Vec<Ask> {
    let kinds = ["/pg/tables", "/pg/views", "/pg/materialized-views"];
    let ask = |path| {
        let query = vec![
            ("included_schemas", name.schema.clone()),
            ("include_columns", "true".into()),
        ];
        get(path, query)
    };
    kinds.into_iter().map(ask).collect()
}

/// The shape their answers say; none where there is no such table.
pub fn read_shape(name: &Name, answers: &[Read<Json>]) -> Option<Shape> {
    let answers = answers.iter().filter_map(|read| read.as_ref().ok());
    let mut rows = answers.flat_map(Json::list);
    let row = rows.find(|row| drift::name_of(row) == *name)?;
    let names = |key: &str| {
        let all = row.get(key).list().iter().map(|c| c.said("name"));
        all.map(String::from).collect::<Vec<String>>()
    };
    let columns = names("columns");
    (!columns.is_empty()).then(|| Shape {
        name: name.clone(),
        columns,
        key: names("primary_keys"),
        about: row.get("live_rows_estimate").count().filter(|n| *n > 0),
    })
}

/// The question for a page of rows of `shape` past the first `past`, as
/// [`Shape::page`] is.
pub fn page(shape: &Shape, past: u64) -> Ask {
    let across = shape.across();
    let key = shape.key.iter().filter(|k| !across.contains(k));
    let columns: Vec<String> = across
        .iter()
        .copied()
        .chain(key)
        .map(|c| named(c))
        .collect();
    let mut query = vec![
        ("select", columns.join(",")),
        ("limit", (rows::PAGE + 1).to_string()),
        ("offset", past.to_string()),
    ];
    let order: Vec<String> = shape
        .key
        .iter()
        .map(|k| format!("{}.desc", named(k)))
        .collect();
    if !order.is_empty() {
        query.push(("order", order.join(",")));
    }
    get(&format!("/rest/v1/{}", shape.name.name), query)
}

/// The question for the one row of `shape` whose key is `key`.
pub fn row(shape: &Shape, key: &[String]) -> Ask {
    let of = shape.key.iter().zip(key);
    let of: Vec<String> = of
        .map(|(column, is)| format!("{}.eq.{}", named(column), quoted(is)))
        .collect();
    // Said together, as no column is named: one called `limit` is no other.
    let query = vec![
        ("and", format!("({})", of.join(","))),
        ("limit", "1".into()),
    ];
    get(&format!("/rest/v1/{}", shape.name.name), query)
}

/// `name` as the API takes a column's: in quotes where it is more than
/// letters, digits and `_`.
fn named(name: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '_';
    match name.chars().all(plain) {
        true => name.to_string(),
        false => quoted(name),
    }
}

fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// What a server that answers nothing says: why, in a line.
pub fn unreachable(address: &str, why: &str) -> String {
    live::cut(
        &format!("{} could not be reached: {why}", name(address)),
        200,
    )
}
