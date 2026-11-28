//! Client-scoped throttle in one process's memory.
//!
//! This is the **production** adapter, not a test double: friendarazzi.app runs as one process
//! against one SQLite file, so a shared store would add a network hop and a second state to
//! keep consistent for no gain. A multi-process deployment would need a different adapter,
//! and that would be a deliberate change, not a default.
//!
//! Expired windows reset on read, so nothing here needs a background sweeper. The downside
//! is honest and worth stating: a restart forgives every spent budget, and memory grows with
//! the number of distinct clients. Both are acceptable at this size and neither weakens the
//! threshold behaviour AC-15 and AC-16 assert.

use std::collections::HashMap;
use std::sync::Mutex;

use chrono::{DateTime, Utc};

use crate::{
    ResultReport,
    ports::{Throttle, ThrottleAction, ThrottleError, ThrottleKey},
};

/// One caller's budget for one action.
struct Window {
    start: DateTime<Utc>,
    count: u32,
}

pub struct InMemoryThrottle {
    windows: Mutex<HashMap<(ThrottleKey, &'static str), Window>>,
}

impl InMemoryThrottle {
    pub fn new() -> Self {
        Self {
            windows: Mutex::new(HashMap::new()),
        }
    }
}

impl Default for InMemoryThrottle {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Throttle for InMemoryThrottle {
    async fn check(
        &self,
        key: &ThrottleKey,
        action: ThrottleAction,
        now: DateTime<Utc>,
    ) -> ResultReport<(), ThrottleError> {
        let mut windows = self
            .windows
            .lock()
            .expect("the throttle mutex is not poisoned");
        let entry = windows
            .entry((*key, action.as_str()))
            .or_insert_with(|| Window {
                start: now,
                count: 0,
            });
        if now - entry.start >= action.window() {
            entry.start = now;
            entry.count = 0;
        }
        if entry.count >= action.threshold() {
            return Err(error_stack::Report::new(ThrottleError::TooManyAttempts));
        }
        Ok(())
    }

    async fn increment(
        &self,
        key: &ThrottleKey,
        action: ThrottleAction,
        now: DateTime<Utc>,
    ) -> ResultReport<(), ThrottleError> {
        let mut windows = self
            .windows
            .lock()
            .expect("the throttle mutex is not poisoned");
        let entry = windows
            .entry((*key, action.as_str()))
            .or_insert_with(|| Window {
                start: now,
                count: 0,
            });
        if now - entry.start >= action.window() {
            entry.start = now;
            entry.count = 0;
        }
        entry.count = entry.count.saturating_add(1);
        Ok(())
    }

    async fn check_and_increment(
        &self,
        key: &ThrottleKey,
        action: ThrottleAction,
        now: DateTime<Utc>,
    ) -> ResultReport<(), ThrottleError> {
        let mut windows = self
            .windows
            .lock()
            .expect("the throttle mutex is not poisoned");
        let entry = windows
            .entry((*key, action.as_str()))
            .or_insert_with(|| Window {
                start: now,
                count: 0,
            });
        if now - entry.start >= action.window() {
            entry.start = now;
            entry.count = 0;
        }
        if entry.count >= action.threshold() {
            return Err(error_stack::Report::new(ThrottleError::TooManyAttempts));
        }
        entry.count += 1;
        Ok(())
    }

    async fn reset(
        &self,
        key: &ThrottleKey,
        action: ThrottleAction,
    ) -> ResultReport<(), ThrottleError> {
        self.windows
            .lock()
            .expect("the throttle mutex is not poisoned")
            .remove(&(*key, action.as_str()));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr};

    use super::*;

    fn client(last_octet: u8) -> ThrottleKey {
        ThrottleKey::ip(IpAddr::V4(Ipv4Addr::new(203, 0, 113, last_octet)))
    }

    fn now() -> DateTime<Utc> {
        DateTime::from_timestamp(1_700_000_000, 0).expect("fixed instant")
    }

    #[test_log::test(pollster::test)]
    async fn fehlversuche_erschöpfen_das_budget_und_blockieren_weitere_anfragen() {
        let throttle = InMemoryThrottle::new();
        let client = client(1);
        let action = ThrottleAction::Erneuerung;

        for _ in 0..action.threshold() {
            throttle.increment(&client, action, now()).await.unwrap();
        }
        assert!(throttle.check(&client, action, now()).await.is_err());

        let later = now() + action.window();
        assert!(throttle.check(&client, action, later).await.is_ok());
    }

    #[test_log::test(pollster::test)]
    async fn gültige_anfragen_verbrauchen_das_budget_nicht() {
        let throttle = InMemoryThrottle::new();
        let client = client(1);
        let action = ThrottleAction::Erneuerung;

        for _ in 0..20 {
            throttle.check(&client, action, now()).await.unwrap();
        }
        assert!(throttle.check(&client, action, now()).await.is_ok());
    }

    #[test_log::test(pollster::test)]
    async fn das_budget_wird_genau_einmal_ausgeschöpft() {
        let throttle = InMemoryThrottle::new();
        let client = client(1);
        let action = ThrottleAction::Registrierung;

        for _ in 0..action.threshold() {
            throttle.increment(&client, action, now()).await.unwrap();
        }
        assert!(throttle.check(&client, action, now()).await.is_err());
    }

    #[test_log::test(pollster::test)]
    async fn nach_dem_fenster_ist_das_budget_wieder_frei() {
        let throttle = InMemoryThrottle::new();
        let client = client(1);
        let action = ThrottleAction::Registrierung;

        for _ in 0..action.threshold() {
            throttle.increment(&client, action, now()).await.unwrap();
        }
        assert!(throttle.check(&client, action, now()).await.is_err());

        let later = now() + action.window();
        assert!(throttle.check(&client, action, later).await.is_ok());
    }

    #[test_log::test(pollster::test)]
    async fn aktionen_und_clients_haben_getrennte_budgets() {
        let throttle = InMemoryThrottle::new();
        let a = client(1);
        let b = client(2);

        for _ in 0..ThrottleAction::Registrierung.threshold() {
            throttle
                .increment(&a, ThrottleAction::Registrierung, now())
                .await
                .unwrap();
        }
        assert!(
            throttle
                .check(&a, ThrottleAction::Registrierung, now())
                .await
                .is_err()
        );

        // Another client, and another action of the same client, are unaffected.
        assert!(
            throttle
                .check(&b, ThrottleAction::Registrierung, now())
                .await
                .is_ok()
        );
        assert!(
            throttle
                .check(&a, ThrottleAction::Anmeldung, now())
                .await
                .is_ok()
        );
    }

    #[test_log::test(pollster::test)]
    async fn zurücksetzen_gibt_das_budget_frei() {
        let throttle = InMemoryThrottle::new();
        let client = client(1);
        let action = ThrottleAction::Anmeldung;

        for _ in 0..action.threshold() {
            throttle.increment(&client, action, now()).await.unwrap();
        }
        assert!(throttle.check(&client, action, now()).await.is_err());

        throttle.reset(&client, action).await.unwrap();
        assert!(throttle.check(&client, action, now()).await.is_ok());
    }
}
