//! A set of wakers.

use ::alloc::collections::btree_map::{BTreeMap, Entry};
use ::core::{cell::Cell, fmt::Debug, task::Waker};

use crate::with_cell_value;

/// Id of a waker.
pub struct WakerId {
    /// Inner value.
    inner: Cell<u64>,
}

impl WakerId {
    /// Create a new waker id.
    ///
    /// The id aquires it's value on first usage, once a waker id
    /// has been used with a [WakerSet] it should not
    /// be used with another set.
    pub const fn new() -> Self {
        Self {
            inner: Cell::new(0),
        }
    }

    /// The id has not yet been used with a [WakerSet].
    pub const fn is_unset(&self) -> bool {
        self.inner.get() == 0
    }

    /// Set the value of the id.
    fn set(&self, value: u64) {
        self.inner.set(value);
    }

    /// Get the value of the id.
    const fn get(&self) -> u64 {
        self.inner.get()
    }
}

impl Debug for WakerId {
    fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
        f.debug_tuple("WakerId")
            .field(&::core::fmt::from_fn(|f| {
                if self.inner.get() == 0 {
                    f.write_str("<unset>")
                } else {
                    Debug::fmt(&self.inner.get(), f)
                }
            }))
            .finish()
    }
}

impl Default for WakerId {
    fn default() -> Self {
        Self::new()
    }
}

/// A set of wakers.
///
/// Usefull for types which need to keep track of multiple wakers.
///
/// When dropped all [wake][Waker::wake] is called for every waker.
pub struct WakerSet {
    /// Counter used to grab new ids.
    counter: Cell<u64>,
    /// Available wakers.
    wakers: Cell<BTreeMap<u64, Waker>>,
}

impl WakerSet {
    /// Increment the waker counter and get the new value.
    fn incr(&self) -> u64 {
        self.counter.update(|i| i + 1);
        self.counter.get()
    }

    /// Create a new waker set.
    pub const fn new() -> Self {
        Self {
            counter: Cell::new(0),
            wakers: Cell::new(BTreeMap::new()),
        }
    }

    /// get the current value of the counter.
    ///
    /// Intended for debug purposes.
    pub const fn counter(&self) -> u64 {
        self.counter.get()
    }

    /// Returns the amount of wakers in the set.
    pub fn len(&self) -> usize {
        with_cell_value(&self.wakers, |wakers| wakers.len())
    }

    /// Returns true if no wakers are currently in the set.
    pub fn is_empty(&self) -> bool {
        with_cell_value(&self.wakers, |wakers| wakers.is_empty())
    }

    /// Remove a waker from the set.
    pub fn remove(&self, id: &WakerId) {
        if !id.is_unset() {
            with_cell_value(&self.wakers, |wakers| wakers.remove(&id.get()));
        }
    }

    /// Update the waker with the given id.
    pub fn update(&self, id: &WakerId, waker: &Waker) {
        if id.is_unset() {
            let new_id = self.incr();
            with_cell_value(&self.wakers, |wakers| wakers.insert(new_id, waker.clone()));
            id.set(new_id);
        } else {
            with_cell_value(&self.wakers, |wakers| match wakers.entry(id.get()) {
                Entry::Vacant(entry) => {
                    entry.insert(waker.clone());
                }
                Entry::Occupied(mut entry) => {
                    entry.get_mut().clone_from(waker);
                }
            })
        }
    }

    /// Wake all registred wakers.
    pub fn wake_all(&self) {
        self.wakers.take().into_values().for_each(Waker::wake);
    }
}

impl Debug for WakerSet {
    fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
        f.debug_struct("WakerSet")
            .field("counter", &self.counter)
            .field(
                "wakers",
                &::core::fmt::from_fn(|f| {
                    with_cell_value(&self.wakers, |wakers| {
                        f.debug_set().entries(wakers.keys()).finish()
                    })
                }),
            )
            .finish()
    }
}

impl Default for WakerSet {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for WakerSet {
    fn drop(&mut self) {
        self.wake_all();
    }
}
