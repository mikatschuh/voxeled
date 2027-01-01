use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use crossbeam::queue::ArrayQueue;
use rtrb::{PopError, PushError};

pub fn new<T>(capacity: usize) -> (Sender<T>, Receiver<T>) {
    assert!(capacity > 0, "capacity must be > 0");

    let inner = Arc::new(Inner::new(capacity));

    (
        Sender {
            inner: inner.clone(),
        },
        Receiver { inner },
    )
}

#[derive(Debug, Clone)]
pub struct Sender<T> {
    inner: Arc<Inner<T>>,
}

#[derive(Debug)]
pub struct Receiver<T> {
    inner: Arc<Inner<T>>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum TrySendError<T> {
    Full(T),
}

#[derive(Debug, PartialEq, Eq)]
pub enum TryRecvError {
    Empty,
}

#[derive(Debug)]
struct Inner<T> {
    queue: ArrayQueue<T>,
    closed: AtomicBool,
}

impl<T> Inner<T> {
    fn new(capacity: usize) -> Self {
        Self {
            queue: ArrayQueue::new(capacity),
            closed: AtomicBool::new(false),
        }
    }
}

impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        self.inner.closed.store(true, Ordering::Relaxed);
    }
}

impl<T> Sender<T> {
    /// Only workers wait for capacity. The tick and frame thread never block on a queue.
    pub(crate) fn push_wait(&self, mut value: T) {
        while let Err(pending) = self.inner.queue.push(value) {
            if self.inner.closed.load(Ordering::Relaxed) {
                return;
            }
            value = pending;
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// Replace the oldest pending value when publishing a newer snapshot.
    pub fn push_latest(&self, value: T) {
        self.inner.queue.force_push(value);
    }

    pub fn push(&self, value: T) -> Result<(), PushError<T>> {
        match self.inner.queue.push(value) {
            Ok(()) => Ok(()),
            Err(value) => Err(PushError::Full(value)),
        }
    }
}

impl<T> Receiver<T> {
    pub fn pop(&self) -> Result<T, PopError> {
        self.inner.queue.pop().ok_or(PopError::Empty)
    }

    pub fn drain(&self) -> Vec<T> {
        let mut values = Vec::new();
        while let Ok(value) = self.pop() {
            values.push(value);
        }
        values
    }
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::{PopError::Empty, PushError::Full, new as channel};

    #[test]
    fn producers_share_capacity_and_only_push_latest_evicts_the_oldest() {
        let (tx, rx) = channel(2);
        let other = tx.clone();
        tx.push(1).unwrap();
        other.push(2).unwrap();
        assert_eq!(tx.push(3), Err(Full(3)));
        assert_eq!(rx.pop(), Ok(1));
        tx.push(3).unwrap();
        other.push_latest(4);
        assert_eq!(rx.drain(), [3, 4]);
        assert_eq!(rx.pop(), Err(Empty));
    }

    #[test]
    fn threaded_multi_producer_receives_everything_in_producer_order() {
        const PRODUCERS: usize = 4;
        const MESSAGES: usize = 20_000;
        let (tx, rx) = channel(1024);
        let mut handles = Vec::new();
        for id in 0..PRODUCERS {
            let tx = tx.clone();
            handles.push(thread::spawn(move || {
                for seq in 0..MESSAGES {
                    tx.push_wait((id, seq));
                }
            }));
        }

        let mut next = [0; PRODUCERS];
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let finished = handles.iter().all(thread::JoinHandle::is_finished);
            for (id, seq) in rx.drain() {
                assert_eq!(seq, next[id], "producer {id}");
                next[id] += 1;
            }
            if finished {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "stalled at {next:?}");
            thread::yield_now();
        }
        for handle in handles {
            handle.join().unwrap();
        }
        assert_eq!(next, [MESSAGES; PRODUCERS]);
    }
}
