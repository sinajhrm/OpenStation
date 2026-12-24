//! A key store that remembers what a slow store answered, for this process.
//!
//! The Keychain and Secret Service stores start a program for every read,
//! and a window shows "key kept" for each provider on every frame. Wrapped
//! in [`Cached`], a name is read from the store once; after that it is
//! answered from memory, and [`SecretStore::peek`] says what is known
//! without ever waiting. Writes and deletes go to the store first and
//! update the memory only when the store succeeded. A failed read is not
//! remembered as an answer: the next `get` asks the store again.
//!
//! What is remembered is never printed, logged or shown ([`Cached`]'s
//! `Debug` gives counts only).

use super::SecretStore;
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// What is known about one name.
#[derive(Clone)]
enum Known {
    /// The store's answer.
    Answer(Option<String>),
    /// The last read failed.
    Failed,
}

/// The memory, and a count of the writes and deletes made through it.
#[derive(Default)]
struct State {
    known: HashMap<String, Known>,
    /// Bumped by every write and delete: a read that was asked before one
    /// and answered after it is not remembered (it may be the old value).
    writes: u64,
}

/// A store whose answers are remembered by name (see the module's text).
pub struct Cached<S> {
    inner: S,
    state: Mutex<State>,
}

impl<S> Cached<S> {
    /// `inner` with an empty memory.
    pub fn new(inner: S) -> Self {
        Self {
            inner,
            state: Mutex::default(),
        }
    }

    /// The store behind the memory.
    pub fn inner(&self) -> &S {
        &self.inner
    }

    /// Forget everything remembered: the next read of every name asks the
    /// store (after the user changed keys outside OpenStation).
    pub fn forget_all(&self) {
        let mut state = self.state();
        state.known.clear();
        state.writes += 1;
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // The map is only ever replaced entry by entry: a holder that
        // panicked left it whole.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// After a write or delete: remember `known` for `name` (or forget it).
    fn wrote(&self, name: &str, known: Option<Known>) {
        let mut state = self.state();
        state.writes += 1;
        match known {
            Some(k) => {
                state.known.insert(name.to_owned(), k);
            }
            None => {
                state.known.remove(name);
            }
        }
    }
}

impl<S> std::fmt::Debug for Cached<S> {
    /// How much is remembered, never what.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names = self.state().known.len();
        f.debug_struct("Cached").field("names", &names).finish()
    }
}

impl<S: SecretStore> SecretStore for Cached<S> {
    fn get(&self, name: &str) -> Result<Option<String>, String> {
        let asked_at = {
            let state = self.state();
            if let Some(Known::Answer(a)) = state.known.get(name) {
                return Ok(a.clone());
            }
            state.writes
        };
        // The store is asked without holding the memory, so `peek` never
        // waits for it.
        let answer = self.inner.get(name);
        let mut state = self.state();
        if state.writes == asked_at {
            let known = match &answer {
                Ok(a) => Known::Answer(a.clone()),
                Err(_) => Known::Failed,
            };
            state.known.insert(name.to_owned(), known);
        }
        answer
    }

    fn set(&self, name: &str, value: &str) -> Result<(), String> {
        match self.inner.set(name, value) {
            Ok(()) => {
                self.wrote(name, Some(Known::Answer(Some(value.to_owned()))));
                Ok(())
            }
            Err(e) => {
                // What the store holds now is not known: ask it next time.
                self.wrote(name, None);
                Err(e)
            }
        }
    }

    fn delete(&self, name: &str) -> Result<(), String> {
        match self.inner.delete(name) {
            Ok(()) => {
                self.wrote(name, Some(Known::Answer(None)));
                Ok(())
            }
            Err(e) => {
                self.wrote(name, None);
                Err(e)
            }
        }
    }

    fn peek(&self, name: &str) -> Option<Option<bool>> {
        match self.state().known.get(name)? {
            Known::Answer(a) => Some(Some(a.is_some())),
            Known::Failed => Some(None),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::secrets::MemoryStore;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    /// A store in memory that counts what it is asked and can be made to
    /// fail.
    #[derive(Default)]
    struct Counting {
        store: MemoryStore,
        gets: AtomicUsize,
        sets: AtomicUsize,
        deletes: AtomicUsize,
        broken: AtomicBool,
    }

    impl Counting {
        fn fail(&self) -> Result<(), String> {
            if self.broken.load(Ordering::SeqCst) {
                Err("the store is locked".to_owned())
            } else {
                Ok(())
            }
        }
    }

    impl SecretStore for Counting {
        fn get(&self, name: &str) -> Result<Option<String>, String> {
            self.gets.fetch_add(1, Ordering::SeqCst);
            self.fail()?;
            self.store.get(name)
        }
        fn set(&self, name: &str, value: &str) -> Result<(), String> {
            self.sets.fetch_add(1, Ordering::SeqCst);
            self.fail()?;
            self.store.set(name, value)
        }
        fn delete(&self, name: &str) -> Result<(), String> {
            self.deletes.fetch_add(1, Ordering::SeqCst);
            self.fail()?;
            self.store.delete(name)
        }
    }

    fn gets(c: &Cached<Counting>) -> usize {
        c.inner().gets.load(Ordering::SeqCst)
    }

    #[test]
    fn cached_store_asks_once() {
        let c = Cached::new(Counting::default());
        c.inner()
            .store
            .set("OpenStation/ai/a", "sk-kept-a")
            .unwrap();
        // Nothing known before the first read.
        assert_eq!(c.peek("OpenStation/ai/a"), None);
        assert_eq!(c.peek("OpenStation/ai/none"), None);
        // Ten reads, one question to the store; a missing key too.
        for _ in 0..10 {
            assert_eq!(
                c.get("OpenStation/ai/a").unwrap().as_deref(),
                Some("sk-kept-a")
            );
            assert_eq!(c.get("OpenStation/ai/none").unwrap(), None);
        }
        assert_eq!(gets(&c), 2);
        assert_eq!(c.peek("OpenStation/ai/a"), Some(Some(true)));
        assert_eq!(c.peek("OpenStation/ai/none"), Some(Some(false)));
        // A write goes to the store and then to the memory.
        c.set("OpenStation/ai/none", "sk-new").unwrap();
        assert_eq!(
            c.inner()
                .store
                .get("OpenStation/ai/none")
                .unwrap()
                .as_deref(),
            Some("sk-new")
        );
        assert_eq!(
            c.get("OpenStation/ai/none").unwrap().as_deref(),
            Some("sk-new")
        );
        assert_eq!(c.peek("OpenStation/ai/none"), Some(Some(true)));
        // A delete too.
        c.delete("OpenStation/ai/a").unwrap();
        assert_eq!(c.inner().store.get("OpenStation/ai/a").unwrap(), None);
        assert_eq!(c.get("OpenStation/ai/a").unwrap(), None);
        assert_eq!(c.peek("OpenStation/ai/a"), Some(Some(false)));
        assert_eq!(gets(&c), 2, "answered from memory after the writes");
        // An error is not remembered as an answer: peek says the read
        // failed, and the next read asks again.
        c.inner().broken.store(true, Ordering::SeqCst);
        assert!(c.get("OpenStation/ai/b").is_err());
        assert_eq!(c.peek("OpenStation/ai/b"), Some(None));
        assert!(c.get("OpenStation/ai/b").is_err());
        assert_eq!(gets(&c), 4);
        c.inner().broken.store(false, Ordering::SeqCst);
        c.inner().store.set("OpenStation/ai/b", "sk-b").unwrap();
        assert_eq!(c.get("OpenStation/ai/b").unwrap().as_deref(), Some("sk-b"));
        assert_eq!(c.peek("OpenStation/ai/b"), Some(Some(true)));
        assert_eq!(gets(&c), 5);
    }

    #[test]
    fn a_failed_write_leaves_nothing_remembered() {
        let c = Cached::new(Counting::default());
        c.inner().store.set("OpenStation/ai/a", "sk-old").unwrap();
        assert_eq!(
            c.get("OpenStation/ai/a").unwrap().as_deref(),
            Some("sk-old")
        );
        c.inner().broken.store(true, Ordering::SeqCst);
        assert_eq!(
            c.set("OpenStation/ai/a", "sk-new"),
            Err("the store is locked".to_owned())
        );
        // Not the new value, and not the old one either: ask the store.
        assert_eq!(c.peek("OpenStation/ai/a"), None);
        assert!(c.delete("OpenStation/ai/a").is_err());
        assert_eq!(c.peek("OpenStation/ai/a"), None);
        c.inner().broken.store(false, Ordering::SeqCst);
        assert_eq!(
            c.get("OpenStation/ai/a").unwrap().as_deref(),
            Some("sk-old")
        );
        assert_eq!(c.inner().sets.load(Ordering::SeqCst), 1);
        assert_eq!(c.inner().deletes.load(Ordering::SeqCst), 1);
        // Forgetting everything makes the next read ask again.
        c.forget_all();
        assert_eq!(c.peek("OpenStation/ai/a"), None);
        let before = gets(&c);
        assert_eq!(
            c.get("OpenStation/ai/a").unwrap().as_deref(),
            Some("sk-old")
        );
        assert_eq!(gets(&c), before + 1);
    }

    /// Waits until `flag` is set, for at most 5 s; whether it was.
    fn wait_for(flag: &AtomicBool) -> bool {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !flag.load(Ordering::SeqCst) {
            if std::time::Instant::now() > deadline {
                return false;
            }
            std::thread::yield_now();
        }
        true
    }

    /// A read asked before a write and answered after it is not
    /// remembered: the memory keeps the written value. Every wait is
    /// bounded, so a `Cached` that held its memory while asking the store
    /// fails this test instead of hanging it.
    #[test]
    fn a_read_overtaken_by_a_write_is_not_remembered() {
        /// A store whose `get` waits until told to answer (at most 5 s,
        /// then it fails), with the value it had when it was asked.
        struct Slow {
            store: MemoryStore,
            asked: AtomicBool,
            go: AtomicBool,
        }
        impl SecretStore for Slow {
            fn get(&self, name: &str) -> Result<Option<String>, String> {
                let then = self.store.get(name);
                self.asked.store(true, Ordering::SeqCst);
                if !wait_for(&self.go) {
                    return Err("never told to answer".to_owned());
                }
                then
            }
            fn set(&self, name: &str, value: &str) -> Result<(), String> {
                self.store.set(name, value)
            }
            fn delete(&self, name: &str) -> Result<(), String> {
                self.store.delete(name)
            }
        }
        let c = Cached::new(Slow {
            store: MemoryStore::default(),
            asked: AtomicBool::new(false),
            go: AtomicBool::new(false),
        });
        c.inner().store.set("OpenStation/ai/a", "sk-old").unwrap();
        std::thread::scope(|s| {
            let reader = s.spawn(|| c.get("OpenStation/ai/a"));
            assert!(wait_for(&c.inner().asked), "the store was never asked");
            // The memory is free while the store is asked. (Were it held,
            // this `peek` would wait until the store gave up after 5 s and
            // then see the failed read.)
            assert_eq!(c.peek("OpenStation/ai/a"), None);
            c.set("OpenStation/ai/a", "sk-new").unwrap();
            c.inner().go.store(true, Ordering::SeqCst);
            assert_eq!(reader.join().unwrap().unwrap().as_deref(), Some("sk-old"));
        });
        assert_eq!(
            c.get("OpenStation/ai/a").unwrap().as_deref(),
            Some("sk-new")
        );
    }

    #[test]
    fn what_is_remembered_is_never_shown() {
        let c = Cached::new(MemoryStore::default());
        c.set("OpenStation/ai/a", "sk-cached-never-shown").unwrap();
        let shown = format!("{c:?}");
        assert_eq!(shown, "Cached { names: 1 }");
    }
}
