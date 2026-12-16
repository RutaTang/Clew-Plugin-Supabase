//! What a review of the whole found wrong, each as what is true of it.

use std::collections::BTreeMap;

use crate::access::access;
use crate::code::{What, uses};
use crate::project::{Files, projects};
use crate::schema::{Name, Schema, Verb, Who};

const M: &str = "supabase/migrations/20240101000000_a.sql";
const TABLE: &str = "create table posts (id uuid primary key, user_id uuid, status text);
alter table posts enable row level security;\n";

fn run(sql: &str) -> Schema {
    let mut schema = Schema::default();
    schema.run(M, sql);
    schema
}

fn of(schema: &Schema, table: &str, who: Who, verb: Verb) -> String {
    let t = schema.find(&Name::of_label(table)).expect("table");
    access(schema, t, who, verb).words()
}

fn anon_reads(sql: &str) -> String {
    of(
        &run(&format!("{TABLE}{sql}")),
        "posts",
        Who::Anon,
        Verb::Read,
    )
}

// ---- policies ----------------------------------------------------------

#[test]
fn exists_compared_to_false() {
    // exists(...) = false is TRUE for anon (no row has user_id = NULL).
    let a = anon_reads(
        "create policy p on posts for select using (exists (select 1 from bans where bans.user_id = auth.uid()) = false);",
    );
    assert_ne!(a, "No");
}

#[test]
fn not_in_with_null_left_is_true_on_empty_list() {
    // NULL NOT IN (empty set) is TRUE.
    let a = anon_reads(
        "create policy p on posts for select using (auth.uid() not in (select user_id from blocked));",
    );
    assert_ne!(a, "No");
}

#[test]
fn ne_all_with_null_left_is_true_on_empty_set() {
    let a = anon_reads(
        "create policy p on posts for select using (auth.uid() <> all (select user_id from blocked));",
    );
    assert_ne!(a, "No");
}

#[test]
fn sql_function_param_shadowed_by_column() {
    // In a SQL function a column name wins over a parameter of that name:
    // roles.user_id = user_id is roles.user_id = roles.user_id.
    let a = anon_reads(
        "create table roles (user_id uuid, role text);
create function has_role(user_id uuid, r text) returns boolean language sql as $$
  select exists (select 1 from roles where roles.user_id = user_id and role = r)
$$;
create policy p on posts for select using (has_role(auth.uid(), 'admin'));",
    );
    assert_ne!(a, "No");
}

#[test]
fn strict_function_with_null_argument_is_null() {
    // STRICT + NULL argument -> NULL; NOT NULL -> NULL: no row for anon.
    let a = anon_reads(
        "create function is_banned(uid uuid) returns boolean language sql strict as $$
  select exists (select 1 from bans where user_id = uid) $$;
create policy p on posts for select using (not is_banned(auth.uid()));",
    );
    assert_ne!(a, "All rows");
}

#[test]
fn update_is_also_limited_by_select_policies() {
    // UPDATE ... WHERE (as PostgREST always sends) applies SELECT policies too.
    let s = run(&format!(
        "{TABLE}
create policy r on posts for select to authenticated using (auth.uid() = user_id);
create policy u on posts for update to authenticated using (true);"
    ));
    assert_ne!(of(&s, "posts", Who::User, Verb::Update), "All rows");
}

// ---- grants ------------------------------------------------------------

#[test]
fn revoke_from_public_keeps_direct_grant_to_anon() {
    // Supabase grants to anon directly; revoking from PUBLIC does not touch it.
    let s = run("create table posts (id int); revoke all on posts from public;");
    assert_eq!(of(&s, "posts", Who::Anon, Verb::Read), "All rows");
}

#[test]
fn column_revoke_keeps_table_privilege() {
    let s =
        run("create table posts (id int, secret text); revoke select (secret) on posts from anon;");
    assert_eq!(of(&s, "posts", Who::Anon, Verb::Read), "All rows");
}

#[test]
fn revoke_grant_option_keeps_privilege() {
    let s = run("create table posts (id int); revoke grant option for select on posts from anon;");
    assert_eq!(of(&s, "posts", Who::Anon, Verb::Read), "All rows");
}

#[test]
fn default_privileges_in_another_schema() {
    // As Supabase's docs for exposing a custom schema say to.
    let s = run("create schema api;
alter default privileges in schema api grant all on tables to anon, authenticated;
create table api.posts (id int);");
    assert_eq!(of(&s, "api.posts", Who::Anon, Verb::Read), "All rows");
}

#[test]
fn dynamic_grant_in_do_block() {
    let s = run("create schema api;
create table api.posts (id int);
do $$ declare t text; begin
  for t in select tablename from pg_tables where schemaname = 'api' loop
    execute format('grant select on api.%I to anon', t);
  end loop;
end $$;");
    assert_ne!(of(&s, "api.posts", Who::Anon, Verb::Read), "No");
}

#[test]
fn search_path_user_then_public() {
    // No schema named "$user" (postgres) exists: tables go to public.
    let s = run("set search_path = \"$user\", public;\ncreate table posts (id int);");
    assert_eq!(
        of(&s, "posts", Who::Anon, Verb::Read),
        "All rows",
        "{:?}",
        s.tables.keys()
    );
}

#[test]
fn bom_does_not_hide_first_statement() {
    let mut s = Schema::default();
    s.run(
        "supabase/migrations/20240101000000_a.sql",
        "create table posts (id int);",
    );
    s.run(
        "supabase/migrations/20240102000000_b.sql",
        "\u{feff}alter table posts enable row level security;",
    );
    assert_eq!(of(&s, "posts", Who::Anon, Verb::Read), "No");
}

#[test]
fn drop_table_cascade_drops_its_views() {
    let s = run(
        "create table posts (id int); create view v as select * from posts; drop table posts cascade;",
    );
    assert!(s.find(&Name::of_label("v")).is_none());
}

// ---- project -----------------------------------------------------------

struct Folder(BTreeMap<String, String>);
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
fn findings(files: &[(&str, &str)]) -> Vec<String> {
    let f = Folder(
        files
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
    );
    projects(&f)
        .iter()
        .flat_map(|p| p.findings.clone())
        .map(|f| f.title)
        .collect()
}

/// Supabase's own page of `config.toml` says that `public` and `storage`
/// are always among the schemas the API serves.
#[test]
fn public_is_served_whatever_the_config_lists() {
    let f = findings(&[
        ("supabase/config.toml", "[api]\nschemas = [\"api\"]\n"),
        (M, "create table posts (id int);"),
    ]);
    assert_eq!(f, ["posts is open to anyone"]);
}

#[test]
fn server_env_in_client_component_is_not_sent() {
    // Next.js inlines only NEXT_PUBLIC_ variables; this one is undefined there.
    let f = findings(&[
        (
            M,
            "create table posts (id int); alter table posts enable row level security;",
        ),
        (
            "app/x.tsx",
            "'use client'\nconst k = process.env.SUPABASE_SERVICE_ROLE_KEY\n",
        ),
    ]);
    assert!(f.is_empty(), "{f:?}");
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
fn block_comment_lines_without_stars() {
    let s = said(
        "a.ts",
        "import {createClient} from '@supabase/supabase-js'\n/*\nsupabase.from('posts').delete()\n*/\n",
    );
    assert!(s.is_empty(), "{s:?}");
}

#[test]
fn dart_realtime() {
    let s = said(
        "a.dart",
        "supabase.channel('x').onPostgresChanges(event: PostgresChangeEvent.all, schema: 'public', table: 'messages', callback: (p) {}).subscribe();",
    );
    assert!(s.iter().any(|x| x == "messages Realtime"), "{s:?}");
}

#[test]
fn python_realtime() {
    let s = said(
        "a.py",
        "await supabase.channel('x').on_postgres_changes('*', schema='public', table='messages', callback=cb).subscribe()",
    );
    assert!(s.iter().any(|x| x == "messages Realtime"), "{s:?}");
}

#[test]
fn swift_realtime() {
    let s = said(
        "a.swift",
        "let changes = channel.postgresChange(AnyAction.self, schema: \"public\", table: \"messages\")",
    );
    assert!(s.iter().any(|x| x == "messages Realtime"), "{s:?}");
}

#[test]
fn realtime_schema_is_kept() {
    let s = said(
        "a.ts",
        "supabase.channel('x').on('postgres_changes', { event: '*', schema: 'private', table: 'posts' }, f)",
    );
    assert!(!s.iter().any(|x| x == "posts Realtime"), "{s:?}");
}

#[test]
fn python_docstring() {
    let s = said(
        "a.py",
        "import supabase\ndef f():\n    \"\"\"Example:\n    supabase.table('posts').delete().execute()\n    \"\"\"\n",
    );
    assert!(s.is_empty(), "{s:?}");
}

// ---- size --------------------------------------------------------------

fn timed<F: FnOnce()>(what: &str, f: F) -> f64 {
    let t = std::time::Instant::now();
    f();
    let s = t.elapsed().as_secs_f64();
    eprintln!("{what}: {s:.2}s");
    s
}

#[test]
fn big_dump() {
    let mut sql = String::new();
    let mut n = 0;
    while sql.len() < 4_000_000 {
        sql.push_str(&format!("CREATE TABLE IF NOT EXISTS \"public\".\"t{n}\" (\"id\" bigint NOT NULL, \"user_id\" uuid);\nALTER TABLE \"public\".\"t{n}\" ENABLE ROW LEVEL SECURITY;\nCREATE POLICY \"p\" ON \"public\".\"t{n}\" FOR SELECT USING ((( SELECT \"auth\".\"uid\"() AS \"uid\") = \"user_id\"));\nGRANT ALL ON TABLE \"public\".\"t{n}\" TO \"anon\";\n"));
        n += 1;
    }
    let s = timed("dump parse", || {
        run(&sql);
    });
    assert!(s < 5.0);
    let f = Folder([(M.to_string(), sql.clone())].into_iter().collect());
    let s = timed("dump project", || {
        projects(&f);
    });
    assert!(s < 10.0);
}

#[test]
fn big_unqualified_migration() {
    // Names without schema that are not in public force key() scans.
    let mut sql = String::from("set search_path = app;\n");
    let mut n = 0;
    while sql.len() < 4_000_000 {
        sql.push_str(&format!("create table t{n} (id int);\nalter table t{n} enable row level security;\ngrant select on t{n} to anon;\n"));
        n += 1;
    }
    let s = timed("unqualified", || {
        run(&sql);
    });
    assert!(s < 5.0);
}

#[test]
fn big_code_file() {
    let mut ts = String::from("import { createClient } from '@supabase/supabase-js'\n");
    while ts.len() < 4_000_000 {
        ts.push_str("await supabase.from('posts').select('*').eq('id', 1);\n");
    }
    let s = timed("code", || {
        said("a.ts", &ts);
    });
    assert!(s < 5.0);
}

#[test]
fn big_minified_comparisons() {
    let mut js = String::from("supabase;");
    while js.len() < 4_000_000 {
        js.push_str("if(a.length<b.length)c++;");
    }
    let s = timed("minified", || {
        said("a.js", &js);
    });
    assert!(s < 5.0);
}

#[test]
fn big_body_and_odd_bytes() {
    let mut body = String::from("do $outer$ begin\r\n");
    while body.len() < 4_000_000 {
        body.push_str("  execute 'select 1'; -- é ü 日本\r\n  perform $x$ ; $x$;\r\n");
    }
    body.push_str(
        "end $outer$;\r\ncreate table \"My Table\" (id int); select E'\\\\é', '$'; /* unterminated",
    );
    let s = timed("odd", || {
        run(&body);
    });
    assert!(s < 5.0);
}

#[test]
fn overloads_with_same_parameter_names() {
    // can_read(auth.uid()) calls the uuid one, which is true for everyone.
    let a = anon_reads("create function can_read(x uuid) returns boolean language sql as $$ select true $$;
create function can_read(x text) returns boolean language sql as $$ select exists (select 1 from m where user_id = x) $$;
create policy p on posts for select using (can_read(auth.uid()));");
    assert_ne!(a, "No");
}

#[test]
fn server_helper_with_service_key_is_not_no_one() {
    let f = findings(&[
        (
            M,
            "create table posts (id int); alter table posts enable row level security;",
        ),
        (
            "server/jobs.py",
            "import os\nfrom supabase import create_client\nsupabase = create_client(os.environ['SUPABASE_URL'], os.environ['SUPABASE_SERVICE_KEY'])\nsupabase.table('posts').select('*').execute()\n",
        ),
    ]);
    assert!(f.is_empty(), "{f:?}");
}

#[test]
fn temporal_from_is_not_a_table() {
    let s = said(
        "a.ts",
        "import { supabase } from './supabase'\nconst d = Temporal.PlainDate.from('2024-01-01');",
    );
    assert!(s.is_empty(), "{s:?}");
}
