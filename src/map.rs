//! What uses what in a project, for Clew to draw: the code, the edge
//! functions it calls, the database functions those call, and the tables
//! and buckets at the end of it all.

use std::collections::{BTreeMap, BTreeSet};

use crate::code::{Does, What};
use crate::project::Project;
use crate::schema::{Name, Verb};

/// A thing on the map, in the order its kinds are shown in.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Thing {
    /// A file of the app's own code.
    File(String),
    /// Its files under a folder, where there are many: the folder.
    Folder(String),
    Edge(String),
    Function(Name),
    Table(Name),
    Bucket(String),
}

impl Thing {
    fn is_code(&self) -> bool {
        matches!(self, Thing::File(_) | Thing::Folder(_))
    }
}

/// What each thing does with the ones it uses, in the order it is said.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Map(pub BTreeMap<(Thing, Thing), Vec<&'static str>>);

impl Map {
    /// The map of all of `project`.
    pub fn of(project: &Project) -> Map {
        let mut map = Map::default();
        // The edge functions each file is of: one shared by two is both's.
        let mut edges: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for edge in &project.edges {
            for file in &edge.files {
                edges.entry(file).or_default().push(&edge.name);
            }
        }
        for used in &project.uses {
            let (thing, does) = match &used.what {
                What::Table(name, does) => (Thing::Table(name.clone()), does.map(Does::title)),
                What::Function(name) => (Thing::Function(name.clone()), None),
                What::Edge(name) => (Thing::Edge(name.clone()), None),
                What::Bucket(name) => (Thing::Bucket(name.clone()), None),
            };
            match edges.get(used.path.as_str()) {
                Some(of) => {
                    for edge in of {
                        map.add(Thing::Edge(edge.to_string()), thing.clone(), does);
                    }
                }
                None => map.add(Thing::File(used.path.clone()), thing, does),
            }
        }
        let tables = &project.schema.tables;
        for function in project.schema.functions.values() {
            for (table, verb) in function.touches() {
                if tables.contains_key(&table) {
                    let function = Thing::Function(function.name.clone());
                    map.add(function, Thing::Table(table), Some(Verb::title(verb)));
                }
            }
        }
        for view in tables.values() {
            for read in &view.reads {
                if let Some(table) = project.schema.find(read) {
                    let (view, table) = (view.name.clone(), table.name.clone());
                    map.add(Thing::Table(view), Thing::Table(table), Some("Read"));
                }
            }
        }
        map
    }

    fn add(&mut self, from: Thing, to: Thing, does: Option<&'static str>) {
        if from != to {
            let said = self.0.entry((from, to)).or_default();
            said.extend(does.filter(|d| !said.contains(d)));
        }
    }

    /// Every thing on it.
    pub fn things(&self) -> BTreeSet<&Thing> {
        self.0.keys().flat_map(|(from, to)| [from, to]).collect()
    }

    /// The part of it about `thing`: what it uses, and what uses it, each
    /// in turn. Empty where it stands alone.
    pub fn about(&self, thing: &Thing) -> Map {
        let mut kept = Map::default();
        for forth in [true, false] {
            let mut seen = BTreeSet::from([thing]);
            let mut left = vec![thing];
            while let Some(at) = left.pop() {
                for ((from, to), does) in &self.0 {
                    let (near, far) = if forth { (from, to) } else { (to, from) };
                    if near == at {
                        kept.0.insert((from.clone(), to.clone()), does.clone());
                        if seen.insert(far) {
                            left.push(far);
                        }
                    }
                }
            }
        }
        kept
    }

    /// The part of it that starts at the files under `folder`.
    pub fn within(&self, folder: &str) -> Map {
        let mut kept = Map::default();
        for thing in self.things() {
            if matches!(thing, Thing::File(path) if is_under(path, folder)) {
                let about = self.about(thing);
                let own = about.0.into_iter().filter(|((from, _), _)| {
                    // Not another file that uses what this one does.
                    !from.is_code() || from == thing
                });
                kept.0.extend(own);
            }
        }
        kept
    }

    /// It with the files together by their folders, where there are more
    /// than `most`: a card for each of a hundred files says nothing.
    pub fn folded(self, most: usize) -> Map {
        let files: BTreeSet<String> = self
            .things()
            .into_iter()
            .filter_map(|thing| match thing {
                Thing::File(path) => Some(path.clone()),
                _ => None,
            })
            .collect();
        if files.len() <= most {
            return self;
        }
        let folders = folders(&files, most);
        let mut map = Map::default();
        for ((from, to), does) in self.0 {
            let from = match &from {
                Thing::File(path) => folders.get(path).cloned().unwrap_or(from),
                _ => from,
            };
            let said = map.0.entry((from, to)).or_default();
            for one in does {
                if !said.contains(&one) {
                    said.push(one);
                }
            }
        }
        map
    }
}

/// Whether the file `path` is in `folder` or below; every one is under the
/// folder of no name.
pub fn is_under(path: &str, folder: &str) -> bool {
    let rest = path.strip_prefix(folder);
    folder.is_empty() || rest.is_some_and(|rest| rest.starts_with('/'))
}

/// What stands for each of `files`, at most `most` things: the folder it is
/// in, the deepest of which go up into the ones over them until they are
/// few enough. A folder of one file is that file.
fn folders(files: &BTreeSet<String>, most: usize) -> BTreeMap<String, Thing> {
    let parent = |path: &str| {
        path.rsplit_once('/')
            .map_or("", |(over, _)| over)
            .to_string()
    };
    let mut of: BTreeMap<&String, String> = files.iter().map(|f| (f, parent(f))).collect();
    loop {
        let groups: BTreeSet<&String> = of.values().collect();
        let deep = |folder: &str| match folder {
            "" => 0,
            folder => folder.split('/').count(),
        };
        let deepest = groups.iter().map(|f| deep(f)).max().unwrap_or(0);
        if groups.len() <= most || deepest == 0 {
            break;
        }
        for folder in of.values_mut() {
            if deep(folder) == deepest {
                *folder = parent(folder);
            }
        }
    }
    let mut sizes: BTreeMap<String, usize> = BTreeMap::new();
    for folder in of.values() {
        *sizes.entry(folder.clone()).or_default() += 1;
    }
    of.into_iter()
        .map(|(file, folder)| {
            let thing = match sizes[&folder] {
                1 => Thing::File(file.clone()),
                _ => Thing::Folder(folder),
            };
            (file.clone(), thing)
        })
        .collect()
}

/// What each of `paths` is called among them: its last part, and as many
/// of the folders over it as tell it from the others. A name every folder
/// has (`page.tsx`) is called by its folder too.
pub fn names<'a>(paths: &[&'a str]) -> BTreeMap<&'a str, String> {
    const SAID_EVERYWHERE: [&str; 12] = [
        "index", "page", "route", "layout", "main", "mod", "app", "+page", "+server", "+layout",
        "actions", "__init__",
    ];
    let tail = |path: &str, parts: usize| -> String {
        let from = path.rmatch_indices('/').nth(parts - 1);
        from.map_or(path, |(at, _)| &path[at + 1..]).to_string()
    };
    let mut parts: BTreeMap<&str, usize> = paths
        .iter()
        .map(|path| {
            let file = path.rsplit('/').next().unwrap_or(path);
            let stem = file.split('.').next().unwrap_or(file);
            (*path, 1 + SAID_EVERYWHERE.contains(&stem) as usize)
        })
        .collect();
    loop {
        let mut said: BTreeMap<String, Vec<&str>> = BTreeMap::new();
        for (path, parts) in &parts {
            said.entry(tail(path, *parts)).or_default().push(path);
        }
        let mut longer = false;
        for alike in said.values().filter(|alike| alike.len() > 1) {
            for path in alike {
                let folders = path.matches('/').count();
                if let Some(parts) = parts.get_mut(path).filter(|parts| **parts <= folders) {
                    *parts += 1;
                    longer = true;
                }
            }
        }
        if !longer {
            break;
        }
    }
    parts
        .iter()
        .map(|(path, n)| (*path, tail(path, *n)))
        .collect()
}
