//! The database the migrations leave.

use crate::schema::{Name, Schema, Security, TableKind, Verb, Who};

fn run(files: &[(&str, &str)]) -> Schema {
    let mut schema = Schema::default();
    for (path, sql) in files {
        schema.run(path, sql);
    }
    schema
}

fn one(sql: &str) -> Schema {
    run(&[("supabase/migrations/20240101000000_a.sql", sql)])
}

fn named(schema: &Schema, label: &str) -> crate::schema::Table {
    schema
        .find(&Name::of_label(label))
        .unwrap_or_else(|| panic!("no {label} in {:?}", schema.tables.keys()))
        .clone()
}

#[test]
fn migrations_are_replayed_in_order() {
    let schema = run(&[
        (
            "m/20240101000000_a.sql",
            r#"create table public.posts (id int);
               create table old (id int);
               create policy "Anyone; really" on public.posts for select using (true);
               create policy two on posts using (true);"#,
        ),
        (
            "m/20240102000000_b.sql",
            r#"-- drop table posts;
               /* alter table posts disable row level security; /* nested */ */
               alter table only "public"."posts" enable row level security;
               alter table posts rename to articles;
               drop policy if exists two on articles;
               alter policy "Anyone; really" on articles to authenticated using (false);
               drop table if exists old cascade;"#,
        ),
    ]);
    assert_eq!(schema.tables.len(), 1);
    let table = named(&schema, "articles");
    assert_eq!(table.security, Security::On);
    assert_eq!(table.at.unwrap().path, "m/20240101000000_a.sql");
    let [policy] = &table.policies[..] else {
        panic!("{:?}", table.policies)
    };
    assert_eq!(policy.name, "Anyone; really");
    assert_eq!(policy.roles, ["authenticated"]);
    assert_eq!(
        (policy.at.path.as_str(), policy.at.line),
        ("m/20240102000000_b.sql", 6)
    );
}

#[test]
fn the_sql_supabase_itself_writes_is_read() {
    let schema = one(r#"
\restrict abc
SET statement_timeout = 0;
SELECT pg_catalog.set_config('search_path', '', false);
CREATE SCHEMA IF NOT EXISTS "private";
CREATE OR REPLACE FUNCTION "public"."handle_new_user"() RETURNS "trigger"
    LANGUAGE "plpgsql" SECURITY DEFINER
    AS $$ begin insert into public.profiles (id) values (new.id); return new; end; $$;
CREATE TABLE IF NOT EXISTS "public"."profiles" ("id" "uuid" NOT NULL, "note" "text" DEFAULT 'a;b');
CREATE OR REPLACE VIEW "public"."names" WITH ("security_invoker"='on') AS
 SELECT "profiles"."id" FROM "public"."profiles";
CREATE POLICY "Own" ON "public"."profiles" FOR SELECT TO "authenticated" USING (("auth"."uid"() = "id"));
ALTER TABLE "public"."profiles" ENABLE ROW LEVEL SECURITY;
GRANT ALL ON TABLE "public"."profiles" TO "anon";
ALTER DEFAULT PRIVILEGES FOR ROLE "postgres" IN SCHEMA "public" GRANT ALL ON TABLES TO "anon";
"#);
    let table = named(&schema, "profiles");
    assert_eq!(table.security, Security::On);
    assert_eq!(table.policies.len(), 1);
    let view = named(&schema, "names");
    assert!(view.kind == TableKind::View && view.invoker);
    assert_eq!(view.reads, [Name::of_label("profiles")]);
    let function = &schema.functions[&Name::of_label("handle_new_user")];
    assert!(function.definer && function.trigger);
}

/// A view written over without its option loses it.
#[test]
fn a_view_written_over_is_as_it_was_written_last() {
    let base =
        "create table t (id int); create view v with (security_invoker = true) as select * from t;";
    assert!(named(&one(base), "v").invoker);
    let over = format!("{base} create or replace view v as select id from t;");
    assert!(!named(&one(&over), "v").invoker);
    let set = format!("{over} alter view v set (security_invoker = on);");
    assert!(named(&one(&set), "v").invoker);
    let off = format!("{set} alter view v set (security_invoker = false);");
    assert!(!named(&one(&off), "v").invoker);
}

#[test]
fn what_a_migration_does_as_it_runs_is_read_where_it_can_be() {
    let schema = one("create table a (id int); create table b (id int);
        do $$ begin
            if not exists (select 1 from pg_policies where policyname = 'p') then
                create policy p on a for select using (true);
            end if;
            alter table a enable row level security;
            execute 'alter table b enable row level security';
        exception when duplicate_object then null;
        end $$;");
    assert_eq!(named(&schema, "a").policies.len(), 1);
    assert_eq!(named(&schema, "a").security, Security::On);
    assert_eq!(named(&schema, "b").security, Security::On);
    // And where it cannot, it is not known.
    let schema = one("create table a (id int); do $$ declare t text; begin
        for t in select tablename from pg_tables loop
            execute format('alter table %I enable row level security', t);
            execute format('create policy p on %I using (true)', t);
        end loop; end $$; create table b (id int);");
    assert_eq!(named(&schema, "a").security, Security::Unknown);
    assert!(named(&schema, "a").more_policies);
    assert_eq!(named(&schema, "b").security, Security::Off);
}

#[test]
fn tables_secured_as_they_are_made_are() {
    let schema = one(
        "create function rls_auto_enable() returns event_trigger language plpgsql as $$
        begin execute format('alter table if exists %s enable row level security', x); end $$;
        create event trigger ensure_rls on ddl_command_end execute function rls_auto_enable();
        create table a (id int);",
    );
    assert_eq!(named(&schema, "a").security, Security::On);
}

/// Supabase stopped exposing new tables by itself: to new projects first,
/// then to every one.
#[test]
fn a_table_is_reachable_by_grants_and_by_when_it_was_made() {
    let reaches = |files: &[(&str, &str)]| {
        let table = named(&run(files), "t");
        (
            table.grants.allows(Who::Anon, Verb::Read),
            table.grants.allows(Who::User, Verb::Insert),
        )
    };
    let made = "create table t (id int);";
    let old = ("m/20240101000000_a.sql", "create table first (id int);");
    assert_eq!(reaches(&[("m/20240101000000_a.sql", made)]), (true, true));
    assert_eq!(
        reaches(&[old, ("m/20260901000000_b.sql", made)]),
        (true, true)
    );
    assert_eq!(
        reaches(&[old, ("m/20261101000000_b.sql", made)]),
        (false, false)
    );
    assert_eq!(reaches(&[("m/20260901000000_a.sql", made)]), (false, false));
    // Files with no time in their name say nothing of it.
    assert_eq!(reaches(&[("schema.sql", made)]), (true, true));
    let granted = format!(
        "{made} grant select on t to anon; grant select, insert on table public.t to authenticated;"
    );
    assert_eq!(
        reaches(&[("m/20261101000000_a.sql", &granted)]),
        (true, true)
    );
    let all = format!("{made} grant select on all tables in schema public to anon;");
    assert_eq!(reaches(&[("m/20261101000000_a.sql", &all)]), (true, false));
    let revoked = format!("{made} revoke all on t from anon;");
    assert_eq!(
        reaches(&[("m/20240101000000_a.sql", &revoked)]),
        (false, true)
    );
    let default = format!(
        "alter default privileges for role postgres in schema public revoke select, insert, update, delete on tables from anon, authenticated, service_role; {made}"
    );
    assert_eq!(
        reaches(&[("m/20240101000000_a.sql", &default)]),
        (false, false)
    );
    let others = format!(
        "alter default privileges for role supabase_admin in schema public revoke all on tables from anon; {made}"
    );
    assert_eq!(
        reaches(&[("m/20240101000000_a.sql", &others)]),
        (true, true)
    );
    let columns = format!("{made} grant select (id) on t to anon;");
    assert_eq!(
        reaches(&[("m/20261101000000_a.sql", &columns)]),
        (true, false)
    );
}

#[test]
fn a_table_no_migration_makes_is_kept_as_not_known() {
    let schema = one("alter table t enable row level security; create policy p on t using (true);");
    let table = named(&schema, "t");
    assert!(table.at.is_none() && table.more_policies);
    assert_eq!(table.policies.len(), 1);
    // Supabase's own are there before any migration.
    let own = one("create policy p on storage.objects for select using (bucket_id = 'a');");
    assert!(own.tables.is_empty());
}

#[test]
fn buckets_are_made_and_changed() {
    let schema = one(
        "insert into storage.buckets (id, name, public, file_size_limit)
        values ('avatars', 'avatars', true, 1000), ('papers', 'papers', false, null)
        on conflict (id) do nothing;
        insert into storage.buckets (id, name) values ('plain', 'plain');
        update storage.buckets set public = false where id = 'avatars';",
    );
    let said: Vec<_> = schema
        .buckets
        .values()
        .map(|b| (b.name.as_str(), b.public))
        .collect();
    assert_eq!(
        said,
        [
            ("avatars", Some(false)),
            ("papers", Some(false)),
            ("plain", Some(false))
        ]
    );
}

/// The columns as the last migration leaves them, and the tables theirs
/// are of, by the names those have now.
#[test]
fn columns_are_followed_through_every_change() {
    let schema = one(
        "create table teams (id uuid primary key);
        create table posts (
          id bigint generated always as identity primary key,
          \"Title\" varchar(80) not null default 'a, b (c)',
          price numeric(10, 2) check (price > 0),
          team uuid references teams (id) on delete cascade,
          old text,
          at timestamp with time zone default now(),
          constraint one unique (id, team),
          check (length(old) > 0)
        );
        create table pairs (a int, b uuid, primary key (a, b), foreign key (b) references public.teams (id));
        alter table posts add column if not exists id int, add tags text[], drop column old,
          add constraint x foreign key (price) references pairs (a);
        alter table posts rename column at to made;
        alter table posts rename constraint one to two;
        alter table posts alter column price type integer using price::integer, alter price set not null;
        alter table teams rename to groups;",
    );
    let said = |label: &str| -> Vec<String> {
        let columns = named(&schema, label).columns;
        let say = |c: crate::schema::Column| {
            let of = c.refers.map(|n| format!(" of {}", n.label()));
            let key = if c.key { " key" } else { "" };
            format!("{} {}{key}{}", c.name, c.kind, of.unwrap_or_default())
        };
        columns.into_iter().map(say).collect()
    };
    assert_eq!(
        said("posts"),
        [
            "id bigint key",
            "Title varchar(80)",
            "price integer of pairs",
            "team uuid of groups",
            "made timestamp with time zone",
            "tags text[]",
        ]
    );
    assert_eq!(said("pairs"), ["a int key", "b uuid key of groups"]);
}

/// SQL put together in a loop is read where all it is made of is written
/// out, in each of the ways people write one.
#[test]
fn a_loop_over_written_names_is_followed() {
    let made = "create table a (id int); create table b (id int); create table c (id int);\n";
    let bodies = [
        "declare t text; begin
          foreach t in array array['a', 'b'] loop
            execute format('alter table public.%I enable row level security', t);
            execute format('create policy \"all of %s\" on %I for select using (true)', t, t);
          end loop;
        end",
        "declare t text; names text[] := array['a', 'b']; begin
          foreach t in array names loop
            execute 'alter table ' || quote_ident(t) || ' enable row level security';
            execute 'create policy \"all of ' || t || '\" on ' || t || ' for select using (true)';
          end loop;
        end",
        "declare t text; begin
          for t in select unnest(array['a', 'b']) loop
            execute format('alter table %1$I enable row level security', t);
            execute format('create policy \"all of %1$s\" on %1$I for select using (true)', t);
          end loop;
        end",
    ];
    for body in bodies {
        let schema = one(&format!("{made}do $$ {body} $$;"));
        for name in ["a", "b"] {
            let table = named(&schema, name);
            assert_eq!(table.security, Security::On, "{name}: {body}");
            let policies: Vec<&str> = table.policies.iter().map(|p| p.name.as_str()).collect();
            assert_eq!(policies, [format!("all of {name}")], "{body}");
            assert!(!table.more_policies);
        }
        assert_eq!(named(&schema, "c").security, Security::Off);
    }
}

/// What a loop over the database's own lists did is not known, of the
/// tables it may have been; one it names itself is the only one.
#[test]
fn a_loop_over_what_is_there_leaves_doubt() {
    let schema = one("create table a (id int); create table b (id int);
        alter table a enable row level security; alter table b enable row level security;
        create policy p on a using (true); create policy p on b using (true);
        do $$ declare r record; begin
          for r in select policyname from pg_policies where tablename = 'a' loop
            execute format('drop policy %I on a', r.policyname);
          end loop;
        end $$;");
    assert!(named(&schema, "a").policies[0].doubtful);
    assert!(!named(&schema, "b").policies[0].doubtful);
}

/// What goes with a thing dropped `CASCADE`: the views of it, the views of
/// those, and the policies that ask it.
#[test]
fn cascade_takes_what_leans_on_it() {
    let schema = one(
        "create table members (user_id uuid); create table posts (id int, owner uuid, team int);
        create function is_in(t int) returns boolean language sql as $$ select true $$;
        create view v as select * from members; create view w as select * from v;
        create policy a on posts using (exists (select 1 from members where user_id = auth.uid()));
        create policy b on posts using (public.is_in(team));
        create policy c on posts using (owner = auth.uid());
        create policy d on posts using (true);
        drop table members cascade;
        drop function is_in(int) cascade;
        alter table posts drop column owner cascade;",
    );
    let tables: Vec<String> = schema.tables.keys().map(|n| n.label()).collect();
    assert_eq!(tables, ["posts"]);
    let policies = named(&schema, "posts").policies;
    let policies: Vec<&str> = policies.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(policies, ["d"]);
}
