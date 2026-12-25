//! Poison-resilient std::sync lock helpers for the node host daemon.
//!
//! A single panicked request task must never poison a shared `Mutex`/`RwLock`
//! into a process-wide crash cascade. Recovering logs a structured `error!`
//! so the underlying fault stays observable while the host keeps serving.

use std::sync::{Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard};

pub(super) fn lock_recover<'a, T>(mutex: &'a Mutex<T>, label: &'static str) -> MutexGuard<'a, T> {
    mutex.lock().unwrap_or_else(|poisoned| {
        tracing::error!(lock = label, "host mutex poisoned; recovering inner state");
        poisoned.into_inner()
    })
}

pub(super) fn read_recover<'a, T>(
    lock: &'a RwLock<T>,
    label: &'static str,
) -> RwLockReadGuard<'a, T> {
    lock.read().unwrap_or_else(|poisoned| {
        tracing::error!(
            lock = label,
            "host rwlock read poisoned; recovering inner state"
        );
        poisoned.into_inner()
    })
}

pub(super) fn write_recover<'a, T>(
    lock: &'a RwLock<T>,
    label: &'static str,
) -> RwLockWriteGuard<'a, T> {
    lock.write().unwrap_or_else(|poisoned| {
        tracing::error!(
            lock = label,
            "host rwlock write poisoned; recovering inner state"
        );
        poisoned.into_inner()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn lock_recover_survives_poisoned_mutex() {
        let m = Arc::new(Mutex::new(41u32));
        let m2 = Arc::clone(&m);
        let _ = std::thread::spawn(move || {
            let mut g = m2.lock().unwrap();
            *g = 42;
            panic!("simulated task panic while holding mutex");
        })
        .join();
        assert!(m.is_poisoned());
        let g = lock_recover(&m, "test.mutex");
        assert_eq!(*g, 42);
    }

    #[test]
    fn rwlock_recover_survives_poisoned_writer() {
        let rw = Arc::new(RwLock::new(String::from("ok")));
        let rw2 = Arc::clone(&rw);
        let _ = std::thread::spawn(move || {
            let mut g = rw2.write().unwrap();
            g.push_str("-mutated");
            panic!("simulated task panic while holding rwlock");
        })
        .join();
        assert!(rw.is_poisoned());
        assert_eq!(&*read_recover(&rw, "test.rw.read"), "ok-mutated");
        write_recover(&rw, "test.rw.write").push_str("-recovered");
        assert_eq!(&*read_recover(&rw, "test.rw.read"), "ok-mutated-recovered");
    }
}
