//! A whole project: what is found in it, and what is said to look at.

use std::collections::BTreeMap;

use crate::project::{Files, Gate, Project, projects};
use crate::schema::Name;

pub struct Folder(pub BTreeMap<String, String>);

impl Files for Folder {
    fn paths(&self) -> Vec<String> {
        self.0.keys().cloned().collect()
    }
    fn read(&self, path: &str) -> Option<String> {
        self.0.get(path).cloned()
    }
    /// Every file: what is looked for is the app's search to know.
    fn with(&self, _sign: &str) -> Option<Vec<String>> {
        Some(self.paths())
    }
}

fn read(files: &[(&str, &str)]) -> Vec<Project> {
    let files = files.iter().map(|(p, t)| (p.to_string(), t.to_string()));
    projects(&Folder(files.collect()))
}

fn findings(files: &[(&str, &str)]) -> Vec<String> {
    let projects = read(files);
    let all = projects.iter().flat_map(|p| &p.findings);
    all.map(|f| format!("{} | {} | {}:{}", f.title, f.detail, f.at.path, f.at.line))
        .collect()
}

const M: &str = "supabase/migrations/20240101000000_a.sql";

#[test]
fn what_is_open_is_said_first() {
    let sql = "create table audit (id int);
create table posts (id int, user_id uuid);
alter table posts enable row level security;
create policy \"Read\" on posts for select using (true);
create policy \"Edit\" on posts for update using (true);
create view feed as select * from posts;
create view safe with (security_invoker = on) as select * from posts;
create table notes (id int);
alter table notes enable row level security;
create policy \"Any\" on notes to authenticated using (true);
create table mail (id int);
alter table mail enable row level security;
create policy \"Join\" on mail for insert with check (true);";
    assert_eq!(
        findings(&[(M, sql)]),
        [
            format!("audit is open to anyone | Row-level security is off | {M}:1"),
            format!("feed skips its tables' policies | The view runs as its owner | {M}:6"),
            format!("Anyone can change posts | Edit | {M}:5"),
            format!("Anyone can add to mail | Join | {M}:13"),
            format!("Anyone signed in can write to notes | Any | {M}:10"),
        ]
    );
}

/// Code that asks for what no policy allows gets nothing back, and no
/// error: said at the code. Not of code with the key that steps past them.
#[test]
fn code_that_gets_nothing_is_said() {
    let sql = "create table teams (id int);
alter table teams enable row level security;
create schema private; create table private.keys (id int);";
    let reads = "import { supabase } from './supabase';\nsupabase.from('teams').select();\nsupabase.from('teams').select('id');\nsupabase.schema('private').from('keys').select();";
    assert_eq!(
        findings(&[(M, sql), ("app/a.ts", reads)]),
        ["No one can read teams | No policy allows it | app/a.ts:2"]
    );
    let admin = reads.replace(
        "import { supabase }",
        "import { supabaseAdmin as supabase }",
    );
    for (path, text) in [
        ("app/a.ts", admin.as_str()),
        ("app/a.test.ts", reads),
        (
            "app/a.ts",
            "// SUPABASE_SERVICE_ROLE_KEY\nsupabase.from('teams').select()",
        ),
    ] {
        assert_eq!(findings(&[(M, sql), (path, text)]), [""; 0], "{path}");
    }
    let late = M.replace("2024", "2027");
    let open = "create table t (id int); alter table t enable row level security; create policy a on t using (true);";
    assert_eq!(
        findings(&[(&late, open), ("a.ts", "supabase.from('t').insert({})")]),
        ["No one can add to t | Not granted to the API | a.ts:1"]
    );
}

#[test]
fn edge_functions_say_what_they_ask_for() {
    let config = "[api]\nschemas = [\"public\",\n  \"shop\"] # two\n\n[functions.hook]\nverify_jwt = false\n[functions.\"open\"]\nverify_jwt = false # for now\n[functions.user]\nverify_jwt = false\n[storage.buckets.avatars]\npublic = true\n";
    let files = [
        ("supabase/config.toml", config),
        (
            "supabase/functions/_shared/auth.ts",
            "export const me = (c) => c.auth.getUser(token);",
        ),
        (
            "supabase/functions/hook/index.ts",
            "const event = stripe.webhooks.constructEvent(body, sig, secret);",
        ),
        (
            "supabase/functions/open/index.ts",
            "const db = createClient(url, Deno.env.get('SUPABASE_SERVICE_ROLE_KEY')); db.from('teams').select(); // supabase",
        ),
        (
            "supabase/functions/plain/index.ts",
            "Deno.serve(() => new Response('hi'))",
        ),
        (
            "supabase/functions/user/index.ts",
            "import { me } from \"../_shared/auth.ts\";",
        ),
        (
            "supabase/functions/sdk/index.ts",
            "withSupabase({ auth: 'user' }, f)",
        ),
        (
            "app/a.ts",
            "supabase.functions.invoke('hook'); supabase.functions.invoke('gone');",
        ),
        (
            M,
            "create table shop.items (id int); select net.http_post('https://x.supabase.co/functions/v1/plain');",
        ),
    ];
    let projects = read(&files);
    let [project] = &projects[..] else { panic!() };
    let gates: Vec<_> = project
        .edges
        .iter()
        .map(|e| (e.name.as_str(), e.gate))
        .collect();
    assert_eq!(
        gates,
        [
            ("hook", Gate::Own),
            ("open", Gate::Open),
            ("plain", Gate::Key),
            ("sdk", Gate::User),
            ("user", Gate::User),
        ]
    );
    assert!(project.edges[1].admin && !project.edges[0].admin);
    assert_eq!(project.served, ["public", "shop", "public"]);
    assert_eq!(project.schema.buckets["avatars"].public, Some(true));
    assert_eq!(
        findings(&files),
        ["open answers anyone | Its JWT check is off | supabase/config.toml:8"]
    );
    let calls: Vec<_> = project
        .uses_of(|w| matches!(w, crate::code::What::Edge(_)))
        .iter()
        .map(|u| u.path.as_str())
        .collect();
    assert_eq!(calls, [M, "app/a.ts"]);
}

/// The key itself is in no finding.
#[test]
fn a_secret_key_in_a_browser_or_a_file_is_said() {
    let claims = "eyJpc3MiOiJzdXBhYmFzZSIsInJvbGUiOiJzZXJ2aWNlX3JvbGUifQ";
    let token = format!("const k = 'eyJhbGciOiJIUzI1NiJ9.{claims}.c2ln'; // supabase");
    let new = format!("KEY={}{}", "sb_secret_", "aB3dE5fG7hJ9kL1mN3pQ5r");
    let found = findings(&[
        (M, "create schema x;"),
        (
            ".env.example",
            "NEXT_PUBLIC_SUPABASE_SERVICE_ROLE_KEY=\nSUPABASE_SERVICE_ROLE_KEY=",
        ),
        (
            "a.tsx",
            "\"use client\";\nconst k = process.env.SUPABASE_SERVICE_ROLE_KEY;",
        ),
        ("b.ts", &token),
        ("c.env", &new),
        (
            "server.ts",
            "const k = process.env.SUPABASE_SERVICE_ROLE_KEY; supabase",
        ),
        ("d.env", "KEY=sb_secret_xxxxxxxxxxxxxxxxxxxxxxxx"),
        ("README.md", &new),
        (".env.local", "# supabase\nSUPABASE_URL="),
        ("supabase/functions/a/index.ts", "x"),
    ]);
    assert_eq!(
        found,
        [
            "Secret key sent to the browser | .env.example | .env.example:1",
            "Secret key written in a file | b.ts | b.ts:1",
            "Secret key written in a file | c.env | c.env:1",
        ]
    );
    assert!(
        !found
            .iter()
            .any(|f| f.contains("sb_secret_") || f.contains("eyJ"))
    );
}

#[test]
fn a_project_is_found_where_it_is() {
    assert!(
        read(&[
            ("a.ts", "const x = 1"),
            ("db/a.sql", "create table t (id int)")
        ])
        .is_empty()
    );
    // One made on Supabase's own page: only its code speaks of it.
    let projects = read(&[(
        "a.ts",
        "import s from '@supabase/supabase-js'; s.from('t').select()",
    )]);
    assert!(projects[0].schema.tables[&Name::of_label("t")].at.is_none());
    assert!(projects[0].findings.is_empty());
    // Two side by side keep their own code.
    let two = read(&[
        (
            "web/supabase/migrations/20240101000000_a.sql",
            "create table a (id int);",
        ),
        ("web/app.ts", "supabase.from('a').select()"),
        (
            "shop/supabase/migrations/20240101000000_a.sql",
            "create table b (id int);",
        ),
        ("shop/app.ts", "supabase.from('b').select()"),
    ]);
    let said: Vec<_> = two
        .iter()
        .map(|p| (p.base.as_str(), p.schema.tables.len(), p.uses.len()))
        .collect();
    assert_eq!(said, [("shop", 1, 1), ("web", 1, 1)]);
}

/// A client made with the secret key in one file is used in others, which
/// do not say so: what those ask is not said to get nothing.
#[test]
fn a_client_with_the_key_from_another_file_is_not_held_to_policies() {
    let closed = "create table posts (id int);\nalter table posts enable row level security;";
    let uses = |import: &str| {
        let text = format!("{import}\nexport const all = () => db.from('posts').select()\n");
        let files = [
            (M, closed),
            (
                "lib/db.ts",
                "export const db = createClient(url, process.env.SUPABASE_SERVICE_ROLE_KEY)",
            ),
            (
                "lib/web.ts",
                "export const db = createClient(url, process.env.ANON_KEY)",
            ),
            ("app/a.ts", text.as_str()),
        ];
        findings(&files)
    };
    assert_eq!(uses("import { db } from '@/lib/db'"), Vec::<String>::new());
    let held = uses("import { db } from '@/lib/web' // supabase");
    assert_eq!(held.len(), 1, "{held:?}");
}
