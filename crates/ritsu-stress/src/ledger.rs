//! Values that record their own destruction.

use crate::harness::lock;
use std::sync::{Arc, Mutex};

/// Counts how often each token was dropped. Clones share the counts.
#[derive(Clone, Default)]
pub struct Ledger(Arc<Mutex<Vec<u32>>>);

impl Ledger {
    pub fn new() -> Self {
        Self::default()
    }
    /// Create a value with the next identifier.
    pub fn token(&self) -> Token {
        let mut drops = lock(&self.0);
        drops.push(0);
        Token {
            id: drops.len() - 1,
            ledger: self.clone(),
        }
    }
    pub fn created(&self) -> usize {
        lock(&self.0).len()
    }
    pub fn dropped(&self, id: usize) -> bool {
        lock(&self.0)[id] > 0
    }
    /// Identifiers that still exist.
    pub fn alive(&self) -> Vec<usize> {
        let drops = lock(&self.0);
        (0..drops.len()).filter(|&id| drops[id] == 0).collect()
    }
    /// Fail unless every token was dropped exactly once.
    #[track_caller]
    pub fn verify(&self) {
        let drops = lock(&self.0);
        for (id, &count) in drops.iter().enumerate() {
            assert_eq!(count, 1, "token {id} was dropped {count} times");
        }
    }
}

/// A unique value of a [`Ledger`].
pub struct Token {
    pub id: usize,
    ledger: Ledger,
}
impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "#{}", self.id)
    }
}
impl PartialEq for Token {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && Arc::ptr_eq(&self.ledger.0, &other.ledger.0)
    }
}
impl Drop for Token {
    fn drop(&mut self) {
        lock(&self.ledger.0)[self.id] += 1;
    }
}
