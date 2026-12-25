//! Who is whose child (D-77): the parent of every process on the machine,
//! kept between the reads.
//!
//! A process keeps its parent until that parent dies, so only the processes
//! new since the last read and the ones whose parent is gone are read
//! again; the hundreds of others cost their line in the list of `/proc`.

use std::collections::{HashMap, HashSet};

/// Every process's parent, as last read.
#[derive(Debug, Default)]
pub(crate) struct ProcessTree {
    /// `None`: it could not be read, so it is nobody's child.
    parents: HashMap<i32, Option<i32>>,
}

impl ProcessTree {
    /// Brings the tree up to `listed`, the PIDs running now, asking
    /// `parent_of` for the ones it cannot know.
    pub(crate) fn update(&mut self, listed: &[i32], mut parent_of: impl FnMut(i32) -> Option<i32>) {
        let running: HashSet<i32> = listed.iter().copied().collect();
        self.parents.retain(|pid, parent| {
            running.contains(pid)
                && parent.is_none_or(|parent| parent == 0 || running.contains(&parent))
        });
        for pid in listed {
            self.parents.entry(*pid).or_insert_with(|| parent_of(*pid));
        }
    }

    /// `pid` was read again and has `parent` now.
    pub(crate) fn correct(&mut self, pid: i32, parent: Option<i32>) {
        self.parents.insert(pid, parent);
    }

    /// Each parent's children.
    pub(crate) fn children(&self) -> Children {
        let mut children: HashMap<i32, Vec<i32>> = HashMap::new();
        for (pid, parent) in &self.parents {
            if let Some(parent) = parent {
                children.entry(*parent).or_default().push(*pid);
            }
        }
        Children(children)
    }
}

/// The tree seen from above, for one read.
#[derive(Debug)]
pub(crate) struct Children(HashMap<i32, Vec<i32>>);

impl Children {
    /// The descendants of `pid` at any depth, each once.
    pub(crate) fn descendants_of(&self, pid: i32) -> Vec<i32> {
        let mut seen = HashSet::from([pid]);
        let mut found = Vec::new();
        let mut pending = vec![pid];
        while let Some(parent) = pending.pop() {
            for child in self.0.get(&parent).into_iter().flatten() {
                // A PID reused while the list was read could close a loop.
                if seen.insert(*child) {
                    found.push(*child);
                    pending.push(*child);
                }
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn descendants(tree: &ProcessTree, pid: i32) -> Vec<i32> {
        let mut found = tree.children().descendants_of(pid);
        found.sort_unstable();
        found
    }

    #[test]
    fn descendants_count_at_any_depth_and_other_branches_do_not() {
        let mut tree = ProcessTree::default();
        let parent = |pid| match pid {
            10 | 20 => Some(1),
            11 => Some(10),
            12 => Some(11),
            _ => Some(0),
        };
        tree.update(&[1, 10, 11, 12, 20], parent);
        assert_eq!(descendants(&tree, 10), [11, 12]);
        assert_eq!(descendants(&tree, 12), Vec::<i32>::new());
        assert_eq!(descendants(&tree, 99), Vec::<i32>::new());
    }

    #[test]
    fn only_new_processes_and_orphans_are_read_again() {
        let mut tree = ProcessTree::default();
        tree.update(&[1, 10, 11, 12], |pid| match pid {
            10 => Some(1),
            11 | 12 => Some(10),
            _ => Some(0),
        });
        let mut read = Vec::new();
        // 10 is gone: its children moved to 1; 13 is new.
        tree.update(&[1, 11, 12, 13], |pid| {
            read.push(pid);
            Some(if pid == 13 { 12 } else { 1 })
        });
        assert_eq!(read, [11, 12, 13]);
        assert_eq!(descendants(&tree, 12), [13]);
        read.clear();
        tree.update(&[1, 11, 12, 13], |pid| {
            read.push(pid);
            None
        });
        assert!(read.is_empty(), "nothing changed: {read:?}");
    }

    #[test]
    fn a_loop_ends() {
        let mut tree = ProcessTree::default();
        tree.update(&[10, 11], |pid| Some(if pid == 10 { 11 } else { 10 }));
        assert_eq!(descendants(&tree, 10), [11]);
    }

    #[test]
    fn a_process_read_with_another_parent_moves() {
        let mut tree = ProcessTree::default();
        tree.update(&[1, 10, 11], |pid| Some(if pid == 11 { 10 } else { 0 }));
        tree.correct(11, Some(1));
        assert_eq!(descendants(&tree, 10), Vec::<i32>::new());
        assert_eq!(descendants(&tree, 1), [11]);
    }
}
