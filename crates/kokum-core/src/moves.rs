//! Moving tracks to another place in a list, which may be a playlist or the queue.

/// The track in row `from` goes to row `to`. The row is there to notice when the list has changed
/// meanwhile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Move {
    pub track: i64,
    pub from: usize,
    pub to: usize,
}

/// Brings these rows together in front of the row `gap`, in the order that they have. Each move counts
/// on those before it. `rows` are places and tracks, from the top down.
pub fn moves(rows: &[(usize, i64)], gap: usize) -> Vec<Move> {
    let above = rows.iter().take_while(|(row, _)| *row < gap).count();
    let step = |(i, &(row, track)): (usize, &(usize, i64))| {
        if i < above {
            // Those taken out before it have moved it up.
            Move { track, from: row - i, to: gap - 1 }
        } else {
            Move { track, from: row, to: gap + i - above }
        }
    };
    rows.iter().enumerate().map(step).filter(|m| m.from != m.to).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The list 0, 1, 2, … after these rows went to the gap.
    fn moved(length: i64, rows: &[usize], gap: usize) -> Vec<i64> {
        let mut list: Vec<i64> = (0..length).collect();
        let rows: Vec<_> = rows.iter().map(|&row| (row, list[row])).collect();
        for step in moves(&rows, gap) {
            assert_eq!(list.remove(step.from), step.track);
            list.insert(step.to, step.track);
        }
        list
    }

    #[test]
    fn one_row() {
        assert_eq!(moved(5, &[1], 4), [0, 2, 3, 1, 4]);
        assert_eq!(moved(5, &[3], 0), [3, 0, 1, 2, 4]);
        assert_eq!(moved(5, &[0], 5), [1, 2, 3, 4, 0]);
        // Before and after itself are the same place.
        assert!(moves(&[(2, 7)], 2).is_empty() && moves(&[(2, 7)], 3).is_empty());
    }

    #[test]
    fn several_rows_come_together() {
        assert_eq!(moved(7, &[0, 2, 5], 4), [1, 3, 0, 2, 5, 4, 6]);
        assert_eq!(moved(7, &[4, 6], 0), [4, 6, 0, 1, 2, 3, 5]);
        assert_eq!(moved(7, &[0, 1], 7), [2, 3, 4, 5, 6, 0, 1]);
        // Dropped on one of them.
        assert_eq!(moved(7, &[1, 3, 5], 3), [0, 2, 1, 3, 5, 4, 6]);
        assert_eq!(moved(7, &[1, 2, 3], 2), [0, 1, 2, 3, 4, 5, 6]);
        assert_eq!(moved(3, &[0, 1, 2], 1), [0, 1, 2]);
    }
}
