//! Lend a value to a future and get it back when the future ends or is dropped.

use std::{
    cell::RefCell,
    ops::{Deref, DerefMut},
    rc::Rc,
};

/// A place for a value that at most one operation uses at a time.
pub struct Slot<T>(Rc<RefCell<Option<T>>>);

impl<T> Clone for Slot<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl<T> Slot<T> {
    pub fn new(value: T) -> Self {
        Self(Rc::new(RefCell::new(Some(value))))
    }
    /// None while the value is lent.
    pub fn lend(&self) -> Option<Loan<T>> {
        let value = self.0.borrow_mut().take()?;
        Some(Loan(Some(value), self.clone()))
    }
    /// Remove the value for good. None while it is lent.
    pub fn take(&self) -> Option<T> {
        self.0.borrow_mut().take()
    }
    pub fn is_free(&self) -> bool {
        self.0.borrow().is_some()
    }
    /// Use the value unless it is lent.
    pub fn with<R>(&self, work: impl FnOnce(&mut T) -> R) -> Option<R> {
        self.0.borrow_mut().as_mut().map(work)
    }
}

pub struct Loan<T>(Option<T>, Slot<T>);
impl<T> Deref for Loan<T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.0.as_ref().unwrap()
    }
}
impl<T> DerefMut for Loan<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.0.as_mut().unwrap()
    }
}
impl<T> Drop for Loan<T> {
    fn drop(&mut self) {
        *self.1 .0.borrow_mut() = self.0.take();
    }
}
