//! The database a project's migrations leave: its tables and views with
//! their policies and who was granted what, its functions and its storage
//! buckets. The migrations are replayed in order, so a policy dropped later
//! is gone and one changed later is as it was changed.
//!
//! What cannot be read for sure — a statement put together while the
//! migration runs — is kept as not known, never guessed.

use std::collections::{BTreeMap, BTreeSet};

use crate::lex::{self, Kind, Token};

/// Where something is said: a file of the project, and the line in it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Place {
    pub path: String,
    pub line: u32,
}

/// Who asks: someone not signed in (`anon`), or signed in
/// (`authenticated`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Who {
    Anon,
    User,
}

impl Who {
    pub const BOTH: [Who; 2] = [Who::Anon, Who::User];

    pub fn role(self) -> &'static str {
        match self {
            Who::Anon => "anon",
            Who::User => "authenticated",
        }
    }
}

/// What can be done to a table's rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verb {
    Read,
    Insert,
    Update,
    Delete,
}

impl Verb {
    pub const ALL: [Verb; 4] = [Verb::Read, Verb::Insert, Verb::Update, Verb::Delete];

    pub fn title(self) -> &'static str {
        match self {
            Verb::Read => "Read",
            Verb::Insert => "Insert",
            Verb::Update => "Update",
            Verb::Delete => "Delete",
        }
    }

    fn of_sql(word: &str) -> Option<Verb> {
        Some(match word.to_ascii_lowercase().as_str() {
            "select" => Verb::Read,
            "insert" => Verb::Insert,
            "update" => Verb::Update,
            "delete" => Verb::Delete,
            _ => return None,
        })
    }
}

/// A name in a schema: `public.invoices`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Name {
    pub schema: String,
    pub name: String,
}

impl Name {
    /// As it is written for a reader: `public` goes without saying.
    pub fn label(&self) -> String {
        match self.schema.as_str() {
            "public" => self.name.clone(),
            schema => format!("{schema}.{}", self.name),
        }
    }

    /// The name `label` wrote.
    pub fn of_label(label: &str) -> Name {
        let (schema, name) = label.split_once('.').unwrap_or(("public", label));
        Name {
            schema: schema.into(),
            name: name.into(),
        }
    }
}

/// Whether a table's row-level security is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Security {
    Off,
    On,
    /// A migration may turn it on in a way that cannot be read.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableKind {
    Table,
    View,
    Materialized,
}

#[derive(Debug, Clone)]
pub struct Policy {
    pub name: String,
    /// What it is for; none for all four.
    pub verb: Option<Verb>,
    /// The roles it is for, `public` being every one.
    pub roles: Vec<String>,
    pub using: Option<Vec<Token>>,
    pub check: Option<Vec<Token>>,
    /// Narrows what the others allow, rather than allowing more.
    pub restrictive: bool,
    /// A migration may have dropped or changed it in a way that cannot be
    /// read.
    pub doubtful: bool,
    pub at: Place,
}

impl Policy {
    /// What it asks of a row, as it is written.
    pub fn rule(&self) -> String {
        let written = |t: &Vec<Token>| lex::written(t);
        match (self.using.as_ref(), self.check.as_ref()) {
            (Some(using), Some(check)) if using != check => {
                format!("{}; new rows: {}", written(using), written(check))
            }
            (Some(one), _) | (None, Some(one)) => written(one),
            (None, None) => "false".into(),
        }
    }

    pub fn is_for(&self, who: Who) -> bool {
        self.roles.is_empty() || self.roles.iter().any(|r| r == "public" || r == who.role())
    }
}

/// What each of the two roles may do at all, before any policy, and what
/// everyone may (`PUBLIC`): a set of [`Verb`]s each. They are apart, since
/// taking it from everyone leaves a role what it was given by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Grants([u8; 3]);

impl Grants {
    const ALL: Grants = Grants([15, 15, 0]);

    pub fn allows(self, who: Who, verb: Verb) -> bool {
        (self.0[who as usize] | self.0[2]) & (1 << verb as u8) != 0
    }

    fn change(&mut self, give: bool, roles: &[String], verbs: u8) {
        for (held, role) in self.0.iter_mut().zip(["anon", "authenticated", "public"]) {
            if roles.iter().any(|r| r == role) {
                match give {
                    true => *held |= verbs,
                    false => *held &= !verbs,
                }
            }
        }
    }

    /// What either of the two lets through.
    fn with(self, other: Grants) -> Grants {
        let [a, b, c] = self.0;
        let [d, e, f] = other.0;
        Grants([a | d, b | e, c | f])
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    pub name: String,
    /// Its type, as it is written.
    pub kind: String,
    /// Part of the primary key.
    pub key: bool,
    /// The table its values are of.
    pub refers: Option<Name>,
}

#[derive(Debug, Clone)]
pub struct Table {
    pub name: Name,
    pub kind: TableKind,
    pub columns: Vec<Column>,
    /// It has more columns than those: another table's, or ones no
    /// migration adds.
    pub more_columns: bool,
    /// Where it is made; none for one no migration makes.
    pub at: Option<Place>,
    pub security: Security,
    pub policies: Vec<Policy>,
    /// A migration makes policies in a way that cannot be read.
    pub more_policies: bool,
    pub grants: Grants,
    /// A migration may have granted more, or taken some of it back, in a
    /// way that cannot be read.
    pub given: bool,
    pub taken: bool,
    /// A view that asks as whoever reads it (`security_invoker`), not as
    /// its owner.
    pub invoker: bool,
    /// What a view reads.
    pub reads: Vec<Name>,
}

#[derive(Debug, Clone)]
pub struct Function {
    pub name: Name,
    pub at: Place,
    /// Runs as its owner, past every policy.
    pub definer: bool,
    /// A trigger's: nobody calls it.
    pub trigger: bool,
    /// Its parameters' names, in order.
    pub params: Vec<String>,
    /// Their types, which tell two functions of one name apart.
    takes: Vec<String>,
    /// There is another of its name: a call does not say which it is.
    shared: bool,
    /// Answers null where it is given one, without being run.
    pub strict: bool,
    /// What it answers, where it is one query written in SQL.
    pub query: Option<Vec<Token>>,
    body: String,
}

impl Function {
    /// The tables its body names, and what it does to each. A name may be
    /// another thing's: it is for who asks to know the tables.
    pub fn touches(&self) -> Vec<(Name, Verb)> {
        let tokens = lex::tokens(&self.body, 1);
        let mut out: Vec<(Name, Verb)> = Vec::new();
        let mut add = |name: Name, verb: Verb| {
            if !out.contains(&(name.clone(), verb)) {
                out.push((name, verb));
            }
        };
        for (i, token) in tokens.iter().enumerate() {
            let mut r = Reader {
                t: &tokens,
                i: i + 1,
            };
            if token.is_word("insert") && r.take("into") {
                if let Some(name) = r.full_name("public") {
                    add(name, Verb::Insert);
                }
            } else if token.is_word("delete") && r.take("from") {
                r.take("only");
                if let Some(name) = r.full_name("public") {
                    add(name, Verb::Delete);
                }
            } else if token.is_word("update") {
                r.take("only");
                // Not a lock's `FOR UPDATE`, nor what `ON CONFLICT` does.
                let name = r.full_name("public").filter(|name| name.name != "set");
                r.take("as");
                let set = r.take("set") || {
                    r.i += 1;
                    r.take("set")
                };
                if let (Some(name), true) = (name, set) {
                    add(name, Verb::Update);
                }
            }
        }
        // `DELETE FROM` reads nothing.
        let reading: Vec<Token> = (0..tokens.len())
            .filter(|i| !(tokens[*i].is_word("from") && *i > 0 && tokens[i - 1].is_word("delete")))
            .map(|i| tokens[i].clone())
            .collect();
        for name in read_tables(&reading, "public") {
            add(name, Verb::Read);
        }
        out.sort_by_key(|(name, verb)| (name.clone(), *verb as u8));
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bucket {
    pub name: String,
    pub public: Option<bool>,
    pub at: Option<Place>,
}

#[derive(Debug, Clone)]
pub struct Schema {
    pub tables: BTreeMap<Name, Table>,
    pub functions: BTreeMap<Name, Function>,
    pub buckets: BTreeMap<String, Bucket>,
    /// What a table made now is granted, as a migration set it (`ALTER
    /// DEFAULT PRIVILEGES`), by the schema it is made in; under no name,
    /// in every one.
    defaults: BTreeMap<String, Grants>,
    /// The schema a name without one is made in.
    path: String,
    /// Tables have their row-level security turned on as they are made, by
    /// an event trigger.
    secures_itself: bool,
    /// When the project's first migration was written (`20260530…`).
    began: Option<u64>,
    /// When the migration being read was.
    now: Option<u64>,
    /// What the statement before may have done to every table, as it ran.
    doubted: Option<[bool; 6]>,
}

/// From when a new Supabase project does not expose its tables unless they
/// are granted, and from when no project does
/// (supabase.com/changelog/45329).
const NEW_PROJECTS: u64 = 2026_05_30;
const EVERY_PROJECT: u64 = 2026_10_30;

impl Default for Schema {
    fn default() -> Self {
        Schema {
            tables: BTreeMap::new(),
            functions: BTreeMap::new(),
            buckets: BTreeMap::new(),
            defaults: BTreeMap::new(),
            path: "public".into(),
            secures_itself: false,
            began: None,
            now: None,
            doubted: None,
        }
    }
}

/// The tokens of a statement, read from the left.
struct Reader<'a> {
    t: &'a [Token],
    i: usize,
}

impl<'a> Reader<'a> {
    fn peek(&self) -> Option<&'a Token> {
        self.t.get(self.i)
    }

    /// Step over `words`, if they come next.
    fn take(&mut self, words: &str) -> bool {
        let mut i = self.i;
        for word in words.split(' ') {
            if !self.t.get(i).is_some_and(|t| t.is_word(word)) {
                return false;
            }
            i += 1;
        }
        self.i = i;
        true
    }

    /// Step over the first of `words` that comes next, again and again.
    fn take_any(&mut self, words: &[&str]) {
        while words.iter().any(|w| self.take(w)) {}
    }

    fn mark(&mut self, mark: &str) -> bool {
        let found = self.peek().is_some_and(|t| t.is_mark(mark));
        self.i += found as usize;
        found
    }

    /// A name with no schema: a role's, a policy's.
    fn name(&mut self) -> Option<String> {
        let name = self.peek()?.name()?;
        self.i += 1;
        Some(name)
    }

    /// A name that may have a schema; `db.schema.name` loses its `db`.
    fn full_name(&mut self, path: &str) -> Option<Name> {
        let mut parts = vec![self.name()?];
        while self.peek().is_some_and(|t| t.is_mark(".")) {
            self.i += 1;
            parts.push(self.name()?);
        }
        let name = parts.pop()?;
        let schema = parts.pop().unwrap_or_else(|| path.to_string());
        Some(Name { schema, name })
    }

    /// What stands in the parentheses that come next.
    fn group(&mut self) -> Option<&'a [Token]> {
        if !self.peek()?.is_mark("(") {
            return None;
        }
        let end = lex::group_end(self.t, self.i);
        let inner = &self.t[self.i + 1..(end - 1).max(self.i + 1)];
        self.i = end;
        Some(inner)
    }

    /// Names separated by commas.
    fn names(&mut self, path: &str) -> Vec<Name> {
        let mut out = Vec::new();
        while let Some(name) = self.full_name(path) {
            out.push(name);
            // A function's arguments are no part of its name.
            self.group();
            if !self.mark(",") {
                break;
            }
        }
        out
    }

    fn roles(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        loop {
            self.take("group");
            match self.name() {
                Some(role) => out.push(role),
                None => break,
            }
            if !self.mark(",") {
                break;
            }
        }
        out
    }
}

impl Schema {
    /// Run the migration `sql`, the file `path`. One named with the time
    /// it was made says which defaults its tables had.
    pub fn run(&mut self, path: &str, sql: &str) {
        let file = path.rsplit('/').next().unwrap_or(path);
        let day = file.get(..8).and_then(|d| d.parse::<u64>().ok());
        self.now = day.filter(|d| (2019_01_01..=2099_12_31).contains(d));
        self.began = self.began.or(self.now);
        self.path = "public".into();
        self.run_tokens(path, &lex::tokens(sql, 1));
        self.path = "public".into();
    }

    fn run_tokens(&mut self, path: &str, tokens: &[Token]) {
        for statement in lex::statements(tokens) {
            self.statement(path, statement);
        }
    }

    fn statement(&mut self, path: &str, t: &[Token]) {
        let at = Place {
            path: path.to_string(),
            line: t[0].line,
        };
        let mut r = Reader { t, i: 0 };
        if !t[0].is_word("do") {
            self.doubted = None;
        }
        if r.take("create") {
            self.create(r, at);
        } else if r.take("alter") {
            self.alter(r, at);
        } else if r.take("drop") {
            self.drop(r);
        } else if r.take("grant") {
            self.grant(r, true);
        } else if r.take("revoke") {
            // Without the right to pass it on, what was granted stays.
            if !r.take("grant option for") {
                self.grant(r, false);
            }
        } else if r.take("do") {
            if let Some(body) = t.iter().find(|t| t.kind == Kind::Body) {
                self.block(path, body);
            }
        } else if r.take("set") {
            r.take_any(&["local", "session"]);
            if r.take("search_path") {
                let names = r.t[r.i + 1..].iter().filter_map(|t| match t.kind {
                    Kind::Text => Some(t.text.clone()),
                    _ => t.name(),
                });
                // The role's own schema is not there. A dump clears the
                // path, and then writes every schema out.
                let mut names = names.filter(|s| !["", "$user", "default"].contains(&s.as_str()));
                self.path = names.next().unwrap_or_else(|| "public".into());
            }
        } else if r.take("insert into") {
            self.insert(r, at);
        } else if r.take("update") {
            self.update_bucket(r);
        }
    }

    /// A `DO` block's own statements, past the words of the block's
    /// language before each. One it puts together as it runs is read where
    /// all it is put together of is written; else what it may have done is
    /// not known.
    fn block(&mut self, path: &str, body: &Token) {
        const STARTS: [&str; 6] = ["create", "alter", "drop", "grant", "revoke", "insert"];
        const BEFORE: [&str; 5] = ["begin", "then", "else", "loop", "declare"];
        let tokens = lex::tokens(&body.text, body.line);
        let loops = loops(&tokens);
        // The loops begun, and of them the ones around where it is.
        let (mut begun, mut around) = (0, Vec::new());
        let mut outside = None;
        let mut from = 0;
        for statement in lex::statements(&tokens) {
            // Where it is in the block: the statements come in order.
            let first = &statement[0];
            while !std::ptr::eq(&tokens[from], first) {
                from += 1;
            }
            if let Some(i) = statement.iter().position(|t| t.is_word("execute")) {
                let run = &statement[i + 1..];
                let here = from + i;
                while loops.get(begun).is_some_and(|l| l.holds.start <= here) {
                    around.push(&loops[begun]);
                    begun += 1;
                }
                around.retain(|l| l.holds.contains(&here));
                let once = || Some(vec![put_together(run, "", "")?]);
                let each = |l: &&Loop| -> Option<Vec<String>> {
                    let values = l.values.as_ref()?.iter();
                    values.map(|v| put_together(run, &l.name, v)).collect()
                };
                // One that asks what it is at does not run it for each.
                let made = match around.iter().any(|l| l.picks) {
                    true => None,
                    false => around.iter().rev().find_map(each).or_else(once),
                };
                match made {
                    Some(made) => made
                        .iter()
                        .for_each(|sql| self.run_tokens(path, &lex::tokens(sql, first.line))),
                    None if around.is_empty() => {
                        let names = outside.get_or_insert_with(|| Names::outside(&tokens, &loops));
                        self.unread(run, &[names]);
                    }
                    None => {
                        let names: Vec<&Names> = around.iter().map(|l| &l.names).collect();
                        self.unread(run, &names);
                    }
                }
                continue;
            }
            let start = (0..statement.len()).find(|&i| {
                STARTS.iter().any(|w| statement[i].is_word(w))
                    && (i == 0 || BEFORE.iter().any(|w| statement[i - 1].is_word(w)))
            });
            if let Some(start) = start {
                self.statement(path, &statement[start..]);
            }
        }
    }

    /// `run` is put together as its block runs, of tables that `names` may
    /// tell: what it may have changed of them is not known.
    fn unread(&mut self, run: &[Token], names: &[&Names]) {
        let listed: BTreeSet<&str> = names.iter().flat_map(|n| &n.said).map(|s| &**s).collect();
        let listed: Vec<Name> = match listed.is_empty() || names.iter().any(|n| n.but) {
            true => Vec::new(),
            false => {
                let tables = self.tables.keys();
                tables
                    .filter(|n| {
                        listed.contains(n.name.as_str()) || listed.contains(n.label().as_str())
                    })
                    .cloned()
                    .collect()
            }
        };
        let strings = run
            .iter()
            .filter(|t| matches!(t.kind, Kind::Text | Kind::Body));
        for said in strings.map(|t| lex::tokens(&t.text, t.line)) {
            let says = |words: &str| {
                let words: Vec<&str> = words.split(' ').collect();
                said.windows(words.len())
                    .any(|w| w.iter().zip(&words).all(|(t, word)| t.is_word(word)))
            };
            const OTHER: [&str; 8] = [
                "on schema",
                "on function",
                "on sequence",
                "on routine",
                "on type",
                "functions",
                "sequences",
                "routines",
            ];
            let other = OTHER.iter().any(|w| says(w));
            let on = says("enable row level security");
            let off = says("disable row level security");
            let more = says("create policy");
            let fewer = says("drop policy") || says("alter policy");
            let given = says("grant") && !other;
            let taken = says("revoke") && !other;
            let may = [on, off, more, fewer, given, taken];
            if !may.contains(&true) {
                continue;
            }
            let doubt = |table: &mut Table| {
                table.security = match table.security {
                    Security::Off if on => Security::Unknown,
                    Security::On if off => Security::Unknown,
                    security => security,
                };
                table.more_policies |= more;
                if fewer {
                    table.policies.iter_mut().for_each(|p| p.doubtful = true);
                }
                table.given |= given;
                table.taken |= taken;
            };
            // The table it names itself: `drop policy %I on posts`.
            let named = said.iter().position(|t| t.is_word("on"));
            let named = named.and_then(|i| {
                let mut r = Reader { t: &said, i: i + 1 };
                let name = r.full_name(&self.path)?;
                let more = r.peek().is_some_and(|t| t.is_mark("%"));
                let set = name.name == "all" || more;
                (!set).then(|| self.key(&name)).flatten()
            });
            if let Some(one) = named {
                doubt(self.tables.get_mut(&one).expect("its own key"));
            } else if listed.is_empty() {
                // Said already, with nothing else between.
                if self.doubted.replace(may) != Some(may) {
                    self.tables.values_mut().for_each(doubt);
                }
            } else {
                let of = listed.iter();
                of.for_each(|name| doubt(self.tables.get_mut(name).expect("one of them")));
            }
        }
    }

    // -- the tables ---------------------------------------------------------

    /// The table or view `name`, by the schema it is in or the one schema
    /// that has it.
    pub fn find(&self, name: &Name) -> Option<&Table> {
        self.tables.get(&self.key(name)?)
    }

    fn key(&self, name: &Name) -> Option<Name> {
        if self.tables.contains_key(name) {
            return Some(name.clone());
        }
        let mut named = self.tables.keys().filter(|n| n.name == name.name);
        let one = named.next()?;
        (name.schema == self.path && named.next().is_none()).then(|| one.clone())
    }

    /// The table `name`, made as one no migration makes where none does:
    /// what is said of it is kept, and that there is more to it.
    fn table(&mut self, name: Name) -> &mut Table {
        let key = self.key(&name).unwrap_or(name);
        self.entry(key)
    }

    fn entry(&mut self, name: Name) -> &mut Table {
        self.tables.entry(name.clone()).or_insert_with(|| Table {
            name,
            kind: TableKind::Table,
            columns: Vec::new(),
            more_columns: true,
            at: None,
            security: Security::Unknown,
            policies: Vec::new(),
            more_policies: true,
            grants: Grants::ALL,
            given: false,
            taken: false,
            invoker: false,
            reads: Vec::new(),
        })
    }

    /// Keep the table `name`, which code uses, where no migration makes it.
    pub fn mention(&mut self, name: &Name) {
        self.entry(name.clone());
    }

    fn make(&mut self, name: Name, kind: TableKind, at: Place) -> &mut Table {
        let grants = self.grants_of_new(&name.schema);
        let security = match self.secures_itself && kind == TableKind::Table {
            true => Security::On,
            false => Security::Off,
        };
        // A view written over keeps what was granted on it.
        let grants = match self.tables.get(&name) {
            Some(before) if before.at.is_some() => before.grants,
            _ => grants,
        };
        let table = Table {
            name: name.clone(),
            kind,
            columns: Vec::new(),
            more_columns: false,
            at: Some(at),
            security,
            policies: Vec::new(),
            more_policies: false,
            grants,
            given: false,
            taken: false,
            invoker: false,
            reads: Vec::new(),
        };
        self.tables.insert(name.clone(), table);
        self.tables.get_mut(&name).expect("just made")
    }

    /// What a table made now in `schema` is granted: what the migrations set
    /// for it, and for every schema.
    fn grants_of_new(&self, schema: &str) -> Grants {
        let every = self.defaults.get("").copied().unwrap_or_default();
        let here = self.defaults.get(schema).copied();
        every.with(here.unwrap_or_else(|| self.grants_at_first(schema)))
    }

    /// What it is where no migration says: everything, as Supabase did for
    /// `public`, until the date says otherwise.
    fn grants_at_first(&self, schema: &str) -> Grants {
        if schema != "public" {
            return Grants::default();
        }
        // A project begun since the change has the new default from its
        // start; one from before, since the day it reached every project.
        let closed = match (self.began, self.now) {
            (Some(began), Some(now)) => began > NEW_PROJECTS || now > EVERY_PROJECT,
            _ => false,
        };
        match closed {
            true => Grants::default(),
            false => Grants::ALL,
        }
    }

    fn create(&mut self, mut r: Reader, at: Place) {
        r.take("or replace");
        if r.take_temporary() {
            return;
        }
        r.take_any(&["unlogged", "foreign", "recursive"]);
        if r.take("table") {
            let kept = r.take("if not exists");
            let Some(name) = r.full_name(&self.path) else {
                return;
            };
            if kept && self.tables.get(&name).is_some_and(|t| t.at.is_some()) {
                return;
            }
            let path = self.path.clone();
            // Another's columns come before its own.
            let mut of: Vec<Name> = Vec::new();
            if r.take("partition of") {
                of.extend(r.full_name(&path));
            }
            let parts = split(r.group().unwrap_or_default(), ",");
            if r.take("inherits") {
                let mut r = Reader {
                    t: r.group().unwrap_or_default(),
                    i: 0,
                };
                of.extend(r.names(&path));
            }
            for part in &parts {
                let mut r = Reader { t: part, i: 0 };
                if r.take("like") {
                    of.extend(r.full_name(&path));
                }
            }
            let mut columns: Vec<Column> = Vec::new();
            let mut more = false;
            for other in of {
                match self.find(&other) {
                    Some(other) => {
                        columns.extend(other.columns.iter().cloned());
                        more |= other.more_columns || other.columns.is_empty();
                    }
                    None => more = true,
                }
            }
            let table = self.make(name, TableKind::Table, at);
            table.columns = columns;
            table.more_columns = more;
            for part in parts {
                table.add(part, &path);
            }
        } else if r.take("view") {
            self.create_view(r, TableKind::View, at);
        } else if r.take("materialized view") {
            r.take("if not exists");
            self.create_view(r, TableKind::Materialized, at);
        } else if r.take("policy") {
            self.create_policy(r, at);
        } else if r.take("function") || r.take("procedure") {
            self.create_function(r, at);
        } else if r.take("event trigger") {
            let called =
                r.t.iter()
                    .position(|t| t.is_word("function") || t.is_word("procedure"));
            let Some(called) = called else { return };
            r.i = called + 1;
            let Some(name) = r.full_name(&self.path) else {
                return;
            };
            self.secures_itself |= self.functions.get(&name).is_some_and(|f| {
                let words: Vec<&str> = f.body.split_whitespace().collect();
                words
                    .join(" ")
                    .to_lowercase()
                    .contains("enable row level security")
            });
        }
    }

    fn create_view(&mut self, mut r: Reader, kind: TableKind, at: Place) {
        let Some(name) = r.full_name(&self.path) else {
            return;
        };
        r.group();
        let options = r.take("with").then(|| r.group()).flatten();
        let invoker = options.is_some_and(|o| invoker(o) == Some(true));
        let path = self.path.clone();
        let reads = read_tables(&r.t[r.i..], &path);
        let view = self.make(name, kind, at);
        view.invoker = invoker;
        view.reads = reads;
    }

    fn create_policy(&mut self, mut r: Reader, at: Place) {
        let Some(name) = r.name() else { return };
        if !r.take("on") {
            return;
        }
        let Some(on) = r.full_name(&self.path) else {
            return;
        };
        let mut policy = Policy {
            name,
            verb: None,
            roles: Vec::new(),
            using: None,
            check: None,
            restrictive: false,
            doubtful: false,
            at,
        };
        while r.i < r.t.len() {
            if r.take("as restrictive") {
                policy.restrictive = true;
            } else if r.take("for") {
                policy.verb = r.peek().and_then(|t| Verb::of_sql(&t.text));
                r.i += 1;
            } else if !policy.clause(&mut r) {
                r.i += 1;
            }
        }
        // Storage's own tables are there before any migration.
        if on.schema == "storage" {
            return;
        }
        let table = self.table(on);
        table.policies.retain(|p| p.name != policy.name);
        table.policies.push(policy);
    }

    fn create_function(&mut self, mut r: Reader, at: Place) {
        let Some(name) = r.full_name(&self.path) else {
            return;
        };
        let (params, takes) = params(r.group().unwrap_or_default());
        let rest = &r.t[r.i..];
        let says = |words: &[&str]| {
            rest.windows(words.len()).any(|w| {
                w.iter()
                    .zip(words)
                    .all(|(t, word)| t.name().is_some_and(|n| n == *word))
            })
        };
        let body = rest
            .iter()
            .position(|t| t.is_word("as"))
            .and_then(|i| rest.get(i + 1))
            .filter(|t| matches!(t.kind, Kind::Body | Kind::Text));
        // `RETURN <expression>`, or a body of one query.
        let query = match body {
            Some(body) if says(&["language", "sql"]) => {
                let tokens = lex::tokens(&body.text, body.line);
                let statements = lex::statements(&tokens);
                (statements.len() == 1).then(|| statements[0].to_vec())
            }
            // `BEGIN RETURN <expression>; END`
            Some(body) if says(&["language", "plpgsql"]) => {
                let tokens = lex::tokens(&body.text, body.line);
                match lex::statements(&tokens)[..] {
                    [first, [end]] if end.is_word("end") => match first {
                        [begin, back, what, ..]
                            if begin.is_word("begin")
                                && back.is_word("return")
                                && !what.is_word("query") =>
                        {
                            Some(first[2..].to_vec())
                        }
                        _ => None,
                    },
                    _ => None,
                }
            }
            None => rest
                .iter()
                .position(|t| t.is_word("return"))
                .map(|i| rest[i + 1..].to_vec()),
            _ => None,
        };
        // Two of one name differ by what they take.
        let before = self.functions.get(&name);
        let shared = before.is_some_and(|f| f.shared || f.takes != takes);
        let query = query.filter(|_| !shared);
        let function = Function {
            name: name.clone(),
            at,
            definer: says(&["security", "definer"]),
            trigger: says(&["returns", "trigger"]) || says(&["returns", "event_trigger"]),
            params,
            takes,
            shared,
            strict: says(&["strict"]) || says(&["returns", "null", "on", "null", "input"]),
            query,
            body: body.map(|b| b.text.clone()).unwrap_or_default(),
        };
        self.functions.insert(name, function);
    }

    fn alter(&mut self, mut r: Reader, at: Place) {
        if r.take("default privileges") {
            return self.default_privileges(r);
        }
        if r.take("policy") {
            return self.alter_policy(r, at);
        }
        let function = r.take("function");
        if !function && !r.take("table") && !r.take("view") && !r.take("materialized view") {
            return;
        }
        r.take("if exists");
        r.take("only");
        let Some(name) = r.full_name(&self.path) else {
            return;
        };
        if function {
            r.group();
            if let Some(f) = self.functions.get_mut(&name) {
                if r.take("security definer") {
                    f.definer = true;
                } else if r.take("security invoker") {
                    f.definer = false;
                }
            }
            return;
        }
        if name.schema == "storage" || name.schema == "auth" {
            return;
        }
        if r.take("rename to") {
            if let Some(to) = r.name() {
                let schema = self.key(&name).map_or(name.schema.clone(), |k| k.schema);
                self.rename(&name, Name { schema, name: to });
            }
        } else if r.take("set schema") {
            if let Some(schema) = r.name() {
                let to = Name {
                    schema,
                    name: name.name.clone(),
                };
                self.rename(&name, to);
            }
        } else {
            if name.schema == self.path || self.tables.contains_key(&name) {
                if let Some(key) = self.key(&name) {
                    let path = self.path.clone();
                    let table = self.tables.get_mut(&key).expect("its own key");
                    for action in split(&r.t[r.i..], ",") {
                        table.alter(action, &path);
                    }
                }
            }
            while r.i < r.t.len() {
                let security = if r.take("enable row level security") {
                    Some(Security::On)
                } else if r.take("disable row level security") {
                    Some(Security::Off)
                } else {
                    None
                };
                if let Some(security) = security {
                    self.table(name.clone()).security = security;
                } else if r.take("set") || r.take("reset") {
                    let reset = r.t[r.i - 1].is_word("reset");
                    let said = r.group().and_then(invoker);
                    if let Some(on) = said {
                        self.table(name.clone()).invoker = on && !reset;
                    }
                }
                let next = lex::find_outside(r.t, r.i, |t| t.is_mark(","));
                r.i = next.map_or(r.t.len(), |n| n + 1);
            }
        }
    }

    fn rename(&mut self, from: &Name, to: Name) {
        let Some(key) = self.key(from) else { return };
        if let Some(mut table) = self.tables.remove(&key) {
            table.name = to.clone();
            self.tables.insert(to.clone(), table);
            let columns = self.tables.values_mut().flat_map(|t| &mut t.columns);
            for refers in columns.filter_map(|c| c.refers.as_mut()) {
                if *refers == key {
                    *refers = to.clone();
                }
            }
        }
    }

    fn alter_policy(&mut self, mut r: Reader, at: Place) {
        let Some(name) = r.name() else { return };
        if !r.take("on") {
            return;
        }
        let on = r.full_name(&self.path).and_then(|n| self.key(&n));
        let Some(table) = on.and_then(|key| self.tables.get_mut(&key)) else {
            return;
        };
        let Some(policy) = table.policies.iter_mut().find(|p| p.name == name) else {
            return;
        };
        if r.take("rename to") {
            if let Some(to) = r.name() {
                policy.name = to;
            }
            return;
        }
        policy.at = at;
        while r.i < r.t.len() {
            if !policy.clause(&mut r) {
                r.i += 1;
            }
        }
    }

    fn drop(&mut self, mut r: Reader) {
        if r.take("policy") {
            r.take("if exists");
            let Some(name) = r.name() else { return };
            r.take("on");
            let on = r.full_name(&self.path).and_then(|n| self.key(&n));
            if let Some(table) = on.and_then(|key| self.tables.get_mut(&key)) {
                table.policies.retain(|p| p.name != name);
            }
        } else if r.take("table") || r.take("view") || r.take("materialized view") {
            r.take("if exists");
            let names = r.names(&self.path);
            let cascade = r.take("cascade");
            for name in names {
                if let Some(key) = self.key(&name) {
                    self.forget(&key, cascade);
                }
            }
        } else if r.take("function") || r.take("procedure") || r.take("routine") {
            r.take("if exists");
            let names = r.names(&self.path);
            let cascade = r.take("cascade");
            for name in names {
                self.functions.remove(&name);
                if cascade {
                    self.drop_policies(|t| calls(t, &name));
                }
            }
        } else if r.take("schema") {
            r.take("if exists");
            while let Some(schema) = r.name() {
                self.tables.retain(|n, _| n.schema != schema);
                self.functions.retain(|n, _| n.schema != schema);
                if !r.mark(",") {
                    break;
                }
            }
        }
    }

    /// Drop the table or view `name`; with it, on `cascade`, the views that
    /// read it and the policies that ask it.
    fn forget(&mut self, name: &Name, cascade: bool) {
        self.tables.remove(name);
        if !cascade {
            return;
        }
        self.drop_policies(|t| read_tables(t, "public").contains(name));
        let views = self.tables.values();
        let views: Vec<Name> = views
            .filter(|t| t.kind != TableKind::Table && t.reads.contains(name))
            .map(|t| t.name.clone())
            .collect();
        for view in views {
            self.forget(&view, true);
        }
    }

    /// Drop every policy with a condition that `goes`.
    fn drop_policies(&mut self, goes: impl Fn(&[Token]) -> bool) {
        for table in self.tables.values_mut() {
            table.policies.retain(|p| {
                let mut conditions = p.using.iter().chain(&p.check);
                !conditions.any(|t| goes(t))
            });
        }
    }

    // -- who was granted what --------------------------------------------------

    fn grant(&mut self, mut r: Reader, give: bool) {
        let Some((verbs, some, on)) = privileges(&r) else {
            return;
        };
        // Of some columns, it lets in as of all; taken back for some, what
        // was granted of the whole table stays.
        let verbs = if give { verbs | some } else { verbs };
        r.i = on + 1;
        let all = r.take("all tables in schema");
        if !all {
            const NOT_TABLES: [&str; 12] = [
                "all",
                "function",
                "procedure",
                "routine",
                "schema",
                "sequence",
                "type",
                "domain",
                "database",
                "language",
                "parameter",
                "foreign",
            ];
            if NOT_TABLES.iter().any(|w| r.take(w)) {
                return;
            }
            r.take("table");
        }
        let names = r.names(&self.path);
        if !r.take(if give { "to" } else { "from" }) {
            return;
        }
        let roles = r.roles();
        for name in names {
            if all {
                let tables = self.tables.values_mut();
                tables
                    .filter(|t| t.name.schema == name.name)
                    .for_each(|t| t.grants.change(give, &roles, verbs));
            } else if let Some(key) = self.key(&name) {
                let table = self.tables.get_mut(&key).expect("its own key");
                table.grants.change(give, &roles, verbs);
            }
        }
    }

    fn default_privileges(&mut self, mut r: Reader) {
        // Those of the role migrations run as; a dump has other roles' too.
        if (r.take("for role") || r.take("for user"))
            && !r.roles().iter().any(|role| role == "postgres")
        {
            return;
        }
        let schemas: Vec<String> = match r.take("in schema") {
            true => r.names("").into_iter().map(|n| n.name).collect(),
            false => vec![String::new()],
        };
        let give = r.take("grant");
        if !give && !r.take("revoke") || r.take("grant option for") {
            return;
        }
        let Some((verbs, _, on)) = privileges(&r) else {
            return;
        };
        r.i = on + 1;
        if !r.take("tables") || !r.take(if give { "to" } else { "from" }) {
            return;
        }
        let roles = r.roles();
        for schema in schemas {
            let first = self.grants_at_first(&schema);
            let defaults = self.defaults.entry(schema).or_insert(first);
            defaults.change(give, &roles, verbs);
        }
    }

    // -- storage ---------------------------------------------------------------

    /// `insert into storage.buckets (id, name, public) values (…), (…)`.
    fn insert(&mut self, mut r: Reader, at: Place) {
        let into = r.full_name(&self.path);
        if into.is_none_or(|n| n.schema != "storage" || n.name != "buckets") {
            return;
        }
        let columns: Vec<String> = match r.group() {
            Some(group) => group.iter().filter_map(Token::name).collect(),
            None => return,
        };
        if !r.take("values") {
            return;
        }
        let place = |column: &str| columns.iter().position(|c| c == column);
        while let Some(group) = r.group() {
            let values: Vec<&[Token]> = split(group, ",");
            let value = |column: &str| {
                let value = values.get(place(column)?)?;
                value.first().map(|t| t.text.clone())
            };
            if let Some(name) = value("id").or_else(|| value("name")) {
                let public = value("public").map(|p| p.eq_ignore_ascii_case("true"));
                let bucket = Bucket {
                    name: name.clone(),
                    public: Some(public.unwrap_or(false)),
                    at: Some(at.clone()),
                };
                self.buckets.insert(name, bucket);
            }
            if !r.mark(",") {
                break;
            }
        }
    }

    /// `update storage.buckets set public = false where id = 'avatars'`.
    fn update_bucket(&mut self, mut r: Reader) {
        let of = r.full_name(&self.path);
        if of.is_none_or(|n| n.schema != "storage" || n.name != "buckets") {
            return;
        }
        let after = |word: &str| {
            let i = r.t.iter().position(|t| t.is_word(word))?;
            r.t.get(i + 1)?.is_mark("=").then(|| &r.t[i + 2])
        };
        let Some(public) = after("public") else {
            return;
        };
        let named = r.t.iter().filter(|t| t.kind == Kind::Text);
        for name in named {
            if let Some(bucket) = self.buckets.get_mut(&name.text) {
                bucket.public = Some(public.is_word("true"));
            }
        }
    }
}

impl Reader<'_> {
    fn take_temporary(&mut self) -> bool {
        self.take_any(&["global", "local"]);
        self.take("temp") || self.take("temporary")
    }
}

/// The words that end a column's type.
const AFTER_TYPE: [&str; 10] = [
    "constraint",
    "not",
    "null",
    "default",
    "primary",
    "unique",
    "references",
    "check",
    "generated",
    "collate",
];

impl Table {
    /// Add what one part of a `CREATE TABLE` says: a column, or a
    /// constraint over several.
    fn add(&mut self, part: &[Token], path: &str) {
        let mut r = Reader { t: part, i: 0 };
        if r.take("constraint") {
            r.name();
        }
        if r.take("primary key") {
            let keys: Vec<String> = names_in(r.group());
            let columns = self.columns.iter_mut();
            columns
                .filter(|c| keys.contains(&c.name))
                .for_each(|c| c.key = true);
            return;
        }
        if r.take("foreign key") {
            let from = names_in(r.group());
            if let (true, Some(to)) = (r.take("references"), r.full_name(path)) {
                let columns = self.columns.iter_mut();
                columns
                    .filter(|c| from.contains(&c.name))
                    .for_each(|c| c.refers = Some(to.clone()));
            }
            return;
        }
        if ["unique", "check", "exclude", "like"]
            .iter()
            .any(|w| r.take(w))
        {
            return;
        }
        let Some(name) = r.name() else { return };
        let rest = &part[r.i..];
        let ends = |t: &Token| AFTER_TYPE.iter().any(|w| t.is_word(w));
        let end = lex::find_outside(rest, 0, ends).unwrap_or(rest.len());
        let column = Column {
            name,
            kind: lex::written(&rest[..end]).to_lowercase(),
            key: lex::find_outside(rest, end, |t| t.is_word("primary")).is_some(),
            refers: lex::find_outside(rest, end, |t| t.is_word("references"))
                .and_then(|i| Reader { t: rest, i: i + 1 }.full_name(path)),
        };
        self.columns.retain(|c| c.name != column.name);
        self.columns.push(column);
    }

    /// Do one action of an `ALTER TABLE` to the columns.
    fn alter(&mut self, action: &[Token], path: &str) {
        let mut r = Reader { t: action, i: 0 };
        if r.take("add") {
            r.take("column");
            let kept = r.take("if not exists");
            let there = r.peek().and_then(Token::name);
            let there = self.columns.iter().any(|c| Some(&c.name) == there.as_ref());
            if !(kept && there) {
                self.add(&action[r.i..], path);
            }
        } else if r.take("drop constraint") {
        } else if r.take("drop") {
            r.take("column");
            r.take("if exists");
            let name = r.name();
            self.columns.retain(|c| Some(&c.name) != name.as_ref());
            // A policy that asks of the column goes with it.
            if let (Some(name), true) = (name, r.take("cascade")) {
                self.policies.retain(|p| {
                    let mut said = p.using.iter().chain(&p.check).flatten();
                    !said.any(|t| t.name().as_ref() == Some(&name))
                });
            }
        } else if r.take("rename constraint") {
        } else if r.take("rename") {
            r.take("column");
            let (from, to) = (r.name(), r.take("to").then(|| r.name()).flatten());
            if let (Some(from), Some(to)) = (from, to) {
                let column = self.columns.iter_mut().find(|c| c.name == from);
                column.into_iter().for_each(|c| c.name = to.clone());
            }
        } else if r.take("alter") {
            r.take("column");
            let name = r.name();
            let column = self
                .columns
                .iter_mut()
                .find(|c| Some(&c.name) == name.as_ref());
            if let (Some(column), true) = (column, r.take("type") || r.take("set data type")) {
                let rest = &action[r.i..];
                let ends = |t: &Token| t.is_word("using") || t.is_word("collate");
                let end = lex::find_outside(rest, 0, ends).unwrap_or(rest.len());
                column.kind = lex::written(&rest[..end]).to_lowercase();
            }
        }
    }
}

/// The names in a group: `(team_id, user_id)`.
fn names_in(group: Option<&[Token]>) -> Vec<String> {
    let group = group.unwrap_or_default();
    group.iter().filter_map(Token::name).collect()
}

impl Policy {
    /// Read `TO …`, `USING (…)` or `WITH CHECK (…)`, if one comes next.
    fn clause(&mut self, r: &mut Reader) -> bool {
        if r.take("to") {
            self.roles = r.roles();
        } else if r.take("using") {
            self.using = r.group().map(<[Token]>::to_vec);
        } else if r.take("with check") {
            self.check = r.group().map(<[Token]>::to_vec);
        } else {
            return false;
        }
        true
    }
}

/// The verbs a `GRANT` or `REVOKE` names, the ones it names for some
/// columns only, and where its `ON` is.
fn privileges(r: &Reader) -> Option<(u8, u8, usize)> {
    let on = lex::find_outside(r.t, r.i, |t| t.is_word("on"))?;
    let (mut whole, mut some) = (0, 0);
    for named in split(&r.t[r.i..on], ",") {
        let Some(first) = named.first().filter(|t| t.kind == Kind::Word) else {
            continue;
        };
        let verbs = match Verb::of_sql(&first.text) {
            Some(verb) => 1 << verb as u8,
            None if first.is_word("all") => 15,
            None => 0,
        };
        match named.iter().any(|t| t.is_mark("(")) {
            true => some |= verbs,
            false => whole |= verbs,
        }
    }
    Some((whole, some, on))
}

/// Whether `t` calls the function `name`.
fn calls(t: &[Token], name: &Name) -> bool {
    t.windows(2).enumerate().any(|(i, w)| {
        let schema = match i >= 2 && t[i - 1].is_mark(".") {
            true => t[i - 2].name(),
            false => Some("public".into()),
        };
        w[1].is_mark("(")
            && w[0].name().as_ref() == Some(&name.name)
            && schema.as_ref() == Some(&name.schema)
    })
}

/// A loop of a block: over names that are written out, as
/// `FOREACH t IN ARRAY ARRAY['posts', 'teams'] LOOP … END LOOP`, or over
/// what a query gives.
struct Loop {
    /// What it is at: `t`.
    name: String,
    /// What that goes over, where it is written out.
    values: Option<Vec<String>>,
    /// The tables it may go over, by what it says of them.
    names: Names,
    /// It asks what it is at, or leaves: not all in it is done for each.
    picks: bool,
    /// The tokens in it.
    holds: std::ops::Range<usize>,
}

/// The strings that may name the tables a block goes over.
struct Names {
    said: BTreeSet<String>,
    /// It may go over others: `NOT IN ('audit')`.
    but: bool,
}

impl Names {
    fn of(t: &[&Token]) -> Names {
        const MORE: [&str; 3] = ["or", "union", "except"];
        let next = |i: usize, word: &str| t.get(i + 1).is_some_and(|t| t.is_word(word));
        let but = t.iter().enumerate().any(|(i, token)| {
            token.is_word("not") && !next(i, "exists") && !next(i, "null")
                || token.is_mark("<>")
                || token.kind == Kind::Mark && token.text.starts_with('!')
                || MORE.iter().any(|w| token.is_word(w))
        });
        let name = |t: &&&Token| t.kind == Kind::Text && !t.text.contains([' ', '%']);
        let said = t.iter().filter(name);
        Names {
            said: said.map(|t| t.text.clone()).collect(),
            but,
        }
    }

    /// What the block `t` says outside its `loops`, and not as what it asks.
    fn outside(t: &[Token], loops: &[Loop]) -> Names {
        let mut held = 0;
        let mut asks = false;
        let mut out = Vec::new();
        let mut loops = loops.iter().peekable();
        for (i, token) in t.iter().enumerate() {
            while let Some(l) = loops.next_if(|l| l.holds.start <= i) {
                held = held.max(l.holds.end);
            }
            asks = asking(asks, token);
            if i >= held && !asks {
                out.push(token);
            }
        }
        Names::of(&out)
    }
}

/// Whether what a block asks (`IF … THEN`) goes on at `token`.
fn asking(asks: bool, token: &Token) -> bool {
    const ASKS: [&str; 5] = ["if", "elsif", "elseif", "case", "when"];
    match asks {
        true => !token.is_word("then") && !token.is_mark(";"),
        false => ASKS.iter().any(|w| token.is_word(w)),
    }
}

/// The loops of the block `t`, in order.
fn loops(t: &[Token]) -> Vec<Loop> {
    // `ARRAY['posts', 'teams']`, or what was set to it.
    let written = |t: &[Token]| -> Option<Vec<String>> {
        let open = t.iter().position(|t| t.is_mark("["))?;
        let end = open + t[open..].iter().position(|t| t.is_mark("]"))?;
        let from = t.iter().any(|t| t.is_word("from"));
        let items = split(&t[open + 1..end], ",");
        let items = items.iter().map(|item| match item {
            [one] if one.kind == Kind::Text => Some(one.text.clone()),
            _ => None,
        });
        items
            .collect::<Option<Vec<_>>>()
            .filter(|_| !from && open > 0)
    };
    // What the loop begun at `head` goes over, whose body begins at `start`.
    let made = |head: usize, start: usize| -> Loop {
        let over = match &t[head..start] {
            [_, name, is_in, over @ ..] if is_in.is_word("in") => name.name().map(|n| (n, over)),
            _ => None,
        };
        let set = |over: &[Token]| {
            let name = over.last().filter(|_| over.len() == 2)?.name()?;
            let set = t[..head]
                .iter()
                .position(|t| t.name().as_ref() == Some(&name))?;
            let end = t[set..].iter().position(|t| t.is_mark(";"))?;
            let given = t[set..set + end].iter().position(|t| t.is_mark(":="))?;
            written(&t[set + given + 1..set + end])
        };
        let values = over
            .as_ref()
            .and_then(|(_, over)| written(over).or_else(|| set(over)));
        let said: Vec<&Token> = t[head..start].iter().collect();
        let mut names = Names::of(&said);
        names.said.extend(values.iter().flatten().cloned());
        Loop {
            name: over.map(|(name, _)| name).unwrap_or_default(),
            values,
            names,
            picks: false,
            holds: start..t.len(),
        }
    };
    // Those around a place are asked of one by one: none are so deep.
    const DEEP: usize = 8;
    let mut out: Vec<Loop> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    let mut head = None;
    let mut asks = false;
    for (i, token) in t.iter().enumerate() {
        asks = asking(asks, token);
        if token.is_word("loop") {
            if i > 0 && t[i - 1].is_word("end") {
                if let Some(l) = open.pop() {
                    out[l].holds.end = i;
                }
            } else {
                out.push(made(head.take().unwrap_or(i), i));
                open.push(out.len() - 1);
            }
        } else if ["for", "foreach", "while"].iter().any(|w| token.is_word(w)) {
            head.get_or_insert(i);
        } else if token.is_mark(";") {
            head = None;
        } else if ["continue", "exit", "return"]
            .iter()
            .any(|w| token.is_word(w))
        {
            open.iter()
                .rev()
                .take(DEEP)
                .for_each(|l| out[*l].picks = true);
        } else if let Some(name) = token.name().filter(|_| asks) {
            for l in open.iter().rev().take(DEEP) {
                out[*l].picks |= out[*l].name == name;
            }
        }
    }
    out
}

/// What `EXECUTE` runs in a loop where `name` is `value`; none where it is
/// put together of anything else: `format('… %I …', t)`,
/// `'…' || quote_ident(t) || '…'`.
fn put_together(t: &[Token], name: &str, value: &str) -> Option<String> {
    let is_name =
        |t: &[Token]| matches!(t, [one] if !name.is_empty() && one.name().as_deref() == Some(name));
    let quoted = |mark: &str| format!("{mark}{}{mark}", value.replace(mark, &mark.repeat(2)));
    let mut out = String::new();
    for part in split(t, "||") {
        match part {
            [one] if matches!(one.kind, Kind::Text | Kind::Body) => out.push_str(&one.text),
            one if is_name(one) => out.push_str(value),
            [call, open, inner @ .., close] if open.is_mark("(") && close.is_mark(")") => {
                let given = split(inner, ",");
                let of_name = given.len() == 1 && is_name(given[0]);
                match call.name()?.as_str() {
                    "quote_ident" if of_name => out.push_str(&quoted("\"")),
                    "quote_literal" if of_name => out.push_str(&quoted("'")),
                    "format" => {
                        let (text, rest) = given.split_first()?;
                        let [text] = text else { return None };
                        let plain = matches!(text.kind, Kind::Text | Kind::Body);
                        if !plain || !rest.iter().all(|t| is_name(t)) {
                            return None;
                        }
                        out.push_str(&filled(&text.text, value, &quoted("\""), &quoted("'"))?);
                    }
                    _ => return None,
                }
            }
            _ => return None,
        }
    }
    Some(out)
}

/// What `format` makes of `text` where every value it is given is the same:
/// plain (`%s`), as a name (`%I`) and as a string (`%L`).
fn filled(text: &str, plain: &str, name: &str, string: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        // `%1$I`
        let at = rest[i + 1..].trim_start_matches(|c: char| c.is_ascii_digit() || c == '$');
        out.push_str(match at.chars().next()? {
            's' => plain,
            'I' => name,
            'L' => string,
            '%' => "%",
            _ => return None,
        });
        rest = &at[1..];
    }
    out.push_str(rest);
    Some(out)
}

/// What a view's options say of `security_invoker`, if anything.
fn invoker(options: &[Token]) -> Option<bool> {
    let i = options
        .iter()
        .position(|t| t.name().is_some_and(|n| n == "security_invoker"))?;
    Some(match options.get(i + 2) {
        Some(value) if options[i + 1].is_mark("=") => {
            let said = value.text.to_lowercase();
            ["true", "on", "yes", "1"].contains(&said.as_str())
        }
        _ => true,
    })
}

/// The tables a query reads: what stands after `FROM` and `JOIN`, less the
/// names `WITH` gives.
pub fn read_tables(t: &[Token], path: &str) -> Vec<Name> {
    let mut named = Vec::new();
    let mut out: Vec<Name> = Vec::new();
    for (i, token) in t.iter().enumerate() {
        if token.is_word("as") && t.get(i + 1).is_some_and(|t| t.is_mark("(")) && i > 0 {
            named.extend(t[i - 1].name());
        }
        if !token.is_word("from") && !token.is_word("join") {
            continue;
        }
        let mut r = Reader { t, i: i + 1 };
        loop {
            r.take_any(&["only", "lateral"]);
            let from = r.i;
            let Some(name) = r.full_name(path) else { break };
            // `extract(year from created_at)` and a function's rows are not
            // tables.
            let called = r.peek().is_some_and(|t| t.is_mark("("));
            let plain = r.i == from + 1;
            if !called && !(plain && named.contains(&name.name)) && !out.contains(&name) {
                out.push(name);
            }
            if called {
                r.group();
            }
            // An alias, then maybe another table.
            r.take("as");
            if r.peek().is_some_and(|t| t.name().is_some())
                && t.get(r.i + 1).is_some_and(|t| t.is_mark(","))
            {
                r.i += 1;
            }
            if !r.mark(",") {
                break;
            }
        }
    }
    out
}

/// The names of a function's parameters, empty for one that has none, and
/// the types it takes.
fn params(t: &[Token]) -> (Vec<String>, Vec<String>) {
    let (mut names, mut types) = (Vec::new(), Vec::new());
    for param in split(t, ",") {
        let says = |word: &str| param.iter().any(|t| t.is_word(word));
        let modes = ["in", "out", "inout", "variadic"];
        let words = param.iter().filter(|t| !modes.iter().any(|w| t.is_word(w)));
        let words: Vec<&Token> = words.collect();
        let first = words.first().and_then(|t| t.name());
        // `uuid` alone is a type.
        let named =
            words.get(1).is_some_and(|t| t.name().is_some()) && !words[1].is_word("default");
        names.push(first.filter(|_| named).unwrap_or_default());
        // What it only gives back tells no function from another.
        if says("out") {
            continue;
        }
        let end = words
            .iter()
            .position(|t| t.is_word("default") || t.is_mark("="))
            .unwrap_or(words.len());
        let of: Vec<Token> = words[(named as usize).min(end)..end]
            .iter()
            .map(|t| (*t).clone())
            .collect();
        types.push(lex::written(&of).to_lowercase());
    }
    (names, types)
}

/// `t` at each `mark` outside parentheses.
pub fn split<'a>(t: &'a [Token], mark: &str) -> Vec<&'a [Token]> {
    if t.is_empty() {
        return Vec::new();
    }
    let (mut out, mut from) = (Vec::new(), 0);
    while let Some(i) = lex::find_outside(t, from, |t| t.is_mark(mark)) {
        out.push(&t[from..i]);
        from = i + 1;
    }
    out.push(&t[from..]);
    out
}
