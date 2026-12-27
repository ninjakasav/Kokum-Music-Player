//! Tells the answer to the latest question from late answers to earlier ones.

use std::cell::Cell;

/// Counts questions of one kind.
#[derive(Default)]
pub struct Latest(Cell<u64>);

/// Goes along with a question, and comes back with its answer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ticket(u64);

impl Latest {
    /// For a new question; the answers to all earlier ones are late from now on.
    pub fn next(&self) -> Ticket {
        self.0.set(self.0.get() + 1);
        Ticket(self.0.get())
    }

    pub fn is(&self, ticket: Ticket) -> bool {
        self.0.get() == ticket.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_last_question_counts() {
        let latest = Latest::default();
        let first = latest.next();
        assert!(latest.is(first));
        let second = latest.next();
        assert!(latest.is(second) && !latest.is(first));
    }
}
