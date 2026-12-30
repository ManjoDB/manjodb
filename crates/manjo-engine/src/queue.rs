//! Who writes next: whoever has waited longest (RFC-0004 §2). The lock of the
//! store underneath promises no order, and waits for ever.

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

#[derive(Debug, Default)]
pub(crate) struct Queue {
    line: Mutex<Line>,
    moved: Condvar,
}

#[derive(Debug, Default)]
struct Line {
    /// Whether somebody writes.
    busy: bool,
    waiting: VecDeque<u64>,
    next: u64,
}

/// The right to write. Dropping it lets the next one in, after a panic too.
#[derive(Debug)]
pub(crate) struct Turn<'q>(&'q Queue);

impl Queue {
    fn line(&self) -> MutexGuard<'_, Line> {
        self.line.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits for a turn, and gives up after this long.
    pub fn wait(&self, patience: Duration) -> Option<Turn<'_>> {
        let until = Instant::now() + patience;
        let mut line = self.line();
        let ticket = line.next;
        line.next += 1;
        line.waiting.push_back(ticket);
        loop {
            if !line.busy && line.waiting.front() == Some(&ticket) {
                line.waiting.pop_front();
                line.busy = true;
                return Some(Turn(self));
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                line.waiting.retain(|waiting| *waiting != ticket);
                // Whoever stood behind may be the first now.
                self.moved.notify_all();
                return None;
            }
            let woken = self.moved.wait_timeout(line, left);
            line = woken.unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    /// How many wait.
    #[cfg(test)]
    pub fn length(&self) -> usize {
        self.line().waiting.len()
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.0.line().busy = false;
        self.0.moved.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(60);

    #[test]
    fn everyone_is_served_in_the_order_of_asking() {
        let queue = Queue::default();
        let served = Mutex::new(Vec::new());
        let first = queue.wait(LONG).unwrap();
        std::thread::scope(|scope| {
            for n in 0..16 {
                scope.spawn({
                    let (queue, served) = (&queue, &served);
                    move || {
                        let _turn = queue.wait(LONG).unwrap();
                        served.lock().unwrap().push(n);
                    }
                });
                // The next one asks only when this one stands in line.
                while queue.length() <= n {
                    std::thread::yield_now();
                }
            }
            drop(first);
        });
        assert_eq!(*served.lock().unwrap(), Vec::from_iter(0..16));
    }

    #[test]
    fn whoever_gives_up_holds_nobody_up() {
        let queue = Queue::default();
        let first = queue.wait(LONG).unwrap();
        std::thread::scope(|scope| {
            let impatient = scope.spawn(|| queue.wait(Duration::from_millis(50)).is_none());
            while queue.length() < 1 {
                std::thread::yield_now();
            }
            let patient = scope.spawn(|| queue.wait(LONG).is_some());
            assert!(impatient.join().unwrap());
            drop(first);
            assert!(patient.join().unwrap());
        });
        assert_eq!(queue.length(), 0);
        assert!(queue.wait(Duration::ZERO).is_some(), "nobody writes now");
    }

    #[test]
    fn a_panic_gives_the_turn_back() {
        let queue = Queue::default();
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _turn = queue.wait(LONG);
            panic!("a writer");
        }));
        assert!(panicked.is_err());
        assert!(queue.wait(Duration::ZERO).is_some());
    }
}
