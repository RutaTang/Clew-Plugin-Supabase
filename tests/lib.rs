//! The plugin's reading of a project, tested on this computer: everything
//! but what Clew shows of it.
#![allow(dead_code)]

#[path = "../src/access.rs"]
mod access;
#[path = "../src/code.rs"]
mod code;
#[path = "../src/config.rs"]
mod config;
#[path = "../src/drift.rs"]
mod drift;
#[path = "../src/json.rs"]
mod json;
#[path = "../src/lex.rs"]
mod lex;
#[path = "../src/live.rs"]
mod live;
#[path = "../src/map.rs"]
mod map;
#[path = "../src/own.rs"]
mod own;
#[path = "../src/project.rs"]
mod project;
#[path = "../src/rows.rs"]
mod rows;
#[path = "../src/schema.rs"]
mod schema;

#[cfg(test)]
#[path = "cases"]
mod tests {
    mod access;
    mod code;
    mod drift;
    mod json;
    mod live;
    mod map;
    mod own;
    mod project;
    mod review;
    mod round2;
    mod rows;
    mod schema;
}
