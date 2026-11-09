//! Undo/redo of pick edits: snapshots of the pick list before each edit.

use qn_core::Pick;

/// Default number of undo steps kept.
pub const DEFAULT_UNDO_DEPTH: usize = 200;

/// Bounded undo/redo stacks of pick-list snapshots.
#[derive(Clone, Debug, PartialEq)]
pub struct UndoStack {
    undo: Vec<Vec<Pick>>,
    redo: Vec<Vec<Pick>>,
    depth: usize,
}

impl Default for UndoStack {
    fn default() -> Self {
        Self::new(DEFAULT_UNDO_DEPTH)
    }
}

impl UndoStack {
    /// Keeps at most `depth` undo steps.
    pub fn new(depth: usize) -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            depth: depth.max(1),
        }
    }

    /// Records the picks as they were before an edit; clears the redo stack.
    pub fn record(&mut self, before: Vec<Pick>) {
        self.undo.push(before);
        if self.undo.len() > self.depth {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Restores the previous snapshot into `picks`; returns whether there was one.
    pub fn undo(&mut self, picks: &mut Vec<Pick>) -> bool {
        match self.undo.pop() {
            Some(prev) => {
                self.redo.push(std::mem::replace(picks, prev));
                true
            }
            None => false,
        }
    }

    /// Re-applies an undone snapshot into `picks`; returns whether there was one.
    pub fn redo(&mut self, picks: &mut Vec<Pick>) -> bool {
        match self.redo.pop() {
            Some(next) => {
                self.undo.push(std::mem::replace(picks, next));
                true
            }
            None => false,
        }
    }

    /// Whether undo is possible.
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// Whether redo is possible.
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Forgets all history (e.g. when another event is loaded).
    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::{Nslc, Phase};

    fn pick(t: f64) -> Pick {
        Pick::manual(Nslc::new("TW", "HWA", "", "HHZ"), Phase::P, t)
    }

    #[test]
    fn undo_redo_cycle() {
        let mut u = UndoStack::default();
        let mut picks = vec![];
        assert!(!u.undo(&mut picks));
        u.record(picks.clone());
        picks.push(pick(1.0));
        u.record(picks.clone());
        picks.push(pick(2.0));
        assert!(u.can_undo() && !u.can_redo());
        assert!(u.undo(&mut picks));
        assert_eq!(picks.len(), 1);
        assert!(u.undo(&mut picks));
        assert!(picks.is_empty());
        assert!(!u.undo(&mut picks));
        assert!(u.redo(&mut picks));
        assert!(u.redo(&mut picks));
        assert_eq!(picks.len(), 2);
        assert!(!u.redo(&mut picks));
        // A new edit clears redo.
        u.undo(&mut picks);
        u.record(picks.clone());
        picks.push(pick(3.0));
        assert!(!u.can_redo());
        u.clear();
        assert!(!u.can_undo());
    }

    #[test]
    fn depth_is_bounded() {
        let mut u = UndoStack::new(3);
        let mut picks: Vec<Pick> = vec![];
        for i in 0..10 {
            u.record(picks.clone());
            picks.push(pick(i as f64));
        }
        let mut n = 0;
        while u.undo(&mut picks) {
            n += 1;
        }
        assert_eq!(n, 3);
        assert_eq!(picks.len(), 7);
    }
}
