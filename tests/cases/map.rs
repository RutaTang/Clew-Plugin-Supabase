//! What uses what: the map Clew draws.

use std::collections::BTreeSet;

use crate::map::{Map, Thing, names};
use crate::project::projects;
use crate::schema::Name;
use crate::tests::project::Folder;

const SQL: &str = "supabase/migrations/20240101000000_a.sql";

fn map(files: &[(&str, &str)]) -> Map {
    let files = files.iter().map(|(p, t)| (p.to_string(), t.to_string()));
    let projects = projects(&Folder(files.collect()));
    Map::of(&projects[0])
}

fn said(map: &Map) -> Vec<String> {
    let name = |thing: &Thing| match thing {
        Thing::File(name) | Thing::Edge(name) | Thing::Bucket(name) => name.clone(),
        Thing::Folder(name) => format!("{name}/"),
        Thing::Function(name) => format!("{}()", name.label()),
        Thing::Table(name) => name.label(),
    };
    let links = map.0.iter();
    links
        .map(|((from, to), does)| format!("{} > {}: {}", name(from), name(to), does.join(", ")))
        .collect()
}

const SCHEMA: &str = "create table invoices (id int);
create table events (id int);
create table mail (id int, at timestamptz);
create view open_invoices as select * from invoices;
create function pay(id int) returns void language plpgsql as $$
declare year int;
begin
  -- update mail set at = null;
  update public.invoices i set id = 1 where i.id = pay.id;
  insert into events (id) values (1) on conflict (id) do update set id = 2;
  select extract(year from at) into year from mail for update;
  delete from mail where at is distinct from now();
  perform 'delete from events';
end $$;
create function nothing() returns int language sql as $$ select 1 $$;";

#[test]
fn a_map_says_what_each_thing_does_with_another() {
    let map = map(&[
        (SQL, SCHEMA),
        (
            "app/page.tsx",
            "await supabase.functions.invoke('send');
             const { data } = await supabase.from('invoices').select();
             await supabase.from('invoices').delete().eq('id', 1);",
        ),
        (
            "supabase/functions/send/index.ts",
            "import { log } from '../_shared/log.ts';
             await supabase.rpc('pay', { id: 1 });
             await supabase.storage.from('receipts').download('a');",
        ),
        (
            "supabase/functions/_shared/log.ts",
            "await supabase.from('events').insert({});",
        ),
    ]);
    assert_eq!(
        said(&map),
        [
            "app/page.tsx > send: ",
            "app/page.tsx > invoices: Read, Delete",
            "send > pay(): ",
            "send > events: Insert",
            "send > receipts: ",
            "pay() > events: Insert",
            "pay() > invoices: Update",
            "pay() > mail: Read, Delete",
            "open_invoices > invoices: Read",
        ]
        .map(|s| s.replace("pay()", &format!("{}()", Name::of_label("pay").label())))
    );
}

/// A thing's own part of the map has what leads to it and what it leads
/// to, and nothing that only shares one of those with it.
#[test]
fn a_things_own_map_is_what_leads_to_it_and_from_it() {
    let map = map(&[
        (SQL, "create table a (id int);\ncreate table b (id int);"),
        ("x.ts", "supabase.functions.invoke('one')"),
        (
            "y.ts",
            "supabase.functions.invoke('two'); supabase.from('a').select()",
        ),
        (
            "supabase/functions/one/index.ts",
            "supabase.from('a').select()",
        ),
        (
            "supabase/functions/two/index.ts",
            "supabase.from('a').select(); supabase.from('b').select()",
        ),
    ]);
    let one = map.about(&Thing::Edge("one".into()));
    assert_eq!(said(&one), ["x.ts > one: ", "one > a: Read"]);
    let a = map.about(&Thing::Table(Name::of_label("a")));
    assert_eq!(
        said(&a),
        [
            "x.ts > one: ",
            "y.ts > two: ",
            "y.ts > a: Read",
            "one > a: Read",
            "two > a: Read"
        ]
    );
    assert!(map.about(&Thing::Bucket("none".into())).0.is_empty());
}

#[test]
fn many_files_stand_together_by_their_folders() {
    let mut files = vec![(SQL.to_string(), "create table a (id int);".to_string())];
    for (folder, n) in [
        ("app/billing/new", 4),
        ("app/billing", 2),
        ("lib", 3),
        ("app/team", 1),
    ] {
        for n in 0..n {
            files.push((
                format!("{folder}/f{n}.ts"),
                "supabase.from('a').select()".into(),
            ));
        }
    }
    let files: Vec<(&str, &str)> = files.iter().map(|(p, t)| (&**p, &**t)).collect();
    let map = map(&files);
    let sources = |map: Map| -> Vec<Thing> {
        let from: BTreeSet<Thing> = map.0.into_keys().map(|(from, _)| from).collect();
        from.into_iter().collect()
    };
    assert_eq!(
        sources(map.clone().folded(10)).len(),
        10,
        "few enough as they are"
    );
    assert_eq!(
        sources(map.clone().folded(3)),
        [
            Thing::File("app/team/f0.ts".into()),
            Thing::Folder("app/billing".into()),
            Thing::Folder("lib".into()),
        ]
    );
    assert_eq!(
        sources(map.clone().folded(1)),
        [Thing::Folder(String::new())]
    );
    let billing = map.within("app/billing");
    assert_eq!(sources(billing).len(), 6);
    assert_eq!(sources(map.within("app/bill")).len(), 0);
}

#[test]
fn files_are_told_apart_by_their_folders() {
    let paths = [
        "app/billing/page.tsx",
        "app/team/page.tsx",
        "admin/team/page.tsx",
        "lib/invoices.ts",
        "app/invoices.ts",
        "lib/db.ts",
        "index.ts",
    ];
    let names = names(&paths);
    let said: Vec<&str> = paths.iter().map(|p| names[p].as_str()).collect();
    assert_eq!(
        said,
        [
            "billing/page.tsx",
            "app/team/page.tsx",
            "admin/team/page.tsx",
            "lib/invoices.ts",
            "app/invoices.ts",
            "db.ts",
            "index.ts",
        ]
    );
}
