//! A project's Supabase, put together: what its migrations leave, what
//! `config.toml` says, its edge functions, where its code uses them, and
//! what in all that is worth a look first.

use std::collections::{BTreeMap, BTreeSet};

use crate::access::{self, Access};
use crate::code::{self, Use, What};
use crate::config::Config;
use crate::schema::{Bucket, Name, Place, Schema, Security, Table, TableKind, Verb, Who};

/// The files of a project, as this needs them.
pub trait Files {
    fn paths(&self) -> Vec<String>;
    fn read(&self, path: &str) -> Option<String>;
    /// The files with a line that the regular expression `sign` matches;
    /// none where there are more matches than are told.
    fn with(&self, sign: &str) -> Option<Vec<String>>;
}

/// Who may call an edge function, by what checks a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    /// Its code looks up the user.
    User,
    /// Its code asks for a secret, a key or a signature of its own.
    Own,
    /// Supabase asks for the project's key, which every browser has.
    Key,
    /// Nothing does, as far as its code says.
    Open,
}

impl Gate {
    pub fn label(self) -> &'static str {
        match self {
            Gate::User => "Signed In",
            Gate::Own => "Own Check",
            Gate::Key => "Any Key",
            Gate::Open => "Anyone",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Edge {
    pub name: String,
    pub at: Place,
    pub gate: Gate,
    /// It has the key that steps past every policy.
    pub admin: bool,
    /// Its files, and the ones they import.
    pub files: Vec<String>,
    /// Where `config.toml` turns Supabase's check off.
    pub unverified: Option<Place>,
}

/// What is found, of the same kind of which several are said at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    OpenTable,
    OpenView,
    AnyoneWrites,
    UserWrites,
    OpenEdge,
    SentKey,
    WrittenKey,
    NoPolicy,
}

impl Kind {
    /// The icon of what it is about.
    pub fn icon(self) -> &'static str {
        match self {
            Kind::OpenEdge => "cloud",
            Kind::SentKey | Kind::WrittenKey => "key",
            _ => "table",
        }
    }

    pub const ALL: [Kind; 8] = [
        Kind::SentKey,
        Kind::WrittenKey,
        Kind::OpenTable,
        Kind::OpenView,
        Kind::AnyoneWrites,
        Kind::OpenEdge,
        Kind::NoPolicy,
        Kind::UserWrites,
    ];

    /// What `n` of them are, together.
    pub fn several(self, n: usize) -> String {
        match self {
            Kind::OpenTable => format!("{n} tables are open to anyone"),
            Kind::OpenView => format!("{n} views skip their tables' policies"),
            Kind::AnyoneWrites => format!("Anyone can write to {n} tables"),
            Kind::UserWrites => format!("Anyone signed in can change {n} tables"),
            Kind::OpenEdge => format!("{n} edge functions answer anyone"),
            Kind::SentKey => format!("{n} secret keys sent to the browser"),
            Kind::WrittenKey => format!("{n} secret keys written in files"),
            Kind::NoPolicy => format!("No policy allows what {n} places ask"),
        }
    }
}

/// Something worth a look first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub kind: Kind,
    /// What it is about: a table, an edge function, a file.
    pub of: String,
    /// Open now, rather than likely wrong.
    pub grave: bool,
    pub title: String,
    pub detail: String,
    pub at: Place,
}

/// One Supabase project: one `supabase` folder.
#[derive(Debug, Clone, Default)]
pub struct Project {
    /// The folder the `supabase` folder is in; empty at the root.
    pub base: String,
    pub schema: Schema,
    pub edges: Vec<Edge>,
    pub uses: Vec<Use>,
    pub findings: Vec<Finding>,
    /// The schemas the API serves.
    pub served: Vec<String>,
    /// The files of its migrations, in the order they run.
    pub migrations: Vec<String>,
    /// The files whose client may step past every policy, and the ones of
    /// them that name the key that does.
    admin: BTreeSet<String>,
    keyed: BTreeSet<String>,
}

/// The Supabase projects among `files`, by their folder.
pub fn projects(files: &dyn Files) -> Vec<Project> {
    let paths = files.paths();
    let mut roots: BTreeSet<String> = paths.iter().filter_map(|p| root(p)).collect();
    let code = read_code(files, &paths);
    if roots.is_empty() {
        // One whose SQL is kept elsewhere, or whose tables were made on
        // Supabase's own page.
        let speaks = code
            .iter()
            .any(|(_, text)| text.to_ascii_lowercase().contains("supabase"));
        if !speaks {
            return Vec::new();
        }
        roots.insert(String::new());
    }
    let mut out: Vec<Project> = roots
        .iter()
        .map(|root| project(files, &paths, root))
        .collect();
    let bases: Vec<String> = out.iter().map(|p| p.base.clone()).collect();
    for project in &mut out {
        // A file belongs to the project nearest above it; one under none,
        // to every project.
        let base = project.base.clone();
        let ours = code.iter().filter(|(path, _)| {
            let nearest = bases
                .iter()
                .filter(|b| b.is_empty() || path.starts_with(&format!("{b}/")))
                .max_by_key(|b| b.len());
            nearest.is_none_or(|b| *b == base)
        });
        project.read_code(ours);
        project.look(files);
    }
    out.retain(|p| !p.is_empty());
    out
}

/// The `supabase` folder `path` is in, if it is one of a project.
fn root(path: &str) -> Option<String> {
    let parts: Vec<&str> = path.split('/').collect();
    let i = parts.iter().position(|p| *p == "supabase")?;
    let inside = ["migrations", "functions", "schemas", "config.toml"];
    let next = parts.get(i + 1)?;
    inside.contains(next).then(|| parts[..=i].join("/"))
}

/// The code that may use Supabase, with its text.
fn read_code(files: &dyn Files, paths: &[String]) -> Vec<(String, String)> {
    let all: BTreeSet<&String> = paths.iter().filter(|p| code::is_code(p)).collect();
    let signed: Option<Vec<Vec<String>>> = code::SIGNS[..4].iter().map(|s| files.with(s)).collect();
    let chosen: Vec<&String> = match &signed {
        Some(found) => {
            let found: BTreeSet<&String> = found.iter().flatten().collect();
            all.intersection(&found).copied().collect()
        }
        None => all.into_iter().collect(),
    };
    chosen
        .into_iter()
        .filter_map(|p| Some((p.clone(), files.read(p)?)))
        .collect()
}

fn project(files: &dyn Files, paths: &[String], root: &str) -> Project {
    let under = |folder: &str, path: &str| path.starts_with(&format!("{root}/{folder}/"));
    let of = |folder: &str| -> Vec<&String> {
        let mut found: Vec<&String> = paths
            .iter()
            .filter(|p| under(folder, p) && p.ends_with(".sql"))
            .collect();
        found.sort();
        found
    };
    let migrations: Vec<String> = of("migrations").into_iter().cloned().collect();
    let mut sql = of("migrations");
    if sql.is_empty() {
        sql = of("schemas");
    }
    if sql.is_empty() {
        sql = paths.iter().filter(|p| loose(p)).collect();
        sql.sort();
    }
    let mut schema = Schema::default();
    let mut called: Vec<Use> = Vec::new();
    for path in sql {
        let Some(text) = files.read(path) else {
            continue;
        };
        schema.run(path, &text);
        // A job or a trigger calls an edge function by its address.
        let lines = code::Lines::of(&text);
        code::edge_addresses(&text, &mut |name, at| {
            called.push(Use {
                what: What::Edge(name),
                path: path.clone(),
                line: lines.at(at),
            });
        });
    }
    let config = format!("{root}/config.toml");
    let config = match paths.contains(&config) && !root.is_empty() {
        true => Config::read(&config, &files.read(&config).unwrap_or_default()),
        false => Config::default(),
    };
    for (name, (public, at)) in &config.buckets {
        schema.buckets.entry(name.clone()).or_insert(Bucket {
            name: name.clone(),
            public: Some(*public),
            at: Some(at.clone()),
        });
    }
    let mut served = config.schemas.clone().unwrap_or_default();
    served.push("public".into());
    Project {
        base: root
            .strip_suffix("supabase")
            .unwrap_or_default()
            .trim_end_matches('/')
            .to_string(),
        schema,
        edges: edges(files, paths, root, &config),
        uses: called,
        served,
        migrations,
        ..Project::default()
    }
}

/// Whether `path` is SQL that may make a project's tables where there is no
/// `supabase` folder to say so.
fn loose(path: &str) -> bool {
    let not = ["seed", "test", "example", "down.sql", "node_modules"];
    path.ends_with(".sql") && !not.iter().any(|w| path.contains(w))
}

fn edges(files: &dyn Files, paths: &[String], root: &str, config: &Config) -> Vec<Edge> {
    let folder = format!("{root}/functions/");
    let names: BTreeSet<&str> = paths
        .iter()
        .filter_map(|p| p.strip_prefix(&folder)?.split_once('/'))
        .map(|(name, _)| name)
        // `_shared` is what the others import.
        .filter(|name| !root.is_empty() && !name.starts_with(['_', '.']))
        .collect();
    let mut out = Vec::new();
    for name in names {
        let said = config.functions.get(name).cloned().unwrap_or_default();
        let entry = said
            .entry
            .map(|e| joined(root, &e))
            .filter(|e| paths.contains(e))
            .or_else(|| {
                let file = |end: &str| format!("{folder}{name}/index.{end}");
                ["ts", "tsx", "js", "mjs"]
                    .iter()
                    .map(|end| file(end))
                    .find(|f| paths.contains(f))
            });
        let Some(entry) = entry else { continue };
        let (ours, text) = imported(files, paths, &entry);
        let has = |words: &[&str]| words.iter().any(|w| text.contains(w));
        let flat: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        let flat = flat.replace('"', "'");
        let asks = |who: &str| {
            flat.contains(&format!("auth:'{who}")) || flat.contains(&format!("auth:['{who}"))
        };
        const USER: [&str; 5] = [
            "getUser(",
            "getClaims(",
            "jwtVerify(",
            "verifyJWT(",
            "requireUser(",
        ];
        const OWN: [&str; 10] = [
            "constructEvent",
            "signature",
            "Signature",
            "new Webhook(",
            "timingSafeEqual",
            "verifyWebhook",
            "_SECRET",
            "API_KEY\") !==",
            "'Authorization') !==",
            "hmac",
        ];
        let off = said.verify == Some(false);
        let gate = if has(&USER) || asks("user") {
            Gate::User
        } else if has(&OWN) && off || asks("secret") {
            Gate::Own
        } else if off && !asks("publishable") {
            Gate::Open
        } else {
            Gate::Key
        };
        out.push(Edge {
            name: name.to_string(),
            at: Place {
                path: entry,
                line: 1,
            },
            gate,
            admin: has(&["SERVICE_ROLE", "SUPABASE_SECRET_KEY", "supabaseAdmin"]),
            files: ours,
            unverified: off.then_some(said.at),
        });
    }
    out
}

/// The file `entry` and the project's own files it imports, one through
/// another, and their text.
fn imported(files: &dyn Files, paths: &[String], entry: &str) -> (Vec<String>, String) {
    let (mut found, mut text) = (vec![entry.to_string()], String::new());
    let mut next = 0;
    while let Some(path) = found.get(next).cloned() {
        next += 1;
        let Some(read) = files.read(&path) else {
            continue;
        };
        let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
        for quote in ['"', '\''] {
            for part in read.split(quote).filter(|p| p.starts_with('.')) {
                let file = joined(folder, part);
                let named = [
                    file.clone(),
                    format!("{file}.ts"),
                    format!("{file}/index.ts"),
                ];
                let there = named.into_iter().find(|f| paths.contains(f));
                found.extend(there.filter(|f| !found.contains(f)));
            }
        }
        text.push_str(&read);
    }
    (found, text)
}

/// `path`, as written in the folder `folder`: its `./` and `../` followed.
fn joined(folder: &str, path: &str) -> String {
    let mut parts: Vec<&str> = folder.split('/').filter(|p| !p.is_empty()).collect();
    for part in path.split('/') {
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

impl Project {
    fn is_empty(&self) -> bool {
        self.schema.tables.is_empty()
            && self.schema.buckets.is_empty()
            && self.edges.is_empty()
            && self.uses.is_empty()
    }

    /// Whether the API serves the schema `table` is in.
    pub fn serves(&self, table: &Table) -> bool {
        self.served.contains(&table.name.schema)
    }

    /// What `who` may do with the rows of `table` through the API.
    pub fn access(&self, table: &Table, who: Who, verb: Verb) -> Access {
        match self.serves(table) {
            true => access::access(&self.schema, table, who, verb),
            false => Access::No,
        }
    }

    /// Who may do `verb` to the rows of `table`, in a word or two.
    pub fn who(&self, table: &Table, verb: Verb) -> &'static str {
        let of = |who| self.access(table, who, verb);
        access::of_both(&of(Who::Anon), &of(Who::User))
    }

    /// The label `table` wears.
    pub fn label(&self, table: &Table) -> &'static str {
        match self.serves(table) {
            true => access::label(&self.schema, table),
            false => "Private",
        }
    }

    /// Find what `code` uses, and add the tables and buckets only it names.
    fn read_code<'a>(&mut self, code: impl Iterator<Item = &'a (String, String)>) {
        let tables: BTreeSet<Name> = self.schema.tables.keys().cloned().collect();
        let code: Vec<&(String, String)> = code.collect();
        // A client made with the key elsewhere has it here.
        let makers = code
            .iter()
            .filter(|(path, text)| code::is_code(path) && code::has_key(text));
        let makers: Vec<&str> = makers.map(|(path, _)| path.as_str()).collect();
        for (path, text) in code {
            let used = code::uses(path, text, &|name| tables.contains(name));
            let given = || makers.iter().any(|m| code::imports(path, text, m));
            if code::is_admin(path, text) || given() {
                self.admin.insert(path.clone());
            }
            if code::has_key(text) {
                self.keyed.insert(path.clone());
            }
            self.uses.extend(used);
        }
        let edges: BTreeSet<&str> = self.edges.iter().map(|e| e.name.as_str()).collect();
        // An address may be another project's function.
        self.uses.retain(|u| match &u.what {
            What::Edge(name) => edges.contains(name.as_str()),
            _ => true,
        });
        for used in &self.uses {
            match &used.what {
                What::Table(name, _) => self.schema.mention(name),
                What::Bucket(name) => {
                    self.schema.buckets.entry(name.clone()).or_insert(Bucket {
                        name: name.clone(),
                        public: None,
                        at: None,
                    });
                }
                _ => {}
            }
        }
    }

    /// Whether the table or edge function `name` is open now.
    pub fn is_grave(&self, name: &str) -> bool {
        self.findings.iter().any(|f| f.grave && f.of == name)
    }

    /// The uses of what `is` takes.
    pub fn uses_of(&self, is: impl Fn(&What) -> bool) -> Vec<&Use> {
        self.uses.iter().filter(|u| is(&u.what)).collect()
    }

    /// Whether the code in `path` may step past every policy.
    pub fn is_admin(&self, path: &str) -> bool {
        self.admin.contains(path)
    }

    /// Whether the code in `path` has that key: it names it, or is an edge
    /// function's that does.
    pub fn may_skip(&self, path: &str) -> bool {
        let mut edges = self.edges.iter().filter(|e| e.admin);
        self.keyed.contains(path) || edges.any(|e| e.files.iter().any(|f| f == path))
    }

    // -- what is worth a look --------------------------------------------------

    fn look(&mut self, files: &dyn Files) {
        let mut found = Vec::new();
        for table in self.schema.tables.values() {
            self.look_at_table(table, &mut found);
        }
        self.look_at_uses(&mut found);
        for edge in &self.edges {
            if let (Gate::Open, Some(at)) = (edge.gate, &edge.unverified) {
                found.push(Finding {
                    kind: Kind::OpenEdge,
                    of: edge.name.clone(),
                    grave: edge.admin,
                    title: format!("{} answers anyone", edge.name),
                    detail: "Its JWT check is off".into(),
                    at: at.clone(),
                });
            }
        }
        look_at_keys(files, &self.base, &mut found);
        found.sort_by_key(|f| !f.grave);
        self.findings = found;
    }

    fn look_at_table(&self, table: &Table, found: &mut Vec<Finding>) {
        let Some(at) = table.at.clone().filter(|_| self.serves(table)) else {
            return;
        };
        let name = table.name.label();
        let all = |who| -> Vec<Verb> {
            let verbs = Verb::ALL.into_iter();
            verbs
                .filter(|v| self.access(table, who, *v) == Access::All)
                .collect()
        };
        let (anon, user) = (all(Who::Anon), all(Who::User));
        if table.kind != TableKind::Table {
            let past = table.reads.iter().filter_map(|n| self.schema.find(n));
            let secured = past.into_iter().any(|t| t.security == Security::On);
            if secured && !table.invoker && !user.is_empty() {
                found.push(Finding {
                    kind: Kind::OpenView,
                    of: name.clone(),
                    grave: !anon.is_empty(),
                    title: format!("{name} skips its tables' policies"),
                    detail: "The view runs as its owner".into(),
                    at,
                });
            }
            return;
        }
        if table.security == Security::Off {
            let who = match (anon.is_empty(), user.is_empty()) {
                (false, _) => "anyone",
                (true, false) => "anyone signed in",
                (true, true) => return,
            };
            found.push(Finding {
                kind: match who {
                    "anyone" => Kind::OpenTable,
                    _ => Kind::UserWrites,
                },
                of: name.clone(),
                grave: true,
                title: format!("{name} is open to {who}"),
                detail: "Row-level security is off".into(),
                at,
            });
            return;
        }
        // Writing every row. Adding one is what a form does, so only for
        // someone not signed in.
        for (who, verbs, name_of) in [
            (Who::Anon, anon, "Anyone"),
            (Who::User, user, "Anyone signed in"),
        ] {
            let verbs: Vec<Verb> = verbs
                .into_iter()
                .filter(|v| match v {
                    Verb::Read => false,
                    Verb::Insert => who == Who::Anon,
                    _ => who == Who::Anon || self.access(table, Who::Anon, *v) != Access::All,
                })
                .collect();
            let Some(first) = verbs.first() else { continue };
            let policy = table.policies.iter().find(|p| {
                let for_it = p.verb.is_none_or(|v| v == *first);
                for_it && p.is_for(who) && !p.restrictive
            });
            let Some(policy) = policy else { continue };
            let does = match verbs[..] {
                [Verb::Insert] => "add to".to_string(),
                [Verb::Delete] => "delete from".to_string(),
                [Verb::Update] => "change".to_string(),
                _ => "write to".to_string(),
            };
            found.push(Finding {
                kind: match who {
                    Who::Anon => Kind::AnyoneWrites,
                    Who::User => Kind::UserWrites,
                },
                of: name.clone(),
                grave: who == Who::Anon && verbs != [Verb::Insert],
                title: format!("{name_of} can {does} {name}"),
                detail: policy.name.clone(),
                at: policy.at.clone(),
            });
        }
    }

    /// What code asks of a table that nobody may do: it gets nothing back,
    /// and no error either. Code that may step past the policies is not
    /// held to them.
    fn look_at_uses(&self, found: &mut Vec<Finding>) {
        let mut said = BTreeSet::new();
        for used in &self.uses {
            let What::Table(name, Some(does)) = &used.what else {
                continue;
            };
            let test = ["test", "spec", "mock", "example"];
            let Some(table) = self.schema.tables.get(name).filter(|t| t.at.is_some()) else {
                continue;
            };
            let own = self
                .edges
                .iter()
                .any(|e| e.admin && e.files.contains(&used.path));
            let aside = test.iter().any(|w| used.path.contains(w));
            if own || aside || self.is_admin(&used.path) || table.kind != TableKind::Table {
                continue;
            }
            let no = |verb: Verb| {
                Who::BOTH
                    .iter()
                    .all(|who| self.access(table, *who, verb) == Access::No)
            };
            let Some(verb) = does.needs().iter().copied().find(|v| no(*v)) else {
                continue;
            };
            if !self.serves(table) || !said.insert((name.clone(), verb)) {
                continue;
            }
            let granted = Who::BOTH.iter().any(|w| table.grants.allows(*w, verb));
            found.push(Finding {
                kind: Kind::NoPolicy,
                of: name.label(),
                grave: false,
                title: format!("No one can {} {}", in_words(verb), name.label()),
                detail: match granted {
                    true => "No policy allows it".into(),
                    false => "Not granted to the API".into(),
                },
                at: Place {
                    path: used.path.clone(),
                    line: used.line,
                },
            });
        }
    }
}

/// A verb before the table it is done to.
fn in_words(verb: Verb) -> &'static str {
    match verb {
        Verb::Read => "read",
        Verb::Insert => "add to",
        Verb::Update => "change",
        Verb::Delete => "delete from",
    }
}

/// The key that steps past every policy, where a browser gets it: named as
/// a variable the build puts in the page, or written out. What the key is,
/// is never said.
fn look_at_keys(files: &dyn Files, base: &str, found: &mut Vec<Finding>) {
    const PUBLIC: [&str; 8] = [
        "NEXT_PUBLIC_",
        "VITE_",
        "EXPO_PUBLIC_",
        "REACT_APP_",
        "NUXT_PUBLIC_",
        "GATSBY_",
        "PUBLIC_",
        "VUE_APP_",
    ];
    let mut paths: BTreeMap<String, ()> = BTreeMap::new();
    for sign in &code::SIGNS[3..] {
        for path in files.with(sign).unwrap_or_default() {
            paths.insert(path, ());
        }
    }
    for path in paths.into_keys() {
        let ours = base.is_empty() || path.starts_with(&format!("{base}/"));
        if !ours || path.ends_with(".md") || path.ends_with(".mdx") {
            continue;
        }
        let Some(text) = files.read(&path) else {
            continue;
        };
        for (n, line) in text.lines().enumerate() {
            let upper = line.to_ascii_uppercase();
            const SECRET: [&str; 4] = [
                "SERVICE_ROLE",
                "SERVICEROLE",
                "SERVICE_KEY",
                "SUPABASE_SECRET_KEY",
            ];
            let named = upper
                .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .any(|word| {
                    SECRET.iter().any(|s| word.contains(s))
                        && PUBLIC.iter().any(|p| word.starts_with(p))
                });
            let (kind, title) = match (named, written_key(line)) {
                (true, _) => (Kind::SentKey, "Secret key sent to the browser"),
                (_, true) => (Kind::WrittenKey, "Secret key written in a file"),
                _ => continue,
            };
            let file = path.rsplit('/').next().unwrap_or(&path);
            found.push(Finding {
                kind,
                of: file.to_string(),
                grave: true,
                title: title.into(),
                detail: file.to_string(),
                at: Place {
                    path: path.clone(),
                    line: n as u32 + 1,
                },
            });
            break;
        }
    }
}

/// Whether `line` has a secret key written out: a new one, or a token whose
/// role is `service_role`. The ones every local Supabase has are no secret.
fn written_key(line: &str) -> bool {
    const NEW: &str = "sb_secret_";
    const LOCAL: &str = "N7UND0UgjKTVK";
    for (at, _) in line.match_indices(NEW) {
        let key: String = line[at + NEW.len()..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        let varied: BTreeSet<char> = key.chars().collect();
        if key.len() >= 20 && varied.len() > 8 && !key.starts_with(LOCAL) {
            return true;
        }
    }
    let tokens = line.split(|c: char| !(c.is_ascii_alphanumeric() || "_-.".contains(c)));
    for token in tokens.filter(|t| t.starts_with("eyJ")) {
        let claims = token.split('.').nth(1).map(decoded).unwrap_or_default();
        if claims.contains("\"service_role\"") && !claims.contains("supabase-demo") {
            return true;
        }
    }
    false
}

/// What the base64 `text` holds, as far as it is text.
fn decoded(text: &str) -> String {
    let (mut bytes, mut bits, mut have) = (Vec::new(), 0u32, 0);
    for c in text.bytes() {
        let six = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => break,
        };
        bits = bits << 6 | six as u32;
        have += 6;
        if have >= 8 {
            have -= 8;
            bytes.push((bits >> have) as u8);
            bits &= (1 << have) - 1;
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}
