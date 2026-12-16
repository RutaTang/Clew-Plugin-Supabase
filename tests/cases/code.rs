//! Where code uses Supabase.

use crate::code::{What, uses};
use crate::schema::Name;

/// What `text` uses, a line each.
fn said(path: &str, text: &str) -> Vec<String> {
    let known = |name: &Name| ["posts", "teams", "profiles"].contains(&name.name.as_str());
    let write = |u: crate::code::Use| {
        let what = match u.what {
            What::Table(name, does) => {
                format!("{} {}", name.label(), does.map_or("-", |d| d.title()))
            }
            What::Function(name) => format!("{}()", name.label()),
            What::Edge(name) => format!("edge {name}"),
            What::Bucket(name) => format!("bucket {name}"),
        };
        format!("{} {what}", u.line)
    };
    uses(path, text, &known).into_iter().map(write).collect()
}

#[test]
fn the_calls_of_the_typescript_client() {
    let text = r#"import { createClient } from "@supabase/supabase-js";
const { data } = await supabase.from("posts").select("*, teams(name), author:profiles!posts_author_fkey(name)");
await supabase
  .from<Post>('posts')
  // the new one
  .insert({ title: "a) .delete()", at: f(1) })
  .select();
await supabase.from(`posts`).update({ a: 1 }).eq("id", id);
await supabase.from("posts").delete().eq("id", id);
await supabase.from("posts").upsert(rows);
const query = supabase.from("drafts");
// supabase.from("teams").select();
const url = "https://x.co"; supabase.schema("private").from("keys").select("id");
await supabase.rpc("nearby", { lat });
await supabase.functions.invoke("send-mail", { body });
await supabase.storage.from("avatars").upload(path, file);
fetch(`${base}/functions/v1/stripe-hook`);
supabase.channel("x").on("postgres_changes", { event: "*", schema: "public", table: "posts" }, f);
Array.from("posts"); Buffer.from("a b", "utf8"); supabase.from(name).select();
"#;
    assert_eq!(
        said("a.ts", text),
        [
            "2 posts Read",
            "2 profiles Read",
            "2 teams Read",
            "4 posts Insert",
            "8 posts Update",
            "9 posts Delete",
            "10 posts Upsert",
            "11 drafts -",
            "13 private.keys Read",
            "14 nearby()",
            "15 edge send-mail",
            "16 bucket avatars",
            "17 edge stripe-hook",
            "18 posts Realtime",
        ]
    );
}

#[test]
fn the_calls_of_the_other_clients() {
    let python = "from supabase import create_client\n\
        supabase.table(\"posts\").select(\"*\").execute()\n\
        # supabase.table(\"teams\")\n\
        (supabase.from_('teams')\n    .insert({})\n    .execute())\n\
        supabase.storage.from_(\"files\").list()\n";
    assert_eq!(
        said("a.py", python),
        ["2 posts Read", "4 teams Insert", "7 bucket files"]
    );
    let dart = "import 'package:supabase_flutter/supabase_flutter.dart';\n\
        await supabase.from('posts').stream(primaryKey: ['id']);\n\
        await Supabase.instance.client.from('teams').delete().eq('id', 1);";
    assert_eq!(said("a.dart", dart), ["2 posts Realtime", "3 teams Delete"]);
    let swift = "import Supabase\ntry await client.from(\"posts\").select().execute()";
    assert_eq!(said("a.swift", swift), ["2 posts Read"]);
}

/// A file that does not speak of Supabase uses the project's own tables and
/// no others.
#[test]
fn a_call_like_supabases_is_not_taken_for_one() {
    assert_eq!(said("a.ts", "db.from('posts').select()"), ["1 posts Read"]);
    let other = "knex.from('users').select(); rx.from('abc'); db.rpc('x');";
    assert_eq!(said("a.ts", other), [""; 0]);
}

/// Code cut short, or with quotes that do not pair, is read to its end.
#[test]
fn broken_code_is_read_without_stopping() {
    for text in [
        "supabase.from(\"posts\"",
        "supabase.from(\"posts\").",
        "supabase.from(\"posts\").select(",
        "supabase.from(\"posts",
        "supabase.from<",
        "supabase.from(\"posts\").select(\"é",
        "/* supabase.from(",
        "supabase.from(\"posts\").é()",
        "é.from(\"posts\").select('它's')",
    ] {
        let _ = said("a.ts", text);
    }
}
