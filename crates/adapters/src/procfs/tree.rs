//! Who is whose child (D-77).

use std::collections::{BTreeSet, HashMap, HashSet};

/// The parent of every process, as last read. A process keeps its parent
/// until that one ends, and then one of its ancestors takes it over.
#[derive(Debug, Default)]
pub(super) struct Tree {
    parents: HashMap<i32, i32>,
    /// The same as `(parent, child)`.
    children: BTreeSet<(i32, i32)>,
}

impl Tree {
    /// Forgets the processes that are not `running`, and those whose parent
    /// is not: they have another one now.
    pub(super) fn keep(&mut self, running: &[i32]) {
        let running: HashSet<i32> = running.iter().copied().collect();
        let is_running = |pid: i32| pid == 0 || running.contains(&pid);
        self.parents
            .retain(|pid, parent| is_running(*pid) && is_running(*parent));
        let parents = &self.parents;
        self.children
            .retain(|(_, child)| parents.contains_key(child));
    }

    pub(super) fn knows(&self, pid: i32) -> bool {
        self.parents.contains_key(&pid)
    }

    /// Puts `pid` below `parent`, or nowhere once it ended. Whether that is
    /// news.
    pub(super) fn place(&mut self, pid: i32, parent: Option<i32>) -> bool {
        let before = match parent {
            Some(parent) => self.parents.insert(pid, parent),
            None => self.parents.remove(&pid),
        };
        if before == parent {
            return false;
        }
        if let Some(before) = before {
            self.children.remove(&(before, pid));
        }
        self.children.extend(parent.map(|parent| (parent, pid)));
        true
    }

    /// `pid` and then its descendants, nearest first.
    pub(super) fn family(&self, pid: i32) -> Vec<i32> {
        let mut family = vec![pid];
        let mut nth = 0;
        while let Some(parent) = family.get(nth).copied() {
            let children = self.children.range((parent, i32::MIN)..=(parent, i32::MAX));
            // Each has one parent, so only `pid` itself could come again,
            // where a number was given to another process meanwhile.
            family.extend(
                children
                    .map(|(_, child)| *child)
                    .filter(|child| *child != pid),
            );
            nth += 1;
        }
        family
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(links: &[(i32, i32)]) -> Tree {
        let mut tree = Tree::default();
        for (pid, parent) in links {
            assert!(tree.place(*pid, Some(*parent)));
        }
        tree
    }

    #[test]
    fn a_family_is_everything_below() {
        let mut tree = tree(&[(1, 0), (10, 1), (20, 1), (11, 10), (12, 11)]);
        assert_eq!(tree.family(10), [10, 11, 12]);
        assert_eq!(tree.family(12), [12]);
        assert_eq!(tree.family(99), [99]);
        assert!(!tree.place(12, Some(11)), "it is there already");
        assert!(tree.place(12, Some(20)));
        assert_eq!(tree.family(10), [10, 11]);
        assert_eq!(tree.family(20), [20, 12]);
        assert!(tree.place(11, None));
        assert!(!tree.place(11, None));
        assert_eq!(tree.family(10), [10]);
    }

    #[test]
    fn an_orphan_is_unknown_again() {
        let mut tree = tree(&[(1, 0), (10, 1), (11, 10), (12, 11)]);
        tree.keep(&[1, 11, 12]);
        assert!(tree.knows(1) && tree.knows(12));
        assert!(!tree.knows(10), "it ended");
        assert!(!tree.knows(11), "its parent ended");
        assert_eq!(tree.family(1), [1]);
    }

    #[test]
    fn a_loop_ends() {
        let tree = tree(&[(10, 11), (11, 10), (12, 11)]);
        assert_eq!(tree.family(10), [10, 11, 12]);
    }
}
