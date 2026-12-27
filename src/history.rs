//! One history over the undo stacks of all tools. Every stack counts the steps
//! it files; this list remembers in which order, so Undo always takes back the
//! last thing that was done, whatever tool is open.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind { Height, Paint, Clutter, Objects, Masks, Places, Water, Sky }

pub const KINDS: [Kind; 8] = [Kind::Height, Kind::Paint, Kind::Clutter, Kind::Objects, Kind::Masks,
    Kind::Places, Kind::Water, Kind::Sky];
const LIMIT: usize = 128;

/// What a tool answered to "take your last step back".
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    Done,
    /// The tool has no such step any more (another tile was opened).
    Gone,
    /// It exists, but cannot be applied now.
    Blocked,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Entry {
    /// The tool steps that belong together, oldest first.
    pub kinds: Vec<Kind>,
    pub label: String,
}

#[derive(Default)]
pub struct History {
    seen: [u64; 8],
    done: Vec<Entry>,
    undone: Vec<Entry>,
    /// Goes up with every step, undo and redo.
    pub serial: u64,
}

impl History {
    /// File the steps the tools took since the last call. A counter that went
    /// down belongs to a tool that was reset.
    pub fn observe(&mut self, counts: [u64; 8], label: &dyn Fn(Kind) -> String) {
        for (i, kind) in KINDS.into_iter().enumerate() {
            for _ in self.seen[i]..counts[i] {
                self.done.push(Entry { kinds: vec![kind], label: label(kind) });
                self.undone.clear();
                self.serial += 1;
            }
            self.seen[i] = counts[i];
        }
        if self.done.len() > LIMIT {
            self.done.drain(..self.done.len() - LIMIT);
        }
    }

    /// File the steps taken since the last call as one: undone and redone
    /// together, whichever tools they belong to.
    pub fn observe_group(&mut self, counts: [u64; 8], label: &str) {
        let before = self.done.len();
        self.observe(counts, &|_| label.to_string());
        if self.done.len() <= before + 1 { return; }
        let kinds = self.done.split_off(before).into_iter().flat_map(|e| e.kinds).collect();
        self.done.push(Entry { kinds, label: label.to_string() });
    }

    /// Take back the newest step (or bring back the last one taken back).
    pub fn step(&mut self, redo: bool, apply: &mut dyn FnMut(Kind) -> Outcome) -> String {
        let (word, none) = if redo { ("Redo", "Nothing to redo") } else { ("Undo", "Nothing to undo") };
        loop {
            let (from, to) = if redo { (&mut self.undone, &mut self.done) } else { (&mut self.done, &mut self.undone) };
            let Some(mut entry) = from.pop() else { return none.into() };
            // Newest first; redo goes the other way round.
            let mut taken = Vec::new();
            let mut blocked = false;
            while let Some(kind) = entry.kinds.pop() {
                match apply(kind) {
                    Outcome::Done => taken.push(kind),
                    Outcome::Gone => {}
                    Outcome::Blocked => {
                        entry.kinds.push(kind);
                        blocked = true;
                        break;
                    }
                }
            }
            let label = entry.label.clone();
            let done = !taken.is_empty();
            if done {
                self.serial += 1;
                to.push(Entry { kinds: taken, label: label.clone() });
            }
            if blocked {
                from.push(entry);
                return format!("{word} of \"{label}\" needs its tile to be loaded");
            }
            if done {
                return format!("{word}: {label}");
            }
        }
    }

    pub fn done(&self) -> &[Entry] { &self.done }
    pub fn undone(&self) -> &[Entry] { &self.undone }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_come_back_in_the_order_they_were_made() {
        let mut history = History::default();
        let name = |k: Kind| format!("{k:?}");
        history.observe([1, 0, 0, 0, 0, 0, 0, 0], &name);
        history.observe([1, 1, 0, 0, 0, 0, 0, 0], &name);
        history.observe([1, 1, 0, 1, 0, 0, 0, 0], &name);
        let mut order = Vec::new();
        let mut apply = |k| { order.push(k); if k == Kind::Paint { Outcome::Gone } else { Outcome::Done } };
        assert_eq!(history.step(false, &mut apply), "Undo: Objects");
        assert_eq!(history.step(false, &mut apply), "Undo: Height");
        assert_eq!(history.step(false, &mut apply), "Nothing to undo");
        let serial = history.serial;
        assert_eq!(order, [Kind::Objects, Kind::Paint, Kind::Height]);
        assert_eq!(history.step(true, &mut |_| Outcome::Done), "Redo: Height");
        assert_eq!(history.serial, serial + 1);
        // Steps filed together come back together, newest first.
        let mut history = History::default();
        history.observe_group([1, 1, 0, 2, 0, 0, 0, 0], "Paste");
        assert_eq!(history.done().len(), 1);
        let mut order = Vec::new();
        assert_eq!(history.step(false, &mut |k| { order.push(k); Outcome::Done }), "Undo: Paste");
        assert_eq!(order, [Kind::Objects, Kind::Objects, Kind::Paint, Kind::Height]);
        order.clear();
        assert_eq!(history.step(true, &mut |k| { order.push(k); Outcome::Done }), "Redo: Paste");
        assert_eq!(order, [Kind::Height, Kind::Paint, Kind::Objects, Kind::Objects]);
        let mut history = History::default();
        history.observe([1, 0, 0, 0, 0, 0, 0, 0], &name);
        history.observe([1, 1, 0, 0, 0, 0, 0, 0], &name);
        history.step(false, &mut |_| Outcome::Done);
        // A new step ends the redo line.
        history.observe([2, 1, 0, 0, 0, 0, 0, 0], &name);
        assert!(history.undone().is_empty());
    }
}
