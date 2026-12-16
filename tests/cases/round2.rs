//! Second round.
use std::collections::BTreeMap;

use crate::access::access;
use crate::code::{What, uses};
use crate::project::{Files, Project, projects};
use crate::schema::{Name, Schema, Verb, Who};

const M: &str = "supabase/migrations/20240101000000_a.sql";

pub struct Folder(pub BTreeMap<String, String>);
impl Files for Folder {
    fn paths(&self) -> Vec<String> {
        self.0.keys().cloned().collect()
    }
    fn read(&self, p: &str) -> Option<String> {
        self.0.get(p).cloned()
    }
    fn with(&self, _s: &str) -> Option<Vec<String>> {
        Some(self.paths())
    }
}
pub fn project(files: &[(&str, &str)]) -> Vec<Project> {
    projects(&Folder(
        files
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
    ))
}
/// Every table's answers: "t: anon R|I|U|D ; user R|I|U|D".
pub fn answers(p: &Project) -> Vec<String> {
    p.schema
        .tables
        .values()
        .map(|t| {
            let row = |who| {
                Verb::ALL
                    .iter()
                    .map(|v| p.access(t, who, *v).words())
                    .collect::<Vec<_>>()
                    .join(" | ")
            };
            format!(
                "{}: anon {} ;; user {}",
                t.name.label(),
                row(Who::Anon),
                row(Who::User)
            )
        })
        .collect()
}
fn run(sql: &str) -> Schema {
    let mut s = Schema::default();
    s.run(M, sql);
    s
}
fn of(s: &Schema, t: &str, who: Who, verb: Verb) -> String {
    access(s, s.find(&Name::of_label(t)).expect("table"), who, verb).words()
}
const POSTS: &str = "create table posts (id uuid primary key, user_id uuid, status text);
alter table posts enable row level security;\n";

#[test]
fn dump_projects() {
    let saas = include_str!("saas.sql");
    let flutter = include_str!("flutter.sql");
    let py = include_str!("py.sql");
    for (name, sql) in [("saas", saas), ("flutter", flutter), ("py", py)] {
        let ps = project(&[(M, sql)]);
        eprintln!("== {name}");
        for a in answers(&ps[0]) {
            eprintln!("{a}");
        }
        for f in &ps[0].findings {
            eprintln!("  FINDING {} | {}", f.title, f.detail);
        }
    }
}

// ---- DO blocks ---------------------------------------------------------

#[test]
fn loop_over_query_skipping_one_listed_table() {
    // The loop disables RLS on every public table but `audit`; the program
    // only doubts `audit`, and still says the others are closed.
    let s = run(&format!(
        "{POSTS}create table audit (id int); alter table audit enable row level security;
do $$ declare t text; begin
  for t in select tablename from pg_tables where schemaname = 'public' loop
    if t = 'audit' then continue; end if;
    execute format('alter table %I disable row level security', t);
  end loop;
end $$;"
    ));
    assert_ne!(of(&s, "posts", Who::Anon, Verb::Read), "No");
}

#[test]
fn written_loop_with_a_condition() {
    // Only `posts` gets its RLS turned on; `drafts` stays open, or at the
    // least is not said to be closed.
    let s = run("create table posts (id int); create table drafts (id int);
do $$ declare t text; begin
  foreach t in array array['posts', 'drafts'] loop
    if t = 'posts' then
      execute format('alter table %I enable row level security', t);
    end if;
  end loop;
end $$;");
    assert_ne!(of(&s, "drafts", Who::Anon, Verb::Read), "No");
}

// ---- policies ----------------------------------------------------------

#[test]
fn email_not_null_is_not_every_signed_in_user() {
    // Anonymous sign-ins and phone users are `authenticated` with no email.
    let s = run(&format!(
        "{POSTS}create policy p on posts for select to authenticated using (auth.jwt() ->> 'email' is not null);"
    ));
    assert_ne!(of(&s, "posts", Who::User, Verb::Read), "All rows");
}

#[test]
fn inherited_column_shadows_parameter() {
    // `members` has user_id from `base` (INHERITS); in the SQL function the
    // column wins, so the test is members.user_id = members.user_id.
    let s = run(&format!(
        "{POSTS}create table base (user_id uuid);
create table members (team_id uuid) inherits (base);
create function in_any_team(user_id uuid) returns boolean language sql as $$
  select exists (select 1 from members where members.user_id = user_id) $$;
create policy p on posts for select using (in_any_team(auth.uid()));"
    ));
    assert_ne!(of(&s, "posts", Who::Anon, Verb::Read), "No");
}

#[test]
fn named_arguments_and_positional_references() {
    // is_public(r => 'public', uid => auth.uid()): $1 is r = 'public'.
    let s = run(&format!("{POSTS}create function is_public(r text, uid uuid) returns boolean language sql as $$ select $1 = 'public' $$;
create policy p on posts for select using (is_public(uid => auth.uid(), r => 'public'));"));
    assert_ne!(of(&s, "posts", Who::Anon, Verb::Read), "No");
}

// ---- code --------------------------------------------------------------

fn said(path: &str, text: &str) -> Vec<String> {
    let known = |n: &Name| ["posts", "messages"].contains(&n.name.as_str());
    uses(path, text, &known)
        .into_iter()
        .map(|u| match u.what {
            What::Table(n, d) => format!("{} {}", n.label(), d.map_or("-", |d| d.title())),
            other => format!("{other:?}"),
        })
        .collect()
}

#[test]
fn realtime_with_the_clients_constants() {
    let s = said(
        "a.ts",
        "import { REALTIME_LISTEN_TYPES } from '@supabase/supabase-js'\nsupabase.channel('x').on(REALTIME_LISTEN_TYPES.POSTGRES_CHANGES, { event: '*', schema: 'public', table: 'messages' }, f).subscribe()",
    );
    assert!(s.iter().any(|x| x == "messages Realtime"), "{s:?}");
}

#[test]
fn next_server_import_is_not_the_admin_client() {
    // utils/supabase/server.ts holds the service key; a route that imports
    // only next/server is not an admin, so its read of `posts` is held to
    // the policies.
    let ps = project(&[
        (
            M,
            "create table posts (id int); alter table posts enable row level security;",
        ),
        (
            "utils/supabase/server.ts",
            "export const admin = () => createClient(url, process.env.SUPABASE_SERVICE_ROLE_KEY!)",
        ),
        (
            "app/api/posts/route.ts",
            "import { NextResponse } from 'next/server'\nimport { createBrowserClient } from '@supabase/ssr'\nconst supabase = createBrowserClient(url, anon)\nexport async function GET() { return NextResponse.json(await supabase.from('posts').select()) }",
        ),
    ]);
    assert!(!ps[0].is_admin("app/api/posts/route.ts"));
}

#[test]
fn template_inside_template_hides_a_comment() {
    let s = said(
        "a.ts",
        "import { supabase } from './supabase'\nconst a = `x ${`y`} z`;\n// await supabase.from('posts').delete()\n",
    );
    assert!(s.is_empty(), "{s:?}");
}

// ---- cut and odd input -------------------------------------------------

const CODE: &str = r#"import { createClient } from '@supabase/supabase-js'
const supabase = createClient<Database>(url, key)
// await supabase.from('posts').delete()
/* block */ const { data } = await supabase?.from<Post>(`posts`).select('*, teams(name)').eq('id', 1)
await supabase.schema('api').rpc('nearby', { lat })
await supabase.functions.invoke('send-mail/x?y', { body })
await supabase.storage.from('avatars').upload(p, f)
supabase.channel('x').on('postgres_changes', { event: '*', schema: 'public', table: 'messages' }, (p) => {}).subscribe()
fetch(`${url}/functions/v1/hello`)
const t = `a ${b} c`; const s = "it's"; const r = /"'`/
"#;
const PY: &str = "from supabase import create_client\n\"\"\"doc supabase.table('x')\"\"\"\nsupabase.table('posts').insert({'a': 1}).execute()  # c\nsupabase.storage.from_('avatars')\nchannel.on_postgres_changes('*', schema='public', table='messages', callback=cb)\n";
const DART: &str = "await supabase.from('posts').stream(primaryKey: ['id']);\nsupabase.channel('c').onPostgresChanges(event: PostgresChangeEvent.all, schema: 'public', table: 'messages', callback: (p) {}).subscribe();\n";
const KT: &str = "val f = channel.postgresChangeFlow<PostgresAction.Insert>(schema = \"public\") { table = \"messages\" }\nsupabase.from(\"posts\").select()\n";
const TOML: &str = "[api]\nschemas = [\n \"public\", # c\n \"api\"\n]\n[functions.\"send-mail\"]\nverify_jwt = false\nentrypoint = './index.ts'\n[storage.buckets.avatars]\npublic = true\n";
const ODD_SQL: &str = "\u{feff}create table \"My T\" (id int);\r\nselect E'a\\'b', $tag$ x $$ y $tag$, $1, U&'\\0041';\r\ndo $$ begin for t in select 1 loop end loop; foreach t in array array['a'] loop execute format('%', t); end loop; end $$;\ncreate function f(a int default 1, out b int) returns int language plpgsql strict as $f$ begin return a; end $f$;\ncreate policy p on \"My T\" as restrictive for all to public using (exists (select 1 from x where y = auth.uid()) = false) with check (not (auth.uid() not in (select 1)));\ngrant select (id), update on all tables in schema public to anon with grant option;\nalter default privileges in schema public, api revoke all on tables from public;\n/* open";

fn cuts(text: &str, mut each: impl FnMut(&str)) {
    for i in 0..=text.len() {
        if text.is_char_boundary(i) {
            each(&text[..i]);
            each(&text[i..]);
        }
    }
}

#[test]
fn every_cut_of_every_input() {
    let saas = include_str!("saas.sql");
    let known = |_: &Name| true;
    for sql in [
        saas,
        include_str!("flutter.sql"),
        include_str!("py.sql"),
        ODD_SQL,
    ] {
        cuts(sql, |s| {
            let mut schema = Schema::default();
            schema.run(M, s);
            for t in schema.tables.values() {
                for who in [Who::Anon, Who::User] {
                    for v in Verb::ALL {
                        access(&schema, t, who, v);
                    }
                }
                crate::access::label(&schema, t);
            }
        });
    }
    for (path, code) in [
        ("a.ts", CODE),
        ("a.py", PY),
        ("a.dart", DART),
        ("a.kt", KT),
        ("a.vue", CODE),
        ("a.swift", DART),
    ] {
        cuts(code, |s| {
            uses(path, s, &known);
        });
    }
    cuts(TOML, |s| {
        crate::config::Config::read("supabase/config.toml", s);
    });
}

#[test]
fn odd_bytes_everywhere() {
    let mut x: u64 = 0x9e3779b97f4a7c15;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let alphabet: Vec<&str> = vec![
        "$",
        "$$",
        "$a$",
        "'",
        "\"",
        "`",
        "(",
        ")",
        "[",
        "]",
        "{",
        "}",
        "/*",
        "*/",
        "--",
        "//",
        "#",
        "\"\"\"",
        "\n",
        "\r\n",
        "\\",
        ";",
        ",",
        ".",
        "::",
        "->>",
        "%I",
        "%",
        "é ",
        "\u{feff} ",
        "日 ",
        "create ",
        "table ",
        "policy ",
        "on ",
        "do ",
        "for ",
        "foreach ",
        "loop ",
        "end ",
        "array",
        "execute ",
        "format",
        "grant ",
        "revoke ",
        "select ",
        "from ",
        "where ",
        "exists",
        "not ",
        "in ",
        "and ",
        "or ",
        "auth.uid()",
        "auth.role()",
        "=",
        "<>",
        "all ",
        "any",
        "case ",
        "is ",
        "null ",
        "using ",
        "with check ",
        "x ",
        "t ",
        "'posts'",
        ".from(",
        ".table(",
        ".rpc(",
        ".invoke(",
        "storage",
        "supabase",
        "postgres_changes",
        "onPostgresChanges(",
        "table:",
        "table=",
        "schema(",
        "<",
        ">",
        "?",
        "!",
        "functions/v1/",
        "[api]",
        "schemas = [",
        "[functions.x]",
        "verify_jwt = false",
        "language sql ",
        "strict ",
        "returns ",
        "as ",
        "function f(",
        "inherits",
        "cascade",
        "drop ",
        "alter ",
        "default privileges ",
        "set search_path = ",
        "insert into storage.buckets (id, public) values ",
        "values ",
    ];
    for _ in 0..3000 {
        let n = (next() % 60) as usize;
        let s: String = (0..n)
            .map(|_| alphabet[(next() % alphabet.len() as u64) as usize])
            .collect();
        let mut schema = Schema::default();
        schema.run(M, &s);
        for t in schema.tables.values() {
            for who in [Who::Anon, Who::User] {
                for v in Verb::ALL {
                    access(&schema, t, who, v);
                }
            }
        }
        for p in ["a.ts", "a.py", "a.dart", "a.kt", "a.vue"] {
            uses(p, &s, &|_| true);
        }
        crate::config::Config::read("supabase/config.toml", &s);
        project(&[
            (M, &s),
            ("supabase/config.toml", &s),
            ("app/a.ts", &s),
            ("supabase/functions/x/index.ts", &s),
        ]);
    }
}

#[test]
fn chinese_comment_before_postgres() {
    said("a.ts", "// 监听postgres的变化\n");
}

#[test]
fn glued_multibyte() {
    let parts = [
        "日",
        "é",
        "ü",
        "\u{feff}",
        ".from(",
        ".table(",
        "'posts'",
        "\"x\"",
        ")",
        "(",
        "supabase",
        ".storage",
        ".schema(",
        ".rpc(",
        ".invoke(",
        "functions",
        "<",
        ">",
        "table",
        ":",
        "=",
        "'",
        "`",
        "${",
        "}",
        "{",
        "//",
        "/*",
        "\"\"\"",
        "#",
        "\n",
        "?",
        "!",
        "functions/v1/",
        "on",
        "_postgres_changes",
        "Postgres",
        "ostgres",
        "select(",
        "\\",
    ];
    let mut x: u64 = 7;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    for _ in 0..20000 {
        let n = (next() % 25) as usize;
        let s: String = (0..n)
            .map(|_| parts[(next() % parts.len() as u64) as usize])
            .collect();
        for p in ["a.ts", "a.py", "a.dart", "a.kt", "a.vue"] {
            let r = std::panic::catch_unwind(|| {
                uses(p, &s, &|_| true);
            });
            assert!(r.is_ok(), "{p}: {s:?}");
        }
        let mut schema = Schema::default();
        schema.run(M, &s);
    }
}

fn timed(what: &str, f: impl FnOnce()) -> f64 {
    let t = std::time::Instant::now();
    f();
    let s = t.elapsed().as_secs_f64();
    eprintln!("{what}: {s:.2}s");
    s
}

#[test]
fn big_do_block() {
    let mut sql = String::from("do $$ declare r record; begin\n");
    while sql.len() < 1_000_000 {
        sql.push_str("  for r in select tablename from pg_tables where schemaname = 'public' loop execute format('grant select on %I to anon', r.tablename); end loop;\n");
    }
    sql.push_str("end $$;\n");
    assert!(
        timed("do block 1MB", || {
            run(&sql);
        }) < 5.0
    );
}

#[test]
fn big_written_loops() {
    let mut sql = String::from("do $$ declare t text; begin\n");
    while sql.len() < 1_000_000 {
        sql.push_str("  foreach t in array array['a','b'] loop execute format('alter table %I enable row level security', t); end loop;\n");
    }
    sql.push_str("end $$;\n");
    assert!(
        timed("written loops 1MB", || {
            run(&sql);
        }) < 5.0
    );
}

#[test]
fn big_many_do_blocks_many_tables() {
    let mut sql = String::new();
    for n in 0..5000 {
        sql.push_str(&format!("create table t{n} (id int);\n"));
    }
    while sql.len() < 4_000_000 {
        sql.push_str("do $$ begin execute 'alter table ' || quote_ident(tg_table) || ' enable row level security'; end $$;\n");
    }
    assert!(
        timed("blocks x tables 4MB", || {
            run(&sql);
        }) < 5.0
    );
}
