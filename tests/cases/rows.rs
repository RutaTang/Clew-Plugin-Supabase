//! What is asked for a table's rows, and how they are read.

use crate::json::Json;
use crate::rows::*;
use crate::schema::Name;

const REFERENCE: &str = "abcdefghijklmnopqrst";

fn json(text: &str) -> Json {
    Json::read(text).unwrap()
}

pub fn name(schema: &str, name: &str) -> Name {
    Name {
        schema: schema.into(),
        name: name.into(),
    }
}

pub fn shape_with(columns: &[&str], key: &[&str]) -> Shape {
    let all = |names: &[&str]| names.iter().map(|n| n.to_string()).collect();
    Shape {
        name: name("public", "notes"),
        columns: all(columns),
        key: all(key),
        about: None,
    }
}

fn sql(ask: crate::live::Ask) -> String {
    json(&ask.body.unwrap()).said("query").to_string()
}

#[test]
fn a_tables_shape_is_read() {
    let of = name("public", "it's");
    let asked = sql(shape(REFERENCE, &of));
    assert!(asked.contains("c.relname = 'it''s'"), "{asked}");
    let live = json(r#"[{"about":"1204","columns":["id","title"],"key":["id"]}]"#);
    let read = read_shape(&of, &live).unwrap();
    assert_eq!(read.columns, ["id", "title"]);
    assert_eq!(read.key, ["id"]);
    assert_eq!(read.about, Some(1204));
    // Never counted is not none.
    let live = json(r#"[{"about":-1,"columns":["id"],"key":null}]"#);
    let read = read_shape(&of, &live).unwrap();
    assert_eq!((read.about, read.key.len()), (None, 0));
    assert_eq!(read_shape(&of, &json("[]")), None);
}

#[test]
fn a_page_is_asked_for_in_order_and_cut_short() {
    let notes = shape_with(&["id", "Full \"name\""], &["id"]);
    assert_eq!(
        sql(notes.page(REFERENCE, 100)),
        "select left(\"id\"::text, 121) as c0, left(\"Full \"\"name\"\"\"::text, 121) as c1, \
         \"id\"::text as k0 from \"public\".\"notes\" order by \"id\" desc limit 51 offset 100"
    );
    // With no key there is no order to keep to.
    let view = shape_with(&["total"], &[]);
    assert_eq!(
        sql(view.page(REFERENCE, 0)),
        "select left(\"total\"::text, 121) as c0 from \"public\".\"notes\" limit 51 offset 0"
    );
}

#[test]
fn a_wide_table_shows_its_key_first_and_what_there_is_room_for() {
    let columns: Vec<String> = (0..20).map(|n| format!("c{n}")).collect();
    let columns: Vec<&str> = columns.iter().map(String::as_str).collect();
    let wide = shape_with(&columns, &["c15"]);
    let across = wide.across();
    assert_eq!(across.len(), ACROSS);
    assert_eq!((across[0].as_str(), across[1].as_str()), ("c15", "c0"));
    // A row that opens nothing is shown whole.
    assert_eq!(shape_with(&columns, &[]).across().len(), 20);
}

#[test]
fn rows_are_read_with_the_keys_that_open_them() {
    let notes = shape_with(&["id", "body"], &["id"]);
    let live = json(r#"[{"c0":"1","c1":"a\n  b","k0":"1"},{"c0":"2","c1":null,"k0":"2"}]"#);
    let read = read_page(&notes, &live);
    let one = |id: &str, body: Option<&str>| {
        let shown = vec![Some(id.to_string()), body.map(String::from)];
        (shown, vec![id.to_string()])
    };
    assert_eq!(read, [one("1", Some("a b")), one("2", None)]);

    assert_eq!(
        sql(notes.row(REFERENCE, &["' or true --".into()])),
        "select left(\"id\"::text, 4001) as c0, left(\"body\"::text, 4001) as c1 \
         from \"public\".\"notes\" where \"id\" = ''' or true --' limit 1"
    );
    let row = read_row(&notes, &json(r#"[{"c0":"1","c1":"a\n  b"}]"#)).unwrap();
    assert_eq!(row[1], ("body".into(), Some("a\n  b".into())), "as it is");
    assert_eq!(read_row(&notes, &json("[]")), None);
}

#[test]
fn a_key_is_said_in_one_text_and_read_back() {
    for key in [vec!["1"], vec!["a\nb", "\"c\""], vec![""], vec![]] {
        let key: Vec<String> = key.into_iter().map(String::from).collect();
        let said = key_said(&key);
        assert!(!said.contains('\n'), "{said}");
        assert_eq!(key_of(&said), key);
    }
    assert!(key_of("").is_empty());
}

#[test]
fn a_value_among_others_is_no_longer_than_it_is_read() {
    for (value, shown) in [
        ("fcae7b91-958c-1623-2eb1-dd1b2891360d", "fcae7b91…"),
        ("2026-12-10T09:30:15.123+00:00", "2026-12-10 09:30"),
        ("2026-12-10 09:30:15+00", "2026-12-10 09:30"),
        ("2026-12-10", "2026-12-10"),
        ("688.08", "688.08"),
        ("é-12-10T09:30:15", "é-12-10T09:30:15"),
        ("", ""),
    ] {
        assert_eq!(glance(value), shown, "{value}");
    }
    let long = glance(&"é word ".repeat(40));
    assert!(long.chars().count() <= 61 && long.ends_with('…'), "{long}");
}

#[test]
fn the_fullest_table_is_first() {
    let live = json(
        r#"[{"schema":"public","name":"a","rows":"3","bytes":8192},
            {"schema":"public","name":"b","rows":40,"bytes":"16384"},
            {"schema":"public","name":"c","rows":0,"bytes":65536}]"#,
    );
    let read = read_held(&live);
    let names: Vec<&str> = read.iter().map(|h| h.name.name.as_str()).collect();
    assert_eq!(names, ["b", "a", "c"]);
    assert_eq!((read[0].rows, read[0].bytes), (40, 16384));
}
