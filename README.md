# Supabase for Clew

A [Clew](https://github.com/RutaTang/Clew) plugin that shows a Supabase project beside its code: **who can reach each table, which code uses it, and how the project runs.**

In Supabase an app's access rules live in SQL policies, far from the code they protect. This plugin replays your migrations, works out what the policies let through, and says it in plain words. Connect it to your project and it also shows errors, usage, the rows of each table, and where the database no longer matches your migrations.

It works with projects on supabase.com and with Supabase you host yourself.

![Clew with the Supabase list on the left, and the project's page: its numbers, what to look at first, and a diagram of which code uses which tables](docs/supabase.png)

## Install

It needs Clew 0.11.0 or later. In Clew, open **Settings → Plugins**, find **Supabase** under the plugin registry and press **Install**. It adds two things:

- **A Supabase icon on the right** opens a page about the whole project.
- **A Supabase list in the sidebar** (in its ⋯ menu) is for looking something up while you read code. What is open to anyone has a red icon.

It reads the open project's files. It connects to nothing until you connect it yourself, and it never changes anything in your project or your database.

## What it shows

The project's page begins with **Look At First**, what is open or likely wrong:

- a table with row-level security off
- a view that skips its tables' policies
- a policy that lets anyone write
- an edge function that checks no one
- a secret key sent to the browser, or written in a file
- code that asks for something no policy allows, so it gets nothing back

Under it, every table has a row that says who can read, insert, update and delete, and how many files use it. Press a table, there or in the sidebar, for its own page:

- who can do what, for people who are signed in and people who aren't
- its columns, and the tables they link to
- its policies, each with its rule
- every place in the code that uses it

Edge functions, database functions and storage buckets have pages too, with what they ask for and where they are called.

**Connections** draws the same as a diagram: the code on the left, the edge functions in the middle, the tables and buckets on the right. Click a card to see what it is joined to, and click it again to open it.

## Connect it to your project

Press **Live** at the top of the sidebar list. The first time, Clew opens the plugin's settings.

**A project on supabase.com** needs a token. Press **Create a Token**, give it this project only, and read-only access to project settings, logs, usage analytics, advisors, edge functions and the database. Paste it and press **Connect**.

**Supabase you host yourself** needs two things:

| | Address | Key |
|---|---|---|
| Docker | Where its gateway is, such as `http://localhost:8000` or `https://supabase.example.com` | `SERVICE_ROLE_KEY` in its `.env` file |
| `supabase start` on your computer | `http://127.0.0.1:54321` | The secret key that `supabase status` shows |

That key can do everything in the project, so treat it as a password. Clew only reads with it.

Clew keeps the token or key on your computer and sends it only to that address. The plugin never sees it, and Clew refuses any request that isn't in [plugin.toml](plugin.toml).

## What Live shows

![The Live page: requests, errors, advice and schema differences in numbers, then each service's health and the latest errors](docs/live.png)

| | supabase.com | Self-hosted |
|---|---|---|
| Whether each service is up | Yes | Yes |
| Schema Differences: tables, columns and policies that your migrations and the database don't share | Yes | Yes |
| The rows of each table, 50 at a time | Yes | Yes |
| Errors in the last 24 hours, each leading to the function or table it came from | Yes | No |
| Requests, and what is called most | Yes | No |
| Supabase's own security and speed advice | Yes | No |

Self-hosted Supabase doesn't serve the last three to a tool like this one. Its Studio shows the logs, and **Open Studio** takes you there.

Rows may hold your customers' personal data. They are shown on the page only: nothing writes them to disk or sends them to an AI.

## What the icons mean

Point at an icon to see its label.

| Icon | Label | Who it is |
|---|---|---|
| Globe | Anyone | People who aren't signed in too |
| Two people | Signed In | Everyone signed in |
| One person | Own Rows | Each person, the rows that hold their user id |
| Funnel | Some Rows | The rows a policy picks, by its rule |
| Pencil | Write Only | No one can read it, though some can write |
| Dash | No One | No one, except code with the secret key |
| Padlock | Private | No one through the API, which doesn't serve its schema |
| Eye | View | Whoever can read the tables behind it |
| Question mark | Unknown | The project doesn't say |

An edge function may also have a **key** (it takes any of the project's keys) or a **shield** (it checks a secret or a signature of its own). A database function with a **bolt** skips policies.

## How far to trust it

- **Who can reach what is read from your migrations.** A policy changed on Supabase's website and never saved as a migration isn't counted there. Once connected, it is under Schema Differences.
- **What it can't work out, it doesn't guess.** It shows the rule as it is written, or says "Some rows" or "Unknown".
- **It isn't a security audit.** A short list means it found little, not that there is nothing to find.

It follows `GRANT`, `REVOKE` and default privileges, including [Supabase's change of 2026](https://supabase.com/changelog/45329) that stopped exposing new tables by default.

It finds calls made with the Supabase client in JavaScript, TypeScript, Vue, Svelte, Astro, Python, Dart, Swift and Kotlin.

## Work on it

The code is in `src/`. Everything but the pages is plain Rust, with tests that run on your computer:

```bash
cargo test --manifest-path tests/Cargo.toml
```

Clew builds the plugin itself. Copy `plugin.toml` and `src/` into `plugins/source/supabase` in Clew's data folder (`~/Library/Application Support/clew` on a Mac, `~/.local/share/clew` on Linux), and ask an agent connected to Clew to build and install it. [Clew's plugin guide](https://github.com/RutaTang/Clew/blob/main/docs/plugins.md) says more.

This plugin isn't made or endorsed by Supabase.
