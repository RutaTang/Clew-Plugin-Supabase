//! Supabase in Clew: who can reach each table, and which code uses it.
//!
//! [`schema`] replays the project's migrations, [`access`] works out what
//! their policies let through, [`code`] finds where the code uses Supabase,
//! [`project`] puts them together, [`map`] says what uses what, and
//! [`page`] shows it. [`live`] is what Supabase says of the project as it
//! runs, where the user connected it, [`own`] what a server of the user's
//! own does, [`rows`] what is in its tables and [`drift`] what differs from
//! the files; [`livepage`] shows that.

mod access;
mod code;
mod config;
mod drift;
mod json;
mod lex;
mod live;
mod livepage;
mod map;
mod own;
mod page;
mod project;
mod rows;
mod schema;

use clew_plugin_sdk::{Invocation, Outcome, Plugin, View};

struct Supabase;

/// What a project that has none is told.
const NONE: &str = "No Supabase Project";

impl Plugin for Supabase {
    /// The page of the whole project, or the one a row opens.
    fn run(command: &str, context: Invocation) -> Result<Outcome, String> {
        let input = context.input.unwrap_or_default();
        let gone = || "No longer in this project".to_string();
        let projects = project::projects(&page::Open);
        if command == "overview" {
            return match projects.is_empty() {
                true => Err(NONE.into()),
                false => Ok(Outcome::Show(page::overview(&projects))),
            };
        }
        if command == "findings" {
            return Ok(Outcome::Show(page::findings(&projects, &input)));
        }
        if command == "connections" {
            let project = projects.iter().find(|p| p.base == input);
            return Ok(Outcome::Show(page::connections(project.ok_or_else(gone)?)));
        }
        // From the palette, with no row to say which: the only one, or the
        // first.
        if command == "live" && input.is_empty() {
            let project = projects.first().ok_or_else(|| NONE.to_string())?;
            return Ok(livepage::live(project));
        }
        let (project, what) = page::named(&projects, &input).ok_or_else(gone)?;
        match command {
            "live" => return Ok(livepage::live(project)),
            "live-again" => return Ok(livepage::again(&what)),
            "live-errors" => return Ok(livepage::errors(project)),
            "live-schema" => return Ok(livepage::schema(project)),
            "live-advice" => return Ok(livepage::advice(project, &what)),
            "live-tables" => return Ok(livepage::tables(project)),
            "live-rows" => return Ok(livepage::rows(project, &what)),
            "live-row" => return Ok(livepage::row(project, &what)),
            "live-projects" => return Ok(livepage::choices(project)),
            "live-use" => return Ok(livepage::choose(project, &what)),
            _ => {}
        }
        let view = match command {
            "table" => page::table(project, &what),
            "edge" => page::edge(project, &what),
            "function" => page::function(project, &what),
            "bucket" => page::bucket(project, &what),
            "folder" => page::folder(project, &what),
            other => return Err(format!("no command {other}")),
        };
        view.map(Outcome::Show).ok_or_else(gone)
    }

    fn view(_view: &str, _context: Invocation) -> Result<View, String> {
        match project::projects(&page::Open) {
            projects if projects.is_empty() => Err(NONE.into()),
            projects => Ok(page::sidebar(&projects)),
        }
    }
}

clew_plugin_sdk::export!(Supabase);
