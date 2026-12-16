//! What is asked of a live project, and how what it answers is read.

use crate::json::Json;
use crate::live::*;
use crate::schema::Name;

const REFERENCE: &str = "abcdefghijklmnopqrst";
/// 2026-12-16T09:30:15Z.
const NOW: u64 = 1_797_413_415;

fn json(text: &str) -> Json {
    Json::read(text).unwrap()
}

fn public(name: &str) -> Name {
    Name {
        schema: "public".into(),
        name: name.into(),
    }
}

#[test]
fn times_are_written_and_read_as_supabase_does() {
    assert_eq!(iso(NOW), "2026-12-16T09:30:15Z");
    assert_eq!(read_iso("2026-12-16T09:30:15Z"), Some(NOW));
    assert_eq!(read_iso("2026-12-16T09:30:15.123+00:00"), Some(NOW));
    assert_eq!(read_iso("2026-12-16T09:30"), Some(NOW - 15));
    assert_eq!(read_iso("1970-01-01T00:00:00"), Some(0));
    assert_eq!(read_iso("2024-02-29T00:00:00"), Some(1_709_164_800));
    assert_eq!(iso(1_709_164_800), "2024-02-29T00:00:00Z");
    for not in [
        "",
        "today",
        "2026-13-01T00:00:00",
        "2026-12-16",
        "1960-01-01T00:00:00",
    ] {
        assert_eq!(read_iso(not), None, "{not}");
    }
    // Every day of some years, both ways.
    for day in 10_000..25_000 {
        let time = day * 86_400 + 4 * HOUR;
        assert_eq!(read_iso(&iso(time)), Some(time));
    }
}

#[test]
fn the_logs_are_asked_for_one_day_to_the_minute() {
    let ask = Part::Requests.ask(REFERENCE, NOW);
    assert_eq!(
        ask.path,
        format!("/v1/projects/{REFERENCE}/analytics/endpoints/logs")
    );
    assert_eq!(ask.body, None);
    let of = |name: &str| {
        let found = ask.query.iter().find(|(n, _)| *n == name);
        found.map(|(_, value)| value.as_str()).unwrap()
    };
    assert_eq!(of("iso_timestamp_start"), "2026-12-15T09:30:00Z");
    assert_eq!(of("iso_timestamp_end"), "2026-12-16T09:30:00Z");
}

#[test]
fn every_question_to_the_logs_is_one_they_take() {
    for part in [
        Part::Hours,
        Part::Requests,
        Part::Calls,
        Part::Written,
        Part::Database,
    ] {
        let ask = part.ask(REFERENCE, NOW);
        let sql = &ask.query.iter().find(|(name, _)| *name == "sql").unwrap().1;
        assert!(sql.starts_with("select "), "{sql}");
        assert!(sql.contains(" from logs where source = '"), "{sql}");
        // The logs refuse these, and cut what has no limit.
        assert!(!sql.contains('*') && !sql.contains(';'), "{sql}");
        assert!(sql.contains(" limit "), "{sql}");
        assert!(!sql.contains("  "), "{sql}");
        assert_eq!(sql.matches('(').count(), sql.matches(')').count(), "{sql}");
        assert_eq!(sql.matches('\'').count() % 2, 0, "{sql}");
    }
}

#[test]
fn the_projects_a_code_connects_to_are_found() {
    let text = format!(
        "const url = 'https://{REFERENCE}.supabase.co'; // db.{REFERENCE}.supabase.co\n\
         https://xyz.supabase.co https://your-project-ref.supabase.co https://api.supabase.com"
    );
    assert_eq!(references(&text), [REFERENCE, REFERENCE]);
    assert!(is_reference(REFERENCE));
    for not in ["", "abc", "ABCDEFGHIJKLMNOPQRST", "abcdefghijklmnopqrs/"] {
        assert!(!is_reference(not), "{not}");
    }
}

#[test]
fn the_projects_a_token_reaches_are_read() {
    let all = hosted(&json(&format!(
        r#"[{{"ref":"{REFERENCE}","name":"billing","region":"eu-central-1","status":"INACTIVE",
            "database":{{"version":"17.6.1"}}}},
           {{"ref":"../../evil","name":"not one"}}]"#
    )));
    assert_eq!(
        all.len(),
        1,
        "a reference goes into a path: nothing else may"
    );
    assert_eq!(all[0].name, "billing");
    assert_eq!(all[0].version, "17.6.1");
    assert_eq!(all[0].status, "INACTIVE");
}

#[test]
fn an_answer_says_why_it_says_nothing() {
    assert_eq!(answer(200, "[]"), Ok(Json::List(Vec::new())));
    assert_eq!(answer(401, "{}"), Err(Unread::NotTaken));
    assert_eq!(answer(403, "{}"), Err(Unread::NotAllowed));
    let said = |status: u16, body: &str| match answer(status, body) {
        Err(Unread::Failed(why)) => why,
        other => panic!("{other:?}"),
    };
    assert_eq!(said(400, r#"{"message":"Failed to run"}"#), "Failed to run");
    assert_eq!(said(404, "<html>"), "it answered 404");
    // What broke is told from what said no.
    let down = |why: &str| Err(Unread::Down(why.into()));
    assert_eq!(answer(503, r#"{"message":"Retrying"}"#), down("Retrying"));
    assert_eq!(answer(502, "<html>"), down("it answered 502"));
    assert_eq!(answer(500, r#"{"error":"no host"}"#), down("no host"));
    assert_eq!(said(200, "<html>"), "its answer could not be read");
    // The logs answer 200 to a question they cannot answer.
    assert_eq!(said(200, r#"{"error":"no such column"}"#), "no such column");
    let nested = r#"{"error":{"code":400,"message":"bad sql"},"result":null}"#;
    assert_eq!(said(200, nested), "bad sql");
    assert!(answer(200, r#"{"result":[],"error":null}"#).is_ok());
    assert!(said(429, "").contains("a minute"));
}

#[test]
fn services_are_told_in_one_order_by_their_names() {
    let read = health(&json(
        r#"[{"name":"storage","status":"UNHEALTHY","error":"timed out"},
            {"name":"db","status":"ACTIVE_HEALTHY"},
            {"name":"auth","status":"COMING_UP"}]"#,
    ));
    assert_eq!(
        read,
        [
            ("Database", State::Up),
            ("Sign-In", State::Starting),
            ("Storage", State::Down("timed out".into())),
        ]
    );
}

#[test]
fn requests_are_counted_into_their_hours() {
    let read = usage(
        &json(
            r#"{"result":[
              {"timestamp":"2026-12-16T09:00:00","total_rest_requests":5,"total_auth_requests":"2"},
              {"timestamp":"2026-12-16T09:15:00","total_rest_requests":1},
              {"timestamp":"2026-12-15T10:00:00","total_rest_requests":7},
              {"timestamp":"2026-12-15T09:59:00","total_rest_requests":100},
              {"timestamp":"2026-12-16T10:00:00","total_rest_requests":100}]}"#,
        ),
        NOW,
    );
    let of = |name: &str| read.iter().find(|(n, _)| *n == name).unwrap().1;
    let api = of("API");
    assert_eq!(api[HOURS - 1], 6, "the hour under way is the last");
    assert_eq!(api[0], 7, "and the one 23 hours before it the first");
    assert_eq!(api.iter().sum::<u64>(), 13, "no other is counted");
    assert_eq!(of("Sign-In")[HOURS - 1], 2);
}

#[test]
fn what_failed_is_counted_apart_from_what_was_refused() {
    let hour = NOW / HOUR * HOUR;
    let read = hours(
        &json(&format!(
            r#"{{"result":[
              {{"hour":{hour},"source":"function_edge_logs","kind":"answered","times":"40"}},
              {{"hour":{hour},"source":"function_edge_logs","kind":"failed","times":"2"}},
              {{"hour":{hour},"source":"postgres_logs","kind":"failed","times":"3"}},
              {{"hour":{},"source":"edge_logs","kind":"refused","times":9}}]}}"#,
            hour - HOUR
        )),
        NOW,
    );
    assert_eq!(read.calls[HOURS - 1], 42, "a call that failed is one");
    assert_eq!(read.failed[HOURS - 1], 5);
    assert_eq!(read.refused[HOURS - 2], 9);
}

#[test]
fn a_request_is_told_by_what_it_was_for() {
    let of = |method: &str, path: &str| {
        let text = format!(
            r#"{{"result":[{{"method":"{method}","path":"{path}","status":404,"times":1,"last":{NOW}}}]}}"#
        );
        let one = requests(&json(&text)).remove(0);
        (one.of, one.title)
    };
    for (path, what, title) in [
        ("/rest/v1/teams", Of::Table(public("teams")), "GET teams"),
        (
            "/rest/v1/teams?select=*",
            Of::Table(public("teams")),
            "GET teams",
        ),
        (
            "/rest/v1/rpc/accept_invite",
            Of::Function(public("accept_invite")),
            "GET accept_invite",
        ),
        ("/auth/v1/token", Of::SignIn, "GET auth/token"),
        ("/auth/v1/user/identities", Of::SignIn, "GET auth/user"),
        (
            "/storage/v1/object/avatars/a/b.png",
            Of::Bucket("avatars".into()),
            "GET avatars",
        ),
        (
            "/storage/v1/object/public/avatars/b.png",
            Of::Bucket("avatars".into()),
            "GET avatars",
        ),
        (
            "/storage/v1/object/sign/receipts/1.pdf",
            Of::Bucket("receipts".into()),
            "GET receipts",
        ),
        ("/storage/v1/bucket", Of::Storage, "GET storage"),
        ("/realtime/v1/websocket", Of::Realtime, "GET realtime"),
        (
            "/functions/v1/send-invoice",
            Of::Edge("send-invoice".into()),
            "GET send-invoice",
        ),
        ("/graphql/v1", Of::Api, "GET graphql"),
        ("/wp-login.php", Of::Api, "GET /wp-login.php"),
        ("/rest/v1/", Of::Api, "GET /rest/v1/"),
    ] {
        assert_eq!(of("GET", path), (what, title.to_string()), "{path}");
    }
}

#[test]
fn requests_that_differ_in_the_file_alone_are_one() {
    let read = requests(&json(
        r#"{"result":[
          {"method":"GET","path":"/storage/v1/object/public/avatars/1.png","status":"404","times":"6","last":100},
          {"method":"GET","path":"/storage/v1/object/public/avatars/2.png","status":"404","times":"3","last":200},
          {"method":"GET","path":"/storage/v1/object/public/avatars/2.png","status":"400","times":"1","last":50},
          {"method":"POST","path":"/rest/v1/teams","status":"500","times":"1","last":"10"}]}"#,
    ));
    let said: Vec<_> = read
        .iter()
        .map(|f| {
            (
                f.title.as_str(),
                f.detail.as_str(),
                f.times,
                f.last,
                f.grave,
            )
        })
        .collect();
    assert_eq!(
        said,
        [
            // What failed comes before what was refused, however often.
            ("POST teams", "500 Internal Server Error", 1, 10, true),
            ("GET avatars", "404 Not Found", 9, 200, false),
            ("GET avatars", "400 Bad Request", 1, 50, false),
        ]
    );
}

#[test]
fn an_edge_function_is_told_by_its_name() {
    let read = calls(&json(
        r#"{"result":[
          {"method":"POST","path":"/functions/v1/send-invoice","status":500,"times":2,"last":1},
          {"method":"POST","path":"/send-digest/retry","status":546,"times":1,"last":1}]}"#,
    ));
    assert_eq!(read[0].of, Of::Edge("send-invoice".into()));
    assert_eq!(read[1].of, Of::Edge("send-digest".into()));
    assert_eq!(read[1].title, "POST send-digest");
    assert_eq!(read[1].detail, "546", "a status with no name is its number");

    let names = functions(&json(r#"[{"id":"f1","slug":"send-invoice"}]"#));
    let read = written(
        &json(
            r#"{"result":[
              {"id":"f1","message":"TypeError: no\n  at 1:2","times":2,"last":5},
              {"id":"f1","message":"TypeError: no\n  at 3:4","times":1,"last":9},
              {"id":"f2","message":"boom","times":1,"last":9},
              {"id":"f1","message":"  ","times":1,"last":9}]}"#,
        ),
        &names,
    );
    assert_eq!(read.len(), 2, "its first line alone, and none of nothing");
    assert_eq!(read[0].title, "TypeError: no");
    assert_eq!((read[0].times, read[0].last), (3, 9));
    assert_eq!(read[0].of, Of::Edge("send-invoice".into()));
    assert_eq!(read[1].of, Of::Api, "a function that is gone");
}

#[test]
fn advice_of_one_title_is_together_the_weightiest_first() {
    let lint = |title: &str, level: &str, name: &str| {
        format!(
            r#"{{"title":"{title}","level":"{level}","detail":"Table \\`public.{name}\\` is so",
                "remediation":"https://supabase.com/docs/x","metadata":{{"schema":"public","name":"{name}","type":"table"}}}}"#
        )
    };
    let one = json(&format!(
        r#"{{"lints":[{},{},{}]}}"#,
        lint("Rare", "WARN", "a"),
        lint("Often", "WARN", "c"),
        lint("Hint", "INFO", "a"),
    ));
    let other = json(&format!(
        r#"{{"lints":[{},{},
            {{"title":"Loose","level":"WARN","detail":"d","remediation":"javascript:alert(1)","metadata":{{"entity":"Auth"}}}}]}}"#,
        lint("Often", "WARN", "b"),
        lint("Grave", "ERROR", "z"),
    ));
    let read = advice([&one, &other]);
    let titles: Vec<_> = read.iter().map(|a| a.title.as_str()).collect();
    assert_eq!(titles, ["Grave", "Often", "Often", "Loose", "Rare", "Hint"]);
    assert_eq!(read[0].detail, "Table public.z is so");
    assert_eq!(read[1].about, Some((public("b"), false)));
    let loose = &read[3];
    assert_eq!(loose.about, None);
    assert_eq!(loose.fix, "", "only a page of Supabase's is linked to");
}

#[test]
fn numbers_and_times_are_said_shortly() {
    for (n, said) in [
        (0, "0"),
        (999, "999"),
        (1_000, "1,000"),
        (9_999, "9,999"),
        (10_000, "10K"),
        (30_650, "30.6K"),
        (99_949, "99.9K"),
        (99_960, "100K"),
        (999_499, "999K"),
        (999_500, "1M"),
        (950_000_000, "950M"),
        (1_234_567, "1.2M"),
        (2_000_000_000, "2B"),
    ] {
        assert_eq!(short(n), said);
    }
    assert_eq!(grouped(1_234_567), "1,234,567");
    assert_eq!(ago(NOW, NOW - 5), "just now");
    assert_eq!(ago(NOW, NOW + 5), "just now");
    assert_eq!(ago(NOW, NOW - 125), "2 min ago");
    assert_eq!(ago(NOW, NOW - 3 * HOUR), "3 h ago");
}

#[test]
fn sizes_are_said_as_a_files_is() {
    for (bytes, said) in [
        (0, "0 bytes"),
        (1023, "1023 bytes"),
        (1024, "1 KB"),
        (220_000, "215 KB"),
        (1_100_000, "1 MB"),
        (48_400_000, "46.2 MB"),
        (1_048_000, "1 MB"),
        (5_368_709_120, "5 GB"),
        (u64::MAX, "16777216 TB"),
    ] {
        assert_eq!(size(bytes), said, "{bytes}");
    }
}
