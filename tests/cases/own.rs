//! What is asked of a server of the user's own, and how it is read.

use crate::json::Json;
use crate::live::{OWN, Read, State, Unread, answer};
use crate::own::*;
use crate::tests::drift::{project, said};
use crate::tests::rows::{name, shape_with};

const SQL: &str = "create table notes (id bigserial primary key, title varchar(80), mood mood);
alter table notes enable row level security;
create policy \"Own\" on notes for select to authenticated using (true);
create table logs (id int8) partition by range (id);
create view titles as select title from notes;
create function touch() returns trigger language plpgsql as $$ begin return new; end $$;
insert into storage.buckets (id, name, public) values ('files', 'files', false);";

/// The answers to every question, `[]` where none is given.
fn answers(given: &[(List, u16, &str)]) -> Answers {
    let of = |list: List| {
        let one = given.iter().find(|(l, ..)| *l == list);
        let (status, body) = one.map_or((200, "[]"), |(_, status, body)| (*status, *body));
        answer(status, body)
    };
    Answers(List::ALL.map(of).to_vec())
}

const TABLES: &str = r#"[
  {"schema":"public","name":"notes","rls_enabled":true,"live_rows_estimate":1204,"bytes":81920,
   "primary_keys":[{"schema":"public","table_name":"notes","name":"id"}],
   "columns":[{"name":"id","data_type":"bigint","format":"int8"},
              {"name":"title","data_type":"character varying","format":"varchar"},
              {"name":"mood","data_type":"USER-DEFINED","format":"mood"}]},
  {"schema":"public","name":"logs","rls_enabled":false,"live_rows_estimate":0,"bytes":0,
   "primary_keys":[],"columns":[{"name":"id","data_type":"bigint","format":"int8"}]},
  {"schema":"public","name":"logs_2026","rls_enabled":false,"live_rows_estimate":5,"bytes":8192,
   "primary_keys":[],"columns":[{"name":"id","data_type":"bigint","format":"int8"}]},
  {"schema":"public","name":"spatial_ref_sys","rls_enabled":false,"live_rows_estimate":8500,"bytes":1,
   "primary_keys":[],"columns":[]}]"#;

fn whole() -> Vec<(List, u16, &'static str)> {
    vec![
        (List::Tables, 200, TABLES),
        (
            List::Views,
            200,
            r#"[{"schema":"public","name":"titles","columns":[]}]"#,
        ),
        (
            List::Policies,
            200,
            r#"[{"schema":"public","table":"notes","name":"Own","command":"SELECT","roles":["authenticated"]}]"#,
        ),
        (
            List::Functions,
            200,
            r#"[{"schema":"public","name":"touch","language":"plpgsql"},
                {"schema":"public","name":"gen_salt","language":"c"}]"#,
        ),
        (
            List::Buckets,
            200,
            r#"[{"id":"files","name":"files","public":false}]"#,
        ),
    ]
}

/// Its key can do everything: nothing but a GET is ever asked with it.
#[test]
fn a_server_is_only_ever_asked_to_read() {
    let project = project(SQL);
    let shape = shape_with(&["id", "title"], &["id"]);
    let mut asks = List::ALL.map(|l| l.ask(&project)).to_vec();
    asks.extend(crate::own::shape(&shape.name));
    asks.push(page(&shape, 50));
    asks.push(row(&shape, &["1".into()]));
    // Each is of a path that plugin.toml lists, which Clew holds it to.
    let toml = include_str!("../../plugin.toml");
    let own = toml.split("id = \"own\"").nth(1).unwrap();
    let own = own.split("]").next().unwrap();
    for ask in asks {
        assert_eq!((ask.to, &ask.body), (OWN, &None));
        let listed = match ask.path.strip_prefix("/rest/v1/") {
            Some(table) => {
                assert!(!table.is_empty() && !table.contains('/'), "{}", ask.path);
                "/rest/v1/*"
            }
            None => ask.path.as_str(),
        };
        assert!(own.contains(&format!("\"{listed}\"")), "{listed}");
    }
}

#[test]
fn a_server_like_the_files_differs_in_nothing() {
    let answers = answers(&whole());
    assert_eq!(said(&answers.differences(&project(SQL))), [""; 0]);
    assert!(answers.health().iter().all(|(_, s)| *s == State::Up));
    assert_eq!(answers.unread().count(), 0);
    let held = answers.held().unwrap();
    assert_eq!(held[1].name, name("public", "notes"));
    assert_eq!((held[1].rows, held[1].bytes), (1204, 81920));
}

#[test]
fn what_differs_on_a_server_is_told() {
    let mut given = whole();
    let tables = TABLES
        .replace("\"rls_enabled\":true", "\"rls_enabled\":false")
        .replace("character varying", "integer");
    given[0].2 = &tables;
    given[2].2 =
        r#"[{"schema":"public","table":"notes","name":"Own","command":"ALL","roles":["public"]}]"#;
    given[3].2 = r#"[{"schema":"public","name":"stray","language":"sql"}]"#;
    given[4].2 = r#"[{"id":"files","name":"files","public":true}]"#;
    assert_eq!(
        said(&answers(&given).differences(&project(SQL))),
        [
            "! Row-level security on notes: On / Off",
            "! files: Private / Public",
            "notes.title: varchar(80) / integer",
            "“Own” on notes: Read for authenticated / All for public",
            "stray(): no / yes",
            "touch(): yes / no",
        ]
    );
    // Beside an extension, whose a function is, is not known.
    given.push((
        List::Extensions,
        200,
        r#"[{"name":"pgtap","schema":"public","installed_version":"1.2"}]"#,
    ));
    let all = said(&answers(&given).differences(&project(SQL)));
    assert!(!all.iter().any(|d| d.starts_with("stray")), "{all:?}");
    assert!(all.iter().any(|d| d.starts_with("touch")), "{all:?}");
}

/// What could not be read is not told as a difference, and why it was not
/// is told once, where it is told at all.
#[test]
fn what_a_server_does_not_answer_is_no_difference() {
    let project = project(SQL);
    let refused = |given: &[(List, u16, &str)]| {
        let answers = answers(given);
        let names: Vec<&str> = answers.unread().map(|(name, _)| name).collect();
        (names.join(", "), said(&answers.differences(&project)))
    };
    let all = |status: u16, body: &'static str| List::ALL.map(|l| (l, status, body));
    assert_eq!(answers(&all(401, "{}")).nothing(), Some(&Unread::NotTaken));
    assert_eq!(
        answers(&all(503, "{}")).nothing(),
        Some(&Unread::Down("it answered 503".into()))
    );
    assert_eq!(answers(&whole()).nothing(), None);

    // The database alone is down.
    let mut given = all(500, r#"{"message":"connect ECONNREFUSED"}"#).to_vec();
    given[6] = (List::Buckets, 200, r#"[{"name":"files","public":false}]"#);
    given[7] = (List::SignIn, 200, "{}");
    let health = answers(&given).health();
    let down = State::Down("connect ECONNREFUSED".into());
    assert_eq!(
        health,
        [
            ("Database", down.clone()),
            ("API", down),
            ("Sign-In", State::Up),
            ("Storage", State::Up),
        ]
    );
    assert_eq!(refused(&given), (String::new(), Vec::new()));
    assert!(!answers(&given).compared() && answers(&whole()).compared());

    // An older one, with no way to its database.
    let mut given = whole();
    for one in &mut given[..4] {
        one.1 = 404;
        one.2 = r#"{"message":"no Route matched with those values"}"#;
    }
    given.push((List::Api, 404, "{}"));
    let (names, differ) = refused(&given);
    assert_eq!(names, "Database, Database, Database, Database");
    assert_eq!(differ, [""; 0]);
}

#[test]
fn a_servers_rows_are_asked_for_by_its_api() {
    let notes = shape_with(&["id", "Full, \"name\""], &["id"]);
    let said = |ask: crate::live::Ask| {
        let query = ask.query.iter().map(|(k, v)| format!("{k}={v}"));
        (ask.path.clone(), query.collect::<Vec<_>>().join("&"))
    };
    assert_eq!(
        said(page(&notes, 50)),
        (
            "/rest/v1/notes".to_string(),
            r#"select=id,"Full, \"name\""&limit=51&offset=50&order=id.desc"#.to_string()
        )
    );
    let both = shape_with(&["team", "user"], &["team", "user"]);
    assert_eq!(
        said(row(&both, &["1".into(), "a),b.eq.\"".into()])).1,
        r#"and=(team.eq."1",user.eq."a),b.eq.\"")&limit=1"#
    );
}

#[test]
fn a_servers_table_is_found_among_its_kinds() {
    let reads: Vec<Read<Json>> = vec![
        answer(200, TABLES),
        answer(
            200,
            r#"[{"schema":"public","name":"titles","columns":[{"name":"title"}]}]"#,
        ),
        answer(403, "{}"),
    ];
    let notes = read_shape(&name("public", "notes"), &reads).unwrap();
    assert_eq!(notes.columns, ["id", "title", "mood"]);
    assert_eq!(notes.key, ["id"]);
    assert_eq!(notes.about, Some(1204));
    let titles = read_shape(&name("public", "titles"), &reads).unwrap();
    assert!(titles.key.is_empty());
    assert_eq!(read_shape(&name("other", "notes"), &reads), None);
}

#[test]
fn a_servers_own_pages_are_found() {
    assert_eq!(studio("http://127.0.0.1:54321"), "http://127.0.0.1:54323");
    assert_eq!(studio("http://localhost:8000"), "http://localhost:8000");
    assert_eq!(
        studio("https://supabase.example.com"),
        "https://supabase.example.com"
    );
    assert_eq!(crate::own::name("http://localhost:8000"), "localhost:8000");
}
