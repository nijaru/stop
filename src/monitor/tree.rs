//! A flattened projection of the current inventory; no recursive walk.

use std::collections::HashMap;

use stop::collector::Collection;

use super::state::{Identity, ProcessFilter};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Branch {
    Leaf,
    Open,
    Closed,
}

#[derive(Clone, Copy)]
pub(super) struct Row {
    pub index: usize,
    pub depth: usize,
    pub parent: Option<usize>,
    pub branch: Branch,
}

impl Row {
    pub fn flat(index: usize) -> Self {
        Self {
            index,
            depth: 0,
            parent: None,
            branch: Branch::Leaf,
        }
    }
}

#[derive(Default)]
pub(super) struct Tree {
    pub enabled: bool,
    closed: HashMap<u32, Identity>,
}

impl Tree {
    pub fn close(&mut self, id: Identity) {
        self.closed.insert(id.process.pid, id);
    }

    pub fn open(&mut self, pid: u32) {
        self.closed.remove(&pid);
    }

    pub fn toggle(&mut self) {
        self.enabled = !self.enabled;
        if !self.enabled {
            self.closed.clear();
        }
    }

    pub fn project(&mut self, data: &Collection, filter: ProcessFilter<'_>, rows: &mut Vec<Row>) {
        let processes = &data.processes;
        let by_pid: HashMap<_, _> = processes
            .iter()
            .enumerate()
            .map(|(i, p)| (p.pid, i))
            .collect();
        self.closed.retain(|pid, identity| {
            by_pid
                .get(pid)
                .is_some_and(|&i| identity.matches(data, &processes[i]))
        });

        let mut parent = vec![None; processes.len()];
        let mut first_child = vec![None; processes.len()];
        let mut next_sibling = vec![None; processes.len()];
        for (i, process) in processes.iter().enumerate().rev() {
            if let Some(p) = process.ppid.and_then(|pid| by_pid.get(&pid).copied())
                && p != i
                && !matches!((processes[p].start_time, process.start_time),
                    (Some(parent), Some(child)) if parent > child)
            {
                parent[i] = Some(p);
                next_sibling[i] = first_child[p].replace(i);
            }
        }

        // Show matching processes with their ancestry, regardless of collapse state.
        let mut shown = vec![filter.is_empty(); processes.len()];
        if !filter.is_empty() {
            for (i, process) in processes.iter().enumerate() {
                if filter.matches(process) {
                    let mut current = Some(i);
                    while let Some(index) = current.filter(|&i| !shown[i]) {
                        shown[index] = true;
                        current = parent[index];
                    }
                }
            }
        }

        let mut visited = vec![false; processes.len()];
        let mut pending = Vec::new();
        let roots = (0..processes.len()).filter(|&i| parent[i].is_none());
        // Visit roots in rank order. Rootless cycles have a deterministic break.
        for root in roots.chain(0..processes.len()) {
            pending.push((root, None, 0, false));
            while let Some((i, upstream, depth, hidden)) = pending.pop() {
                if visited[i] || !shown[i] {
                    continue;
                }
                visited[i] = true;
                let start = pending.len();
                let position = rows.len();
                let closed = filter.is_empty() && self.closed.contains_key(&processes[i].pid);
                let mut child = first_child[i];
                while let Some(c) = child {
                    if !visited[c] && shown[c] {
                        pending.push((c, Some(position), depth + 1, hidden || closed));
                    }
                    child = next_sibling[c];
                }
                // Siblings were linked in rank order. The stack pops in reverse.
                pending[start..].reverse();
                if !hidden {
                    let branch = if pending.len() == start {
                        Branch::Leaf
                    } else if closed {
                        Branch::Closed
                    } else {
                        Branch::Open
                    };
                    rows.push(Row {
                        index: i,
                        depth,
                        parent: upstream,
                        branch,
                    });
                }
            }
        }
    }
}
