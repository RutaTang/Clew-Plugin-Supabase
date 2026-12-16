//! Reading what Supabase answers.

use crate::json::{Json, quoted};

#[test]
fn an_answer_is_read_as_it_is_written() {
    let json = Json::read(
        r#" {"a": [1, -2.5e3, true, null], "b": {"c": "tab\tquote\"é\ud83d\ude00"}, "d": "12"} "#,
    )
    .unwrap();
    let a = json.get("a").list();
    assert_eq!(a.len(), 4);
    assert_eq!(a[0].count(), Some(1));
    assert_eq!(a[1], Json::Number("-2.5e3".into()));
    assert_eq!(a[2], Json::Bool(true));
    assert_eq!(a[3], Json::Null);
    assert_eq!(json.get("b").said("c"), "tab\tquote\"é😀");
    // A count is one whether its answer wrote it as a number or in quotes.
    assert_eq!(json.get("d").count(), Some(12));
    // What is not there is nothing, however deep it is looked for.
    assert_eq!(*json.get("x").get("y"), Json::Null);
    assert_eq!(json.get("x").said("y"), "");
}

#[test]
fn what_is_not_json_is_not_read() {
    for text in [
        "",
        "{",
        "[1,",
        "{\"a\"}",
        "{\"a\":}",
        "\"open",
        "tru",
        "[1] 2",
        "\"\\x\"",
        "<html></html>",
    ] {
        assert_eq!(Json::read(text), None, "{text}");
    }
}

#[test]
fn an_answer_as_deep_as_it_likes_ends_the_reading_not_the_plugin() {
    let deep = "[".repeat(200_000) + &"]".repeat(200_000);
    assert_eq!(Json::read(&deep), None);
    let well = "[".repeat(40) + &"]".repeat(40);
    assert!(Json::read(&well).is_some());
}

#[test]
fn what_is_written_is_read_back() {
    let text = "say \"hi\"\\\n\u{1} é😀";
    assert_eq!(
        Json::read(&quoted(text)),
        Some(Json::Text(text.to_string()))
    );
    let json = Json::read(r#"{"a":[1,"b",null,true],"c":{"d":"e"}}"#).unwrap();
    assert_eq!(Json::read(&json.written()), Some(json));
}
