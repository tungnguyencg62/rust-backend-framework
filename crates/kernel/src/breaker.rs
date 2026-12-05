//! Circuit breaker state machine, independent of Redis so it can be tested
//! with a fake clock. [`crate::redis::RedisGuard`] uses it.
//!
//! ```text
//!   Closed ──N consecutive failures──▶ Open ──cooldown elapsed──▶ HalfOpen
//!     ▲                                  ▲                           │
//!     └──────── probe succeeds ──────────┼───────────────────────────┤
//!                                        └────── probe fails ────────┘
//! ```
//!
//! - **Closed**: every call goes through. A success resets the failure count.
//! - **Open**: calls are rejected at once, without waiting for a timeout.
//! - **HalfOpen**: exactly one call (the probe) goes through; the others are
//!   still rejected until the probe finishes.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

/// How a call was let through, needed to record its outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admission {
    /// Breaker closed: normal call.
    Closed,
    /// Breaker half-open: this call tests whether the dependency is back.
    Probe,
    /// Breaker open: do not call the dependency.
    Rejected,
}

/// State change worth logging.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transition {
    Opened,
    Reopened,
    Closed,
}

#[derive(Debug)]
pub struct Breaker {
    threshold: u32,
    cooldown_ms: u64,
    failures: AtomicU32,
    /// 0 when closed, otherwise the time (in the caller's clock, > 0) at which
    /// a probe may be attempted.
    open_until: AtomicU64,
    probing: AtomicBool,
}

impl Breaker {
    /// `threshold` consecutive failures open the breaker for `cooldown_ms`.
    pub fn new(threshold: u32, cooldown_ms: u64) -> Self {
        Self {
            threshold: threshold.max(1),
            cooldown_ms: cooldown_ms.max(1),
            failures: AtomicU32::new(0),
            open_until: AtomicU64::new(0),
            probing: AtomicBool::new(false),
        }
    }

    /// `now_ms` must be greater than 0 and never go backwards.
    pub fn admit(&self, now_ms: u64) -> Admission {
        let until = self.open_until.load(Ordering::Acquire);
        if until == 0 {
            return Admission::Closed;
        }
        if now_ms < until {
            return Admission::Rejected;
        }
        match self
            .probing
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) => Admission::Probe,
            Err(_) => Admission::Rejected,
        }
    }

    pub fn on_success(&self, admission: Admission) -> Option<Transition> {
        self.failures.store(0, Ordering::Release);
        let was_open = self.open_until.swap(0, Ordering::AcqRel) != 0;
        if admission == Admission::Probe {
            self.probing.store(false, Ordering::Release);
        }
        was_open.then_some(Transition::Closed)
    }

    pub fn on_failure(&self, admission: Admission, now_ms: u64) -> Option<Transition> {
        let reopen_at = now_ms + self.cooldown_ms;
        match admission {
            Admission::Probe => {
                self.open_until.store(reopen_at, Ordering::Release);
                self.probing.store(false, Ordering::Release);
                Some(Transition::Reopened)
            }
            Admission::Closed => {
                let failures = self.failures.fetch_add(1, Ordering::AcqRel) + 1;
                let opened = failures >= self.threshold
                    && self
                        .open_until
                        .compare_exchange(0, reopen_at, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok();
                opened.then_some(Transition::Opened)
            }
            Admission::Rejected => None,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open_until.load(Ordering::Acquire) != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_after_consecutive_failures_only() {
        let b = Breaker::new(3, 1000);
        assert_eq!(b.on_failure(Admission::Closed, 10), None);
        assert_eq!(b.on_failure(Admission::Closed, 11), None);
        b.on_success(Admission::Closed); // resets the count
        assert_eq!(b.on_failure(Admission::Closed, 12), None);
        assert_eq!(b.on_failure(Admission::Closed, 13), None);
        assert_eq!(
            b.on_failure(Admission::Closed, 14),
            Some(Transition::Opened)
        );
        assert!(b.is_open());
        // a late failure of a call admitted before opening changes nothing
        assert_eq!(b.on_failure(Admission::Closed, 15), None);
    }

    #[test]
    fn rejects_while_open_then_allows_one_probe() {
        let b = Breaker::new(1, 1000);
        b.on_failure(Admission::Closed, 100);
        assert_eq!(b.admit(500), Admission::Rejected);
        assert_eq!(b.admit(1100), Admission::Probe);
        assert_eq!(
            b.admit(1101),
            Admission::Rejected,
            "only one probe at a time"
        );
    }

    #[test]
    fn probe_success_closes_probe_failure_reopens() {
        let b = Breaker::new(1, 1000);
        b.on_failure(Admission::Closed, 100);

        let probe = b.admit(1100);
        assert_eq!(b.on_failure(probe, 1100), Some(Transition::Reopened));
        assert_eq!(b.admit(1500), Admission::Rejected);

        let probe = b.admit(2100);
        assert_eq!(probe, Admission::Probe);
        assert_eq!(b.on_success(probe), Some(Transition::Closed));
        assert_eq!(b.admit(2101), Admission::Closed);
        assert!(!b.is_open());
    }
}
