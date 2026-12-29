//! What a program asked for and did not get yet. Does not depend on Windows.

use std::collections::VecDeque;

/// Far more than any program has outstanding.
const MOST: usize = 32;

pub struct Queue<T> {
    items: VecDeque<T>,
    /// Nothing comes out for now.
    pub is_held: bool,
}

impl<T> Queue<T> {
    pub fn held() -> Self {
        Self {
            items: VecDeque::with_capacity(MOST),
            is_held: true,
        }
    }

    /// Gives the item back if there are too many.
    pub fn push(&mut self, item: T) -> Result<(), T> {
        if self.items.len() >= MOST {
            return Err(item);
        }
        self.items.push_back(item);
        Ok(())
    }

    pub fn is_ready(&self) -> bool {
        !self.is_held && !self.items.is_empty()
    }

    pub fn pop(&mut self) -> Option<T> {
        if self.is_held {
            return None;
        }
        self.items.pop_front()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_in_first_out_unless_held() {
        let mut queue = Queue::held();
        queue.push(1).unwrap();
        queue.push(2).unwrap();
        assert!(!queue.is_ready());
        assert_eq!(queue.pop(), None);
        queue.is_held = false;
        assert!(queue.is_ready());
        assert_eq!(
            [queue.pop(), queue.pop(), queue.pop()],
            [Some(1), Some(2), None]
        );
        assert!(!queue.is_ready());
    }

    #[test]
    fn has_a_limit() {
        let mut queue = Queue::held();
        for i in 0..MOST {
            queue.push(i).unwrap();
        }
        assert_eq!(queue.push(99), Err(99));
        queue.is_held = false;
        assert_eq!(queue.pop(), Some(0));
        queue.push(99).unwrap();
    }
}
