//! The rules the crate list (docs/crate-list.md) must follow. Each failure is one line naming the crate.

use crate::parse::Parsed;
use std::collections::HashMap;

/// Returns every rule broken, in file order per rule. Empty means the file is fine.
pub fn check(parsed: &Parsed) -> Vec<String> {
    let mut fails = parsed.problems.clone();

    // Name -> index of its first listing. Later listings are duplicates.
    let mut first: HashMap<&str, usize> = HashMap::new();
    for (i, c) in parsed.crates.iter().enumerate() {
        if let Some(&j) = first.get(c.name.as_str()) {
            fails.push(format!(
                "crate {}: listed twice (lines {} and {})",
                c.name, parsed.crates[j].line, c.line
            ));
        } else {
            first.insert(&c.name, i);
        }
    }

    for c in &parsed.crates {
        for u in &c.uses {
            if !first.contains_key(u.as_str()) {
                fails.push(format!(
                    "crate {} (line {}): uses unknown crate {u}",
                    c.name, c.line
                ));
            }
        }
    }

    let circles = find_circles(parsed, &first);
    let mut in_circle = vec![false; parsed.crates.len()];
    for path in &circles {
        for &i in path {
            in_circle[i] = true;
        }
        let mut names: Vec<&str> = path
            .iter()
            .map(|&i| parsed.crates[i].name.as_str())
            .collect();
        names.push(names[0]);
        fails.push(format!("circle: {}", names.join(" ← ")));
    }

    for c in &parsed.crates {
        // A circle has no correct tier, and an unknown name has no tier at all;
        // both are reported above already.
        let skip = in_circle[first[c.name.as_str()]]
            || c.uses.iter().any(|u| !first.contains_key(u.as_str()));
        if skip {
            continue;
        }
        let deepest = c
            .uses
            .iter()
            .map(|u| &parsed.crates[first[u.as_str()]])
            .max_by_key(|d| d.tier);
        let expected = deepest.map_or(0, |d| d.tier + 1);
        if c.tier != expected {
            let why = match deepest {
                None => "it uses nothing".to_string(),
                Some(d) => format!("its deepest use {} is tier {}", d.name, d.tier),
            };
            fails.push(format!(
                "crate {} (line {}): listed in tier {} but should be tier {expected} ({why})",
                c.name, c.line, c.tier
            ));
        }
    }

    for f in &parsed.feedback {
        if !first.contains_key(f.target.as_str()) {
            fails.push(format!(
                "feedback arrow (line {}): target {} is not a listed crate",
                f.line, f.target
            ));
        }
    }

    fails
}

/// Finds circles among `←` uses. Returns one path per circle (as crate
/// indexes, each crate using the next, the last using the first). Every
/// strongly connected group of crates yields one path through it.
fn find_circles(parsed: &Parsed, first: &HashMap<&str, usize>) -> Vec<Vec<usize>> {
    let n = parsed.crates.len();
    // Edges from each first listing to the first listing of each crate it uses.
    let edges: Vec<Vec<usize>> = (0..n)
        .map(|i| {
            if first[parsed.crates[i].name.as_str()] != i {
                return Vec::new();
            }
            parsed.crates[i]
                .uses
                .iter()
                .filter_map(|u| first.get(u.as_str()).copied())
                .collect()
        })
        .collect();

    let mut circles = Vec::new();
    let mut tarjan = Tarjan::new(n);
    for v in 0..n {
        if tarjan.index[v].is_none() {
            tarjan.visit(v, &edges);
        }
    }
    for group in tarjan.groups {
        let start = *group.iter().min().expect("groups are never empty");
        let self_loop = edges[start].contains(&start);
        if group.len() > 1 || self_loop {
            circles.push(path_within(start, &group, &edges));
        }
    }
    circles.sort();
    circles
}

/// A path from `start` back to `start` that stays inside `group`.
fn path_within(start: usize, group: &[usize], edges: &[Vec<usize>]) -> Vec<usize> {
    // Breadth-first search for the shortest way back to start.
    let mut prev: HashMap<usize, usize> = HashMap::new();
    let mut queue = std::collections::VecDeque::from([start]);
    while let Some(v) = queue.pop_front() {
        for &w in &edges[v] {
            if !group.contains(&w) {
                continue;
            }
            if w == start {
                let mut path = vec![v];
                let mut cur = v;
                while cur != start {
                    cur = prev[&cur];
                    path.push(cur);
                }
                path.reverse();
                return path;
            }
            if let std::collections::hash_map::Entry::Vacant(e) = prev.entry(w) {
                e.insert(v);
                queue.push_back(w);
            }
        }
    }
    unreachable!("a strongly connected group always leads back to its start")
}

/// Tarjan's strongly connected components.
struct Tarjan {
    next: usize,
    index: Vec<Option<usize>>,
    low: Vec<usize>,
    on_stack: Vec<bool>,
    stack: Vec<usize>,
    groups: Vec<Vec<usize>>,
}

impl Tarjan {
    fn new(n: usize) -> Self {
        Tarjan {
            next: 0,
            index: vec![None; n],
            low: vec![0; n],
            on_stack: vec![false; n],
            stack: Vec::new(),
            groups: Vec::new(),
        }
    }

    fn visit(&mut self, v: usize, edges: &[Vec<usize>]) {
        self.index[v] = Some(self.next);
        self.low[v] = self.next;
        self.next += 1;
        self.stack.push(v);
        self.on_stack[v] = true;
        for &w in &edges[v] {
            match self.index[w] {
                None => {
                    self.visit(w, edges);
                    self.low[v] = self.low[v].min(self.low[w]);
                }
                Some(iw) if self.on_stack[w] => self.low[v] = self.low[v].min(iw),
                Some(_) => {}
            }
        }
        if Some(self.low[v]) == self.index[v] {
            let mut group = Vec::new();
            loop {
                let w = self.stack.pop().expect("v is on the stack");
                self.on_stack[w] = false;
                group.push(w);
                if w == v {
                    break;
                }
            }
            self.groups.push(group);
        }
    }
}
