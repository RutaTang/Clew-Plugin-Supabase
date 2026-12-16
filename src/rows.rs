//! The live tables, how much is in each, and their rows: what is asked of
//! the database for a few of them, or for one whole. Read only, by a role
//! that may do no more; nothing is kept. Nothing here sends or shows
//! anything.

use crate::drift::{self, identifier, literal};
use crate::json::Json;
use crate::live::Ask;
use crate::project::Project;
use crate::schema::Name;

/// How many rows a page has.
pub const PAGE: u64 = 50;
/// How many columns there is room for side by side: the rest are on the
/// row's own page.
pub const ACROSS: usize = 8;
/// How much of a value is asked for: in a table, and on a row's page. A
/// file kept in a column is not fetched whole for the line that is shown.
const CELL: usize = 120;
const WHOLE: usize = 4000;

/// How much is in a live table, as the database last counted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    pub name: Name,
    pub rows: u64,
    pub bytes: u64,
}

impl Held {
    /// What `row` says: how many rows under `rows`.
    pub fn read(row: &Json, rows: &str) -> Held {
        Held {
            name: drift::name_of(row),
            rows: row.get(rows).count().unwrap_or(0),
            bytes: row.get("bytes").count().unwrap_or(0),
        }
    }
}

/// The question for how much each table of `project` holds.
pub fn held(reference: &str, project: &Project) -> Ask {
    let schemas = drift::schemas(project).into_iter().map(literal);
    let schemas: Vec<String> = schemas.collect();
    let sql = format!(
        "select n.nspname::text as schema, c.relname::text as name, \
         coalesce(nullif(pg_catalog.pg_stat_get_live_tuples(c.oid), 0), \
         greatest(c.reltuples::bigint, 0)) as rows, \
         pg_catalog.pg_total_relation_size(c.oid) as bytes \
         from pg_catalog.pg_class c \
         join pg_catalog.pg_namespace n on n.oid = c.relnamespace \
         where n.nspname in ({}) and c.relkind in ('r', 'p') \
         and not c.relispartition order by 1, 2",
        schemas.join(", ")
    );
    drift::query(reference, &sql)
}

/// What it answers, the fullest first.
pub fn read_held(live: &Json) -> Vec<Held> {
    let rows = live.list().iter();
    fullest(rows.map(|row| Held::read(row, "rows")).collect())
}

pub fn fullest(mut all: Vec<Held>) -> Vec<Held> {
    all.sort_by_cached_key(|h| (std::cmp::Reverse((h.rows, h.bytes)), h.name.clone()));
    all
}

/// A table as it is live.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shape {
    pub name: Name,
    pub columns: Vec<String>,
    /// The columns of its primary key, in order.
    pub key: Vec<String>,
    /// How many rows it has, as the database last counted.
    pub about: Option<u64>,
}

/// The question for the shape of `name`.
pub fn shape(reference: &str, name: &Name) -> Ask {
    let sql = format!(
        "select c.reltuples::bigint as about, \
         (select json_agg(a.attname::text order by a.attnum) \
         from pg_catalog.pg_attribute a where a.attrelid = c.oid \
         and a.attnum > 0 and not a.attisdropped) as columns, \
         (select json_agg(a.attname::text order by array_position(i.indkey::int2[], a.attnum)) \
         from pg_catalog.pg_index i join pg_catalog.pg_attribute a \
         on a.attrelid = i.indrelid and a.attnum = any(i.indkey) \
         where i.indrelid = c.oid and i.indisprimary) as key \
         from pg_catalog.pg_class c \
         join pg_catalog.pg_namespace n on n.oid = c.relnamespace \
         where n.nspname = {} and c.relname = {} and c.relkind in ('r', 'p', 'f', 'v', 'm')",
        literal(&name.schema),
        literal(&name.name)
    );
    drift::query(reference, &sql)
}

/// The shape its answer says; none where there is no such table.
pub fn read_shape(name: &Name, live: &Json) -> Option<Shape> {
    let row = live.list().first()?;
    let names = |key: &str| {
        let all = row.get(key).list().iter().filter_map(Json::text);
        all.map(String::from).collect::<Vec<String>>()
    };
    let columns = names("columns");
    (!columns.is_empty()).then(|| Shape {
        name: name.clone(),
        columns,
        key: names("key"),
        // Below nothing where it never was counted.
        about: row.get("about").count().filter(|n| *n > 0),
    })
}

/// What is picked of a row: each column's value as a text, no more than
/// `longest` of it, named by its place.
fn picked(columns: &[&String], longest: usize) -> String {
    let one = |(n, column): (usize, &&String)| {
        format!("left({}::text, {longest}) as c{n}", identifier(column))
    };
    let all: Vec<String> = columns.iter().enumerate().map(one).collect();
    all.join(", ")
}

impl Shape {
    /// The columns shown side by side: all of them where a row cannot be
    /// opened, having no key to find it by.
    pub fn across(&self) -> Vec<&String> {
        if self.key.is_empty() || self.columns.len() <= ACROSS {
            return self.columns.iter().collect();
        }
        // The key first: it is what a row is known by.
        let rest = self.columns.iter().filter(|c| !self.key.contains(c));
        self.key.iter().chain(rest).take(ACROSS).collect()
    }

    fn table(&self) -> String {
        let Name { schema, name } = &self.name;
        format!("{}.{}", identifier(schema), identifier(name))
    }

    /// The question for a page of rows past the first `past`, with one more
    /// to tell whether there are more: the latest first where the key is a
    /// number that counts up.
    pub fn page(&self, reference: &str, past: u64) -> Ask {
        let key: Vec<String> = self.key.iter().map(|k| identifier(k)).collect();
        let order = match key.is_empty() {
            true => String::new(),
            false => format!(" order by {} desc", key.join(" desc, ")),
        };
        // The key whole, beside what is shown: a row is opened by it.
        let whole = self.key.iter().enumerate();
        let whole: String = whole
            .map(|(n, k)| format!(", {}::text as k{n}", identifier(k)))
            .collect();
        let sql = format!(
            "select {}{whole} from {}{order} limit {} offset {past}",
            picked(&self.across(), CELL + 1),
            self.table(),
            PAGE + 1,
        );
        drift::query(reference, &sql)
    }

    /// The question for the one row whose key is `key`.
    pub fn row(&self, reference: &str, key: &[String]) -> Ask {
        // The value is read as what the column is, not the column as a text:
        // that would be every row of it, with the key's index of no use.
        let is = |(column, value): (&String, &String)| {
            format!("{} = {}", identifier(column), literal(value))
        };
        let is: Vec<String> = self.key.iter().zip(key).map(is).collect();
        let all: Vec<&String> = self.columns.iter().collect();
        let sql = format!(
            "select {} from {} where {} limit 1",
            picked(&all, WHOLE + 1),
            self.table(),
            is.join(" and ")
        );
        drift::query(reference, &sql)
    }
}

/// [`read_page`], and [`read_row`], of rows that name their columns, as the
/// API of a server of the user's own does.
pub fn read_page_of(shape: &Shape, live: &Json) -> Vec<(Vec<Value>, Vec<String>)> {
    let across = shape.across();
    let one = |row: &Json| {
        let shown = across.iter().map(|c| value(row.get(c), CELL).map(flat));
        let key = shape.key.iter().map(|k| row.get(k).words());
        (shown.collect(), key.collect())
    };
    live.list().iter().map(one).collect()
}

pub fn read_row_of(live: &Json) -> Option<Vec<(String, Value)>> {
    let row = live.list().first()?.pairs().iter();
    Some(
        row.map(|(name, v)| (name.clone(), value(v, WHOLE)))
            .collect(),
    )
}

/// `value` in words, no more than `longest` of them.
fn value(value: &Json, longest: usize) -> Value {
    match value {
        Json::Null => None,
        value => Some(crate::live::cut(&value.words(), longest)),
    }
}

/// `value` as it is shown among others, where it is to be told from them
/// and no more: the row's own page has it whole. An id nobody reads is its
/// first letters, and a time is to the minute.
pub fn glance(value: &str) -> String {
    const WORDS: usize = 60;
    let bytes = value.as_bytes();
    let shaped = |shape: &str| {
        bytes.len() >= shape.len()
            && shape.bytes().zip(bytes).all(|(s, b)| match s {
                b'x' => b.is_ascii_hexdigit(),
                b'0' => b.is_ascii_digit(),
                b' ' => matches!(b, b' ' | b'T'),
                s => s == *b,
            })
    };
    if bytes.len() == 36 && shaped("xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx") {
        return format!("{}…", &value[..8]);
    }
    if bytes.len() <= 35 && shaped("0000-00-00 00:00:00") {
        return format!("{} {}", &value[..10], &value[11..16]);
    }
    crate::live::cut(value, WORDS)
}

/// `words` in one line, whatever is in them.
fn flat(words: String) -> String {
    words.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A value of a row: none where it is `NULL`.
pub type Value = Option<String>;

/// The values of `row` at `columns` places, each no longer than `longest`.
fn values(row: &Json, columns: usize, longest: usize) -> Vec<Value> {
    let one = |n: usize| value(row.get(&format!("c{n}")), longest);
    (0..columns).map(one).collect()
}

/// A page's rows: the values shown, and the key each is opened by.
pub fn read_page(shape: &Shape, live: &Json) -> Vec<(Vec<Value>, Vec<String>)> {
    let across = shape.across().len();
    let one = |row: &Json| {
        let shown = values(row, across, CELL);
        let shown = shown.into_iter().map(|v| v.map(flat)).collect();
        let key = (0..shape.key.len()).map(|n| row.said(&format!("k{n}")).to_string());
        (shown, key.collect())
    };
    live.list().iter().map(one).collect()
}

/// A row whole, each column with its value; none where it is gone.
pub fn read_row(shape: &Shape, live: &Json) -> Option<Vec<(String, Value)>> {
    let row = live.list().first()?;
    let values = values(row, shape.columns.len(), WHOLE);
    Some(shape.columns.iter().cloned().zip(values).collect())
}

/// `key` as one text, for the action that opens its row, and read back.
pub fn key_said(key: &[String]) -> String {
    Json::List(key.iter().cloned().map(Json::Text).collect()).written()
}

pub fn key_of(said: &str) -> Vec<String> {
    let key = Json::read(said).unwrap_or(Json::Null);
    let key = key.list().iter().filter_map(Json::text);
    key.map(String::from).collect()
}
