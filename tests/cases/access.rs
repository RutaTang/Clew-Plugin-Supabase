//! What policies let through, in words.

use crate::access::{access, label};
use crate::schema::{Name, Schema, Verb, Who};

const TABLE: &str = "create table posts (id uuid primary key, user_id uuid, status text);
alter table posts enable row level security;\n";

fn run(sql: &str) -> Schema {
    let mut schema = Schema::default();
    schema.run("supabase/migrations/20240101000000_a.sql", sql);
    schema
}

/// What reading `posts` comes to for someone not signed in, and signed in,
/// under one policy with the condition `using`.
fn read(using: &str) -> (String, String) {
    reads(&format!(
        "create policy p on posts for select using ({using});"
    ))
}

fn reads(policies: &str) -> (String, String) {
    let schema = run(&format!("{TABLE}{policies}"));
    let table = &schema.tables[&Name::of_label("posts")];
    let of = |who| access(&schema, table, who, Verb::Read).words();
    (of(Who::Anon), of(Who::User))
}

fn both(anon: &str, user: &str) -> (String, String) {
    (anon.into(), user.into())
}

#[test]
fn the_conditions_people_write_are_said_in_words() {
    for (using, anon, user) in [
        ("true", "All rows", "All rows"),
        ("false", "No", "No"),
        ("auth.uid() = user_id", "No", "Own rows"),
        ("user_id = auth.uid()", "No", "Own rows"),
        ("(select auth.uid()) = user_id", "No", "Own rows"),
        ("auth.uid()::text = posts.user_id::text", "No", "Own rows"),
        // As `supabase db dump` writes it.
        (
            r#"(( SELECT "auth"."uid"() AS "uid") = "user_id")"#,
            "No",
            "Own rows",
        ),
        ("(auth.jwt() ->> 'sub')::uuid = user_id", "No", "Own rows"),
        ("auth.jwt() ->> 'email' = email", "No", "Own rows"),
        ("auth.role() = 'authenticated'", "No", "All rows"),
        ("(select auth.role()) = 'anon'", "All rows", "No"),
        (
            "auth.role() in ('anon', 'authenticated')",
            "All rows",
            "All rows",
        ),
        ("auth.role() = 'service_role'", "No", "No"),
        ("auth.uid() is not null", "No", "All rows"),
        ("auth.uid() is null", "All rows", "No"),
        ("not (auth.uid() is null)", "No", "All rows"),
        ("1 = 1", "All rows", "All rows"),
        (
            "status = 'published'",
            "status = 'published'",
            "status = 'published'",
        ),
        (
            "auth.uid() = user_id and status = 'draft'",
            "No",
            "Own rows where status = 'draft'",
        ),
        (
            "auth.uid() = user_id or status = 'published'",
            "status = 'published'",
            "Own rows or status = 'published'",
        ),
        (
            "(auth.uid() = user_id and status = 'draft') or status = 'published'",
            "status = 'published'",
            "status = 'published' or own rows where status = 'draft'",
        ),
        (
            "created_at between '2024-01-01' and '2025-01-01' and auth.uid() = user_id",
            "No",
            "Own rows where created_at between '2024-01-01' and '2025-01-01'",
        ),
        (
            "auth.uid() = any(members)",
            "No",
            "auth.uid() = any (members)",
        ),
        (
            "exists (select 1 from members m where m.team_id = posts.team_id and m.user_id = auth.uid())",
            "No",
            "Through members",
        ),
        (
            "team_id in (select team_id from members where user_id = (select auth.uid()))",
            "No",
            "Through members",
        ),
        (
            "auth.uid() in (select user_id from admins)",
            "No",
            "auth.uid() in (select user_id from admins)",
        ),
    ] {
        assert_eq!(read(using), both(anon, user), "{using}");
    }
}

/// What cannot be worked out is said as it is written, to both: never taken
/// for a no.
#[test]
fn what_is_not_known_is_never_a_no() {
    for using in [
        "is_member(team_id)",
        "has_role(auth.uid(), 'admin')",
        "not exists (select 1 from bans where bans.user_id = auth.uid() and x)",
        "(select count(*) from members where user_id = auth.uid()) = 0",
        "exists (select 1 from a where auth.uid() = a.x union select 1 from b)",
        "coalesce(auth.uid() = user_id, true)",
        "auth.uid() is distinct from user_id",
        "case when auth.uid() = user_id then true else public end",
    ] {
        let (anon, _) = read(using);
        assert!(anon != "No", "{using}: {anon}");
    }
}

#[test]
fn policies_add_up_and_the_restrictive_ones_narrow() {
    let own = "create policy a on posts for select to authenticated using (auth.uid() = user_id);";
    let live = "create policy b on posts for select using (status = 'published');";
    assert_eq!(reads(own), both("No", "Own rows"));
    assert_eq!(
        reads(&format!("{own}{live}")),
        both("status = 'published'", "Own rows or status = 'published'")
    );
    let narrow = "create policy c on posts as restrictive for select using (not archived);";
    assert_eq!(
        reads(&format!("{own}{narrow}")),
        both("No", "Own rows where not archived")
    );
    assert_eq!(reads(narrow), both("No", "No"));
    assert_eq!(
        reads(&format!("{own}{live}{narrow}")),
        both(
            "status = 'published' and not archived",
            "(own rows or status = 'published') and not archived"
        )
    );
}

/// Each verb asks what PostgreSQL asks of it.
#[test]
fn each_verb_asks_its_own_condition() {
    let of = |sql: &str, verb| {
        let schema = run(&format!("{TABLE}{sql}"));
        let table = &schema.tables[&Name::of_label("posts")];
        access(&schema, table, Who::User, verb).words()
    };
    let all = "create policy a on posts using (auth.uid() = user_id);";
    for verb in Verb::ALL {
        assert_eq!(of(all, verb), "Own rows");
    }
    // A new row has nothing to ask `USING` of.
    let insert = "create policy a on posts for insert with check (true);";
    assert_eq!(of(insert, Verb::Insert), "All rows");
    assert_eq!(of(insert, Verb::Read), "No");
    // PostgreSQL lets nothing through one that says nothing.
    assert_eq!(of("create policy a on posts for select;", Verb::Read), "No");
    // A row is found before it is changed.
    let update = "create policy a on posts for update using (auth.uid() = user_id);";
    assert_eq!(of(update, Verb::Update), "No");
    let read = "create policy b on posts for select using (true);";
    assert_eq!(of(&format!("{update}{read}"), Verb::Update), "Own rows");
    let check = "create policy a on posts for update using (auth.uid() = user_id) with check (status = 'draft');";
    assert_eq!(
        of(&format!("{check}{read}"), Verb::Update),
        "Own rows where status = 'draft'"
    );
}

/// The project's own functions are followed where they are one query.
#[test]
fn a_function_of_the_project_is_followed() {
    let uses = "create policy p on posts for select using (is_member(auth.uid(), team_id));";
    for body in [
        "language sql security definer as $$ select exists (select 1 from members where user_id = _user and team_id = _team) $$",
        "language sql as $$ select exists (select 1 from members where user_id = $1 and team_id = $2); $$",
        "language plpgsql as $$ begin return exists (select 1 from members where user_id = _user); end; $$",
        "return exists (select 1 from members where user_id = _user)",
    ] {
        let made =
            format!("create function is_member(_user uuid, _team uuid) returns boolean {body};");
        let (anon, user) = reads(&format!("{made}{uses}"));
        assert_eq!(anon, "No", "{body}");
        assert_eq!(user, "is_member(auth.uid(), team_id)");
    }
    // One that does more than answer is not guessed at.
    let made = "create function is_member(a uuid, b uuid) returns boolean language plpgsql as $$ begin if a is null then return true; end if; return false; end; $$;";
    assert_eq!(
        reads(&format!("{made}{uses}")).0,
        "is_member(auth.uid(), team_id)"
    );
}

#[test]
fn a_table_wears_who_may_read_it() {
    let label_of = |sql: &str| {
        let schema = run(&format!("{TABLE}{sql}"));
        label(&schema, &schema.tables[&Name::of_label("posts")])
    };
    for (sql, wears) in [
        ("alter table posts disable row level security;", "Anyone"),
        ("", "No One"),
        (
            "create policy a on posts for select using (true);",
            "Anyone",
        ),
        (
            "create policy a on posts for select to authenticated using (true);",
            "Signed In",
        ),
        (
            "create policy a on posts for select using (auth.uid() = user_id);",
            "Own Rows",
        ),
        (
            "create policy a on posts for select using (status = 'live');",
            "Some Rows",
        ),
        (
            "create policy a on posts for insert with check (true);",
            "Write Only",
        ),
        ("revoke all on posts from anon, authenticated;", "No One"),
    ] {
        assert_eq!(label_of(sql), wears, "{sql}");
    }
}
