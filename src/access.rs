//! Who can do what to a table, worked out from its grants and its policies
//! and said in a few words: "All rows", "Own rows", "Own rows where status
//! = 'draft'". A condition that cannot be worked out is said as it is
//! written; it is never taken for a yes or a no.

use crate::lex::{self, Kind, Token};
use crate::schema::{self, Function, Policy, Schema, Security, Table, TableKind, Verb, Who};

/// What someone may do with a table's rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Access {
    /// None of them.
    No,
    /// Every one.
    All,
    /// The ones that are theirs: a column holds their user's id.
    Own,
    /// The ones this is true of, in words or as the policy writes it.
    Some(String),
    /// The project does not say.
    Unknown,
}

impl Access {
    /// What it is, for a reader.
    pub fn words(&self) -> String {
        match self {
            Access::No => "No".into(),
            Access::All => "All rows".into(),
            Access::Own => "Own rows".into(),
            Access::Some(which) => {
                let mut chars = which.chars();
                let ours = ["own rows", "through ", "as its "];
                let ours = ours.iter().any(|w| which.starts_with(w));
                match chars.next() {
                    Some(first) if ours => first.to_uppercase().chain(chars).collect(),
                    _ => which.clone(),
                }
            }
            Access::Unknown => "Unknown".into(),
        }
    }
}

/// What a condition comes to for someone, before any row is looked at.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Is {
    True,
    False,
    /// Neither: PostgreSQL's `NULL`, which lets nothing through.
    Null,
    /// False or `NULL`: lets nothing through, but its opposite may.
    Never,
    /// True of the rows that are theirs.
    Own,
    /// True of some rows, by the condition in words.
    Some(String),
}

impl Is {
    fn lets_none(&self) -> bool {
        matches!(self, Is::False | Is::Null | Is::Never)
    }

    fn words(&self) -> String {
        match self {
            Is::Own => "own rows".into(),
            Is::Some(words) => words.clone(),
            Is::True => "true".into(),
            _ => "false".into(),
        }
    }
}

/// How deep a policy may lean on functions that lean on others.
const DEEPEST: usize = 4;

/// One who asks, and what is known where a condition is read.
#[derive(Clone)]
struct Ask<'a> {
    who: Who,
    schema: &'a Schema,
    /// The parameters that hold the user's id, inside a function.
    ids: Vec<String>,
    depth: usize,
}

/// What `who` may do with the rows of `table`.
pub fn access(schema: &Schema, table: &Table, who: Who, verb: Verb) -> Access {
    let allowed = table.grants.allows(who, verb);
    if !allowed && !table.given {
        return Access::No;
    }
    let found = granted(schema, table, who, verb);
    let unsure = if allowed { table.taken } else { table.given };
    match unsure && found != Access::No {
        true => Access::Unknown,
        false => found,
    }
}

/// What `who` may do with them where the role is granted it.
fn granted(schema: &Schema, table: &Table, who: Who, verb: Verb) -> Access {
    if table.kind != TableKind::Table {
        return match verb {
            // What a view may write is its tables' affair.
            Verb::Read if table.invoker => Access::Some("as its tables allow".into()),
            Verb::Read => Access::All,
            _ => Access::Unknown,
        };
    }
    if table.at.is_none() || table.security == Security::Unknown {
        return Access::Unknown;
    }
    // A row is found before it is changed, so nobody changes one they may
    // not read: the API never sends a change that says of no row which.
    let finds = matches!(verb, Verb::Update | Verb::Delete);
    if finds && !table.grants.allows(who, Verb::Read) && !table.given {
        return Access::No;
    }
    if table.security == Security::Off {
        return Access::All;
    }
    let ask = Ask {
        who,
        schema,
        ids: Vec::new(),
        depth: 0,
    };
    let policies = |surely: bool| -> Access {
        let of = |verb: Verb| {
            let kept = |p: &&Policy| !(surely && p.doubtful);
            ask.policies(table.policies.iter().filter(kept), verb)
        };
        let found = match finds {
            true => within(of(Verb::Read), of(verb)),
            false => of(verb),
        };
        match found {
            Is::True => Access::All,
            Is::Own => Access::Own,
            Is::Some(words) => Access::Some(words),
            _ => Access::No,
        }
    };
    let found = policies(false);
    let more = table.more_policies && found != Access::All;
    let less = table.policies.iter().any(|p| p.doubtful) && found != policies(true);
    match more || less {
        true => Access::Unknown,
        false => found,
    }
}

/// `change`, of the rows that `read` finds. Said as it is where every row
/// it lets through is one of those.
fn within(read: Is, change: Is) -> Is {
    if read.lets_none() || change.lets_none() {
        return Is::False;
    }
    if read == Is::True || read == change {
        return change;
    }
    let found = read.words();
    let found = alternatives(&found);
    let among = |words: &str| {
        let own = words.starts_with("own rows where ") && found.contains(&"own rows");
        own || found.contains(&words)
    };
    let words = change.words();
    match change != Is::True && alternatives(&words).into_iter().all(among) {
        true => change,
        false => all(vec![read, change]),
    }
}

/// `words` at each `or` of its own, outside parentheses and strings.
fn alternatives(words: &str) -> Vec<&str> {
    let (mut out, mut from) = (Vec::new(), 0);
    let (mut depth, mut string) = (0usize, false);
    for (i, c) in words.char_indices() {
        match c {
            '\'' => string = !string,
            '(' if !string => depth += 1,
            ')' if !string => depth = depth.saturating_sub(1),
            ' ' if !string && depth == 0 && i >= from && words[i..].starts_with(" or ") => {
                out.push(&words[from..i]);
                from = i + 4;
            }
            _ => {}
        }
    }
    out.push(&words[from..]);
    out
}

/// `OR`: what one of them lets through.
fn any(each: Vec<Is>) -> Is {
    if each.contains(&Is::True) {
        return Is::True;
    }
    let null = each.iter().any(|is| matches!(is, Is::Null | Is::Never));
    let mut some: Vec<String> = Vec::new();
    let mut own = 0;
    for is in each.iter().filter(|is| !is.lets_none()) {
        own += (*is == Is::Own) as usize;
        if !some.contains(&is.words()) {
            some.push(is.words());
        }
    }
    // Last, or what comes after it would read as more of its `where`.
    some.sort_by_key(|words| words.starts_with("own rows where"));
    match some.len() {
        0 if null => Is::Never,
        0 => Is::False,
        _ if own > 0 && some.len() == 1 => Is::Own,
        _ => Is::Some(some.join(" or ")),
    }
}

/// `AND`: what every one of them lets through.
fn all(mut each: Vec<Is>) -> Is {
    if each.contains(&Is::False) {
        return Is::False;
    }
    if each.iter().any(Is::lets_none) {
        return Is::Never;
    }
    each.retain(|is| *is != Is::True);
    let own = each.contains(&Is::Own);
    let mut some: Vec<String> = Vec::new();
    for is in &each {
        if let Is::Some(words) = is {
            // `a or b` is one of several here.
            let words = match each.len() > 1 && words.contains(" or ") {
                true => format!("({words})"),
                false => words.clone(),
            };
            if !some.contains(&words) {
                some.push(words);
            }
        }
    }
    match (own, some.is_empty()) {
        (true, true) => Is::Own,
        (false, true) => Is::True,
        (true, false) => Is::Some(format!("own rows where {}", some.join(" and "))),
        (false, false) => Is::Some(some.join(" and ")),
    }
}

impl Ask<'_> {
    /// What `policies` let through for `verb`: one of those that allow, and
    /// every one of those that narrow.
    fn policies<'p>(&self, policies: impl Iterator<Item = &'p Policy>, verb: Verb) -> Is {
        let ours = policies.filter(|p| p.is_for(self.who) && p.verb.is_none_or(|v| v == verb));
        let (narrow, allow): (Vec<_>, Vec<_>) = ours.partition(|p| p.restrictive);
        let of = |p: &&Policy| self.policy(p, verb);
        let mut every = vec![any(allow.iter().map(of).collect())];
        every.extend(narrow.iter().map(of));
        all(every)
    }

    /// What `policy` lets through for `verb`.
    fn policy(&self, policy: &Policy, verb: Verb) -> Is {
        // PostgreSQL lets nothing through a policy that does not say what
        // it allows, and one that narrows but does not say how is no limit.
        let is = |condition: &Option<Vec<Token>>| match condition {
            Some(t) => self.is(t),
            None if policy.restrictive => Is::True,
            None => Is::False,
        };
        let written = policy.check.is_some();
        match verb {
            Verb::Read | Verb::Delete => is(&policy.using),
            // One for everything that says nothing of new rows asks of them
            // what it asks of the old.
            Verb::Insert if written => is(&policy.check),
            Verb::Insert => is(&policy.using),
            Verb::Update if written => {
                let (old, new) = (is(&policy.using), is(&policy.check));
                match old == new {
                    true => old,
                    false => all(vec![old, new]),
                }
            }
            Verb::Update => is(&policy.using),
        }
    }

    /// What the condition `t` comes to.
    fn is(&self, t: &[Token]) -> Is {
        let t = bare(t);
        let either = parts(t, "or");
        if either.len() > 1 {
            return any(either.into_iter().map(|t| self.is(t)).collect());
        }
        let both = parts(t, "and");
        if both.len() > 1 {
            return all(both.into_iter().map(|t| self.is(t)).collect());
        }
        let as_written = || Is::Some(lex::written(t));
        if t.first().is_some_and(|t| t.is_word("not")) {
            return match self.is(&t[1..]) {
                Is::True => Is::False,
                Is::False => Is::True,
                Is::Null => Is::Null,
                _ => as_written(),
            };
        }
        if let [one] = t {
            return match one {
                one if one.is_word("true") => Is::True,
                one if one.is_word("false") => Is::False,
                one if one.is_word("null") => Is::Null,
                _ => as_written(),
            };
        }
        // The whole of it: `exists (…) = false` is another thing.
        let exists = t.len() > 1 && t[0].is_word("exists") && t[1].is_mark("(");
        if exists && lex::group_end(t, 1) == t.len() {
            return match self.finds_none(inside(&t[1..])) {
                true => Is::False,
                false => self.through(inside(&t[1..])).unwrap_or_else(as_written),
            };
        }
        self.compared(t)
            .or_else(|| self.called(t))
            .unwrap_or_else(as_written)
    }

    /// What a comparison comes to, where who asks settles it or makes the
    /// rows theirs.
    fn compared(&self, t: &[Token]) -> Option<Is> {
        let user = self.who == Who::User;
        // `auth.uid() is not null`: whether someone is signed in.
        if let Some(i) = lex::find_outside(t, 0, |t| t.is_word("is")) {
            let not = t.get(i + 1)?.is_word("not");
            let null = t.get(i + 1 + not as usize)?.is_word("null");
            let last = i + 2 + not as usize == t.len();
            // Someone signed in may have no email: by phone, or as nobody.
            let told = self.id(&t[..i]) || !user && self.email(&t[..i]);
            if null && last && told {
                return Some(if user == not { Is::True } else { Is::False });
            }
            return None;
        }
        if let Some(i) = lex::find_outside(t, 0, |t| t.is_word("in")) {
            let not = i > 0 && t[i - 1].is_word("not");
            let (left, list) = (&t[..i - not as usize], t.get(i + 1..)?);
            let list = inside(list);
            if self.role(left) {
                let named = schema::split(list, ",")
                    .iter()
                    .any(|v| literal(v).is_some_and(|v| v == self.who.role()));
                return Some(if named == not { Is::False } else { Is::True });
            }
            let query = list.first().is_some_and(|t| t.is_word("select"));
            if query && self.finds_none(list) {
                return Some(if not { Is::True } else { Is::False });
            }
            // Nobody's id is in no list. That it is in none is true of an
            // empty one, which a query may give.
            if !user && (self.id(left) || self.email(left)) && !(query && not) {
                return Some(Is::Never);
            }
            return match query && !not {
                true => self.through(list),
                false => None,
            };
        }
        const COMPARE: [&str; 7] = ["=", "<>", "!=", "<", ">", "<=", ">="];
        let i = lex::find_outside(t, 0, |t| COMPARE.iter().any(|op| t.is_mark(op)))?;
        let (left, op, right) = (&t[..i], t[i].text.as_str(), &t[i + 1..]);
        for (one, other) in [(left, right), (right, left)] {
            if self.role(one) {
                let same = literal(other)? == self.who.role();
                return match op {
                    "=" => Some(if same { Is::True } else { Is::False }),
                    "<>" | "!=" => Some(if same { Is::False } else { Is::True }),
                    _ => None,
                };
            }
            if self.id(one) || self.email(one) {
                // Nobody's id is equal to nothing, and to no column. Of
                // every one of none, anything is true.
                if !user {
                    let of = |word: &str| other.first().is_some_and(|t| t.is_word(word));
                    return match of("any") || of("some") {
                        true => Some(Is::Never),
                        false => (!of("all")).then_some(Is::Null),
                    };
                }
                return (op == "=" && column(other)).then_some(Is::Own);
            }
        }
        // `1 = 1`
        let same = match (bare(left), bare(right)) {
            ([a], [b]) if a.kind == Kind::Text && b.kind == Kind::Text => a.text == b.text,
            ([a], [b]) if a.kind == Kind::Number && b.kind == Kind::Number => {
                a.text.parse::<f64>().ok()? == b.text.parse::<f64>().ok()?
            }
            _ => return None,
        };
        (op == "=").then_some(if same { Is::True } else { Is::False })
    }

    /// What a call to one of the project's own functions comes to, where
    /// the function is one query: `is_member(team_id)`. Only a yes or a no
    /// for everyone is taken from it; else the call says it best.
    fn called(&self, t: &[Token]) -> Option<Is> {
        let open = t.iter().position(|t| t.is_mark("("))?;
        if self.depth == DEEPEST || lex::group_end(t, open) != t.len() {
            return None;
        }
        let name = match &t[..open] {
            [name] => format!("public.{}", name.name()?),
            [schema, dot, name] if dot.is_mark(".") => {
                format!("{}.{}", schema.name()?, name.name()?)
            }
            _ => return None,
        };
        let function: &Function = self.schema.functions.get(&schema::Name::of_label(&name))?;
        let given = schema::split(inside(&t[open..]), ",");
        let mut ids = Vec::new();
        let mut null = false;
        for (n, value) in given.iter().enumerate() {
            // `user_id := auth.uid()`, `user_id => auth.uid()`
            let (param, value) = match value {
                [name, is, rest @ ..] if is.is_mark(":=") => (name.name()?, rest),
                [name, is, to, rest @ ..] if is.is_mark("=") && to.is_mark(">") => {
                    (name.name()?, rest)
                }
                _ => (function.params.get(n).cloned().unwrap_or_default(), *value),
            };
            let nobody = self.who == Who::Anon && (self.id(value) || self.email(value));
            null |= nobody || matches!(bare(value), [one] if one.is_word("null"));
            if self.id(value) {
                // `$1` is the first it takes, wherever the call gives it.
                let place = function.params.iter().position(|p| *p == param);
                ids.push(format!("${}", place.unwrap_or(n) + 1));
                ids.push(param);
            }
        }
        if function.strict && null {
            return Some(Is::Null);
        }
        let inner = Ask {
            ids,
            depth: self.depth + 1,
            ..self.clone()
        };
        let query = bare(function.query.as_deref()?);
        let select = query.first().is_some_and(|t| t.is_word("select"));
        let from = lex::find_outside(query, 0, |t| t.is_word("from")).is_some();
        let is = match (select, from) {
            // A query with no row answers null.
            (true, true) if inner.finds_none(query) => Is::Null,
            (true, true) => return None,
            _ => inner.is(query),
        };
        matches!(is, Is::True | Is::False | Is::Null | Is::Never).then_some(is)
    }

    /// Whether the query `t` finds no row for who asks: nothing passes its
    /// `WHERE`.
    fn finds_none(&self, t: &[Token]) -> bool {
        let t = bare(t);
        if !t.first().is_some_and(|t| t.is_word("select")) {
            return false;
        }
        const JOINED: [&str; 3] = ["union", "intersect", "except"];
        const COUNTED: [&str; 8] = [
            "count",
            "sum",
            "max",
            "min",
            "bool_or",
            "bool_and",
            "array_agg",
            "coalesce",
        ];
        let whole = lex::find_outside(t, 0, |t| JOINED.iter().any(|w| t.is_word(w))).is_none();
        let from = lex::find_outside(t, 0, |t| t.is_word("from")).unwrap_or(t.len());
        // `count(*)` of nothing is a row.
        let counts = t[..from]
            .iter()
            .any(|t| COUNTED.iter().any(|w| t.is_word(w)));
        let Some(when) = lex::find_outside(t, 0, |t| t.is_word("where")) else {
            return false;
        };
        const AFTER: [&str; 8] = [
            "group", "having", "order", "limit", "offset", "fetch", "for", "window",
        ];
        let end = lex::find_outside(t, when + 1, |t| AFTER.iter().any(|w| t.is_word(w)));
        let inner = self.among(&t[from..when]);
        whole && !counts && inner.is(&t[when + 1..end.unwrap_or(t.len())]).lets_none()
    }

    /// Who asks, as a query's `WHERE` reads it, whose `FROM` is `from`: a
    /// column there has its name before a parameter does.
    fn among(&self, from: &[Token]) -> Self {
        let mut inner = self.clone();
        if inner.ids.is_empty() {
            return inner;
        }
        // Of a query in it, or a function's rows, the columns are not known.
        let joins = ["on", "and", "or", "using", "join", "from", "not"];
        let made = from.iter().any(|t| t.is_word("select"))
            || from.windows(2).any(|w| {
                let called = w[0].name().is_some_and(|n| !joins.contains(&n.as_str()));
                called && w[1].is_mark("(")
            });
        let tables = schema::read_tables(from, "public");
        let columns: Option<Vec<&str>> = tables
            .iter()
            .map(|name| {
                let table = self.schema.find(name)?;
                (!table.columns.is_empty() && !table.more_columns).then_some(&table.columns)
            })
            .collect::<Option<Vec<_>>>()
            .filter(|tables| !tables.is_empty() && !made)
            .map(|tables| {
                tables
                    .into_iter()
                    .flatten()
                    .map(|c| c.name.as_str())
                    .collect()
            });
        inner.ids.retain(|id| {
            // Named so as to be no column's.
            let apart = id.starts_with('_') || id.starts_with("p_");
            let taken = columns
                .as_ref()
                .map_or(!apart, |c| c.contains(&id.as_str()));
            id.starts_with('$') || !taken
        });
        inner
    }

    /// Rows theirs by way of another table, where the user's id is looked
    /// for in one: "through team_members".
    fn through(&self, query: &[Token]) -> Option<Is> {
        let mentions = query.windows(3).enumerate().any(|(i, w)| {
            w[0].name().is_some_and(|n| n == "auth")
                && w[1].is_mark(".")
                && w[2].name().is_some_and(|n| n == "uid")
                && query.get(i + 3).is_some_and(|t| t.is_mark("("))
        });
        let tables = schema::read_tables(query, "public");
        if !mentions || tables.is_empty() {
            return None;
        }
        let names: Vec<String> = tables.iter().map(schema::Name::label).collect();
        Some(Is::Some(format!("through {}", names.join(" and "))))
    }

    /// Whether `t` is the id of who asks: `auth.uid()`, the token's `sub`,
    /// or a parameter that holds it.
    fn id(&self, t: &[Token]) -> bool {
        let t = bare(t);
        let param = match t {
            [one] => one.name().is_some_and(|n| self.ids.contains(&n)),
            [dollar, n] if dollar.is_mark("$") => self.ids.contains(&format!("${}", n.text)),
            _ => false,
        };
        param || is_call(t, "uid") || claim(t).as_deref() == Some("sub")
    }

    fn email(&self, t: &[Token]) -> bool {
        is_call(bare(t), "email") || claim(bare(t)).as_deref() == Some("email")
    }

    fn role(&self, t: &[Token]) -> bool {
        is_call(bare(t), "role") || claim(bare(t)).as_deref() == Some("role")
    }
}

/// Whether `t` is `auth.<function>()`.
fn is_call(t: &[Token], function: &str) -> bool {
    matches!(t, [auth, dot, name, open, close]
        if auth.name().is_some_and(|n| n == "auth")
            && dot.is_mark(".")
            && name.name().is_some_and(|n| n == function)
            && open.is_mark("(")
            && close.is_mark(")"))
}

/// The claim of the user's token `t` reads: `auth.jwt() ->> 'email'`.
fn claim(t: &[Token]) -> Option<String> {
    let (key, rest) = t.split_last()?;
    let (arrow, token) = rest.split_last()?;
    (key.kind == Kind::Text && arrow.is_mark("->>") && is_call(bare(token), "jwt"))
        .then(|| key.text.clone())
}

/// What the literal `t` says.
fn literal(t: &[Token]) -> Option<&str> {
    match bare(t) {
        [one] if one.kind == Kind::Text => Some(&one.text),
        _ => None,
    }
}

/// Whether `t` is a column, by itself or with its table's name.
fn column(t: &[Token]) -> bool {
    let t = bare(t);
    let words = ["true", "false", "null"];
    !t.is_empty()
        && t.len() % 2 == 1
        && t.iter().enumerate().all(|(i, token)| match i % 2 {
            0 => token.name().is_some() && !words.iter().any(|w| token.is_word(w)),
            _ => token.is_mark("."),
        })
}

/// What the parentheses `t` starts with hold.
fn inside(t: &[Token]) -> &[Token] {
    match t.first() {
        Some(open) if open.is_mark("(") => {
            let end = lex::group_end(t, 0);
            &t[1..(end - 1).max(1)]
        }
        _ => t,
    }
}

/// `t` without what changes nothing: parentheses around the whole, a type
/// it is read as, and the `select` Supabase advises around `auth.uid()` so
/// that it is asked once.
fn bare(t: &[Token]) -> &[Token] {
    let mut t = t;
    loop {
        let before = t.len();
        if t.first().is_some_and(|t| t.is_mark("(")) && lex::group_end(t, 0) == t.len() {
            t = inside(t);
        }
        if let Some(i) = last_outside(t, "::") {
            // A type is a name, its length and `[]`: nothing that compares.
            let typed = t[i + 1..].iter().all(|t| {
                matches!(t.kind, Kind::Word | Kind::Quoted | Kind::Number)
                    && !COMPARING.iter().any(|w| t.is_word(w))
                    || [".", "(", ")", "[", "]"].iter().any(|m| t.is_mark(m))
            });
            // A cast binds to what it follows, so only one thing may be there.
            let apart = |t: &Token| match t.kind {
                Kind::Mark => !FITS.contains(&t.text.as_str()),
                _ => COMPARING.iter().any(|w| t.is_word(w)),
            };
            let one = lex::find_outside(&t[..i], 0, apart).is_none();
            if typed && one {
                t = &t[..i];
            }
        }
        if t.first().is_some_and(|t| t.is_word("select"))
            && lex::find_outside(t, 0, |t| t.is_word("from") || t.is_word("where")).is_none()
        {
            let end = lex::find_outside(t, 0, |t| t.is_word("as")).unwrap_or(t.len());
            t = &t[1..end];
        }
        if t.len() == before {
            return t;
        }
    }
}

/// The marks that may stand before a cast of the whole.
const FITS: [&str; 5] = [".", "(", ")", "::", ","];

/// The words that compare or join, which no type has.
const COMPARING: [&str; 12] = [
    "and", "or", "not", "is", "in", "like", "ilike", "similar", "between", "collate", "at", "any",
];

fn last_outside(t: &[Token], mark: &str) -> Option<usize> {
    let (mut from, mut last) = (0, None);
    while let Some(i) = lex::find_outside(t, from, |t| t.is_mark(mark)) {
        last = Some(i);
        from = i + 1;
    }
    last
}

/// `t` at each `word` (`and`, `or`) outside parentheses; the `and` of a
/// `BETWEEN` is the comparison's own.
fn parts<'a>(t: &'a [Token], word: &str) -> Vec<&'a [Token]> {
    let (mut out, mut from, mut at) = (Vec::new(), 0, 0);
    while let Some(i) = lex::find_outside(t, at, |t| t.is_word(word)) {
        at = i + 1;
        let between = word == "and"
            && t[from..i]
                .iter()
                .rposition(|t| t.is_word("between"))
                .is_some_and(|b| {
                    lex::find_outside(&t[from + b..i], 0, |t| t.is_word("and")).is_none()
                });
        if between {
            continue;
        }
        out.push(&t[from..i]);
        from = i + 1;
    }
    out.push(&t[from..]);
    out
}

/// Who a table lets read it, in a word or two: the label it wears in a
/// list.
pub fn label(schema: &Schema, table: &Table) -> &'static str {
    let of = |who, verb| access(schema, table, who, verb);
    let no = |who| Verb::ALL.iter().all(|v| of(who, *v) == Access::No);
    if table.kind != TableKind::Table && table.invoker && !(no(Who::Anon) && no(Who::User)) {
        return "View";
    }
    match of_both(&of(Who::Anon, Verb::Read), &of(Who::User, Verb::Read)) {
        "No One" if !(no(Who::Anon) && no(Who::User)) => "Write Only",
        who => who,
    }
}

/// Who may, from what someone not signed in and someone signed in may.
pub fn of_both(anon: &Access, user: &Access) -> &'static str {
    match (anon, user) {
        (Access::All, _) => "Anyone",
        (Access::Unknown, _) | (_, Access::Unknown) => "Unknown",
        (_, Access::All) => "Signed In",
        (Access::No, Access::Own) => "Own Rows",
        (Access::No, Access::No) => "No One",
        _ => "Some Rows",
    }
}
