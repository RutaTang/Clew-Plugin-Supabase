//! What the files say beside what the live database does.

use crate::drift::*;
use crate::json::Json;
use crate::project::{Project, projects};
use crate::tests::project::Folder;

const SQL: &str = "create table notes (
  id bigserial primary key,
  author uuid not null references auth.users (id),
  title varchar(80),
  price numeric(10),
  tags text[],
  at timestamptz default now()
);
alter table notes enable row level security;
create policy \"Own notes\" on notes for select to authenticated using (auth.uid() = author);
create policy \"Write\" on notes for insert with check (auth.uid() = author);
create table logs (id int8) partition by range (id);
create table logs_1 partition of logs for values from (0) to (100);
create view titles as select title from notes;
create function touch() returns trigger language plpgsql as $$ begin return new; end $$;
insert into storage.buckets (id, name, public) values ('files', 'files', false);";

pub fn project(sql: &str) -> Project {
    let files = [
        ("supabase/migrations/20240101000000_a.sql", sql),
        ("supabase/migrations/20240202000000_b.sql", "select 1;"),
        (
            "supabase/functions/send/index.ts",
            "Deno.serve(() => new Response());",
        ),
        (
            "supabase/config.toml",
            "[functions.send]\nverify_jwt = true\n",
        ),
    ];
    let files = files
        .into_iter()
        .map(|(p, t)| (p.to_string(), t.to_string()));
    projects(&Folder(files.collect())).remove(0)
}

fn json(text: &str) -> Json {
    Json::read(text).unwrap()
}

pub fn said(all: &[Difference]) -> Vec<String> {
    let side = |side: &Side| match side {
        Side::Yes => "yes".to_string(),
        Side::No => "no".to_string(),
        Side::Says(words) => words.clone(),
    };
    let one = |d: &Difference| {
        let grave = if d.grave { "! " } else { "" };
        format!("{grave}{}: {} / {}", d.title, side(&d.here), side(&d.live))
    };
    all.iter().map(one).collect()
}

const NOTES: &str = r#"{"schema":"public","name":"notes","kind":"r","secured":true,"part":false,"columns":[
  ["id","bigint"],["author","uuid"],["title","character varying(80)"],["price","numeric(10,0)"],
  ["tags","text[]"],["at","timestamp with time zone"]]}"#;
const LOGS: &str = r#"{"schema":"public","name":"logs","kind":"p","secured":false,"part":false,"columns":[["id","bigint"]]},
  {"schema":"public","name":"logs_1","kind":"r","secured":false,"part":true,"columns":[["id","bigint"]]},
  {"schema":"public","name":"logs_2","kind":"r","secured":false,"part":true,"columns":[["id","bigint"]]},
  {"schema":"public","name":"titles","kind":"v","secured":false,"part":false,"columns":[["title","character varying(80)"]]}"#;

#[test]
fn a_database_like_the_files_differs_in_nothing() {
    let project = project(SQL);
    assert!(compares(&project));
    let live = json(&format!("[{NOTES},{LOGS}]"));
    // The partition the database made by itself is none of the files'.
    assert_eq!(said(&differences(List::Tables, &project, &live)), [""; 0]);
    let policies = json(
        r#"[{"schema":"public","of":"notes","name":"Own notes","verb":"SELECT","roles":["authenticated"]},
            {"schema":"public","of":"notes","name":"Write","verb":"INSERT","roles":["public"]}]"#,
    );
    assert_eq!(
        said(&differences(List::Policies, &project, &policies)),
        [""; 0]
    );
    let functions = json(r#"[{"schema":"public","name":"touch"}]"#);
    assert_eq!(
        said(&differences(List::Functions, &project, &functions)),
        [""; 0]
    );
    let buckets = json(r#"[{"name":"files","public":false}]"#);
    assert_eq!(
        said(&differences(List::Buckets, &project, &buckets)),
        [""; 0]
    );
    let ran = json(r#"[{"version":"20240101000000"},{"version":"20240202000000"}]"#);
    assert_eq!(
        said(&differences(List::Migrations, &project, &ran)),
        [""; 0]
    );
    let deployed = json(r#"[{"slug":"send","verify_jwt":true}]"#);
    assert_eq!(said(&edges(&project, &deployed)), [""; 0]);
}

#[test]
fn what_one_has_and_the_other_has_not_is_told() {
    let project = project(SQL);
    let notes = NOTES
        .replace("\"secured\":true", "\"secured\":false")
        .replace("numeric(10,0)", "integer")
        .replace(r#"["tags","text[]"],"#, r#"["extra","text"],"#);
    let live = json(&format!(
        r#"[{notes},{{"schema":"public","name":"stray","kind":"r","secured":true,"part":false,"columns":[]}}]"#
    ));
    let all = in_order(differences(List::Tables, &project, &live));
    assert_eq!(
        said(&all),
        [
            "! Row-level security on notes: On / Off",
            "logs: yes / no",
            "logs_1: yes / no",
            "stray: no / yes",
            "titles: yes / no",
            "notes.extra: no / yes",
            "notes.price: numeric(10) / integer",
            "notes.tags: yes / no",
        ]
    );
    let policies = json(
        r#"[{"schema":"public","of":"notes","name":"Own notes","verb":"SELECT","roles":["anon","authenticated"]},
            {"schema":"public","of":"notes","name":"Anyone","verb":"ALL","roles":["public"]}]"#,
    );
    assert_eq!(
        said(&differences(List::Policies, &project, &policies)),
        [
            "“Own notes” on notes: Read for authenticated / Read for anon, authenticated",
            "“Write” on notes: yes / no",
            "“Anyone” on notes: no / yes",
        ]
    );
    let buckets = json(r#"[{"name":"files","public":true},{"name":"more","public":true}]"#);
    assert_eq!(
        said(&in_order(differences(List::Buckets, &project, &buckets))),
        ["! files: Private / Public", "more: no / yes"]
    );
    let ran = json(r#"[{"version":"20240101000000"},{"version":"20240303000000"}]"#);
    assert_eq!(
        said(&differences(List::Migrations, &project, &ran)),
        ["20240202000000_b.sql: yes / no", "20240303000000: no / yes"]
    );
    let deployed = json(r#"[{"slug":"send","verify_jwt":false},{"slug":"old","verify_jwt":true}]"#);
    assert_eq!(
        said(&in_order(edges(&project, &deployed))),
        ["! send: Key Checked / Key Not Checked", "old: no / yes"]
    );
}

/// Made on Supabase's own page, a project's tables are in no file: there is
/// nothing to compare the database with.
#[test]
fn a_project_with_no_migrations_is_not_compared() {
    assert!(!compares(&project("select 1;")));
}

#[test]
fn a_question_is_one_statement_whatever_the_names_are() {
    assert_eq!(literal("it's"), "'it''s'");
    assert_eq!(identifier("a\"b"), "\"a\"\"b\"");
    let project = project("create schema \"o'dd\"; create table \"o'dd\".t (id int);");
    for list in List::ALL {
        let ask = list.ask(&project, "abcdefghijklmnopqrst");
        assert_eq!(
            ask.path,
            "/v1/projects/abcdefghijklmnopqrst/database/query/read-only"
        );
        let body = json(&ask.body.unwrap());
        let sql = body.said("query");
        assert!(sql.starts_with("select ") && !sql.contains(';'), "{sql}");
        assert!(!sql.contains("  "), "{sql}");
        assert_eq!(sql.matches('\'').count() % 2, 0, "{sql}");
        assert_eq!(sql.matches('(').count(), sql.matches(')').count(), "{sql}");
    }
}
