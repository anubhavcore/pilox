//! Who may pair a phone (ARCHITECTURE §9.4). The right PIN alone is not enough: pairing is open
//! only for a while after the owner asked for it, and then the owner says yes to that phone on
//! the island's card. The phone's connection thread waits on `PairAsk`; T0 answers it.

use std::sync::atomic::{AtomicU8, Ordering};

use crate::platform::Event;

/// Pairing stays open this long after the remote was turned on, its code was shown or a new code
/// was made. Outside of it no PIN is looked at, so nobody can go through them all.
pub const OPEN_MS: u64 = 5 * 60 * 1000;
/// How long a phone waits for the owner's answer; under the 60 s a phone's browser waits.
pub const WAIT_MS: u32 = 45_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairAnswer {
    Allow = 1,
    /// Not the owner's phone: somebody else knows the PIN, so it is replaced.
    Deny = 2,
    /// The card was closed or could not show: the phone may ask again.
    Later = 3,
}

/// A phone with the right PIN, waiting for the owner.
pub struct PairAsk {
    /// What the card calls it.
    pub phone: &'static str,
    answer: AtomicU8,
    done: Event,
}

impl std::fmt::Debug for PairAsk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PairAsk({}, {:?})", self.phone, self.answered())
    }
}

impl PairAsk {
    /// None when Windows has no event left to give.
    pub fn new(phone: &'static str) -> Option<Self> {
        Some(Self {
            phone,
            answer: AtomicU8::new(0),
            done: Event::new(true).ok()?,
        })
    }

    /// T0: the owner's answer. The first one counts.
    pub fn answer(&self, a: PairAnswer) {
        let _ = self
            .answer
            .compare_exchange(0, a as u8, Ordering::SeqCst, Ordering::SeqCst);
        self.done.set();
    }

    pub fn answered(&self) -> Option<PairAnswer> {
        match self.answer.load(Ordering::SeqCst) {
            1 => Some(PairAnswer::Allow),
            2 => Some(PairAnswer::Deny),
            3 => Some(PairAnswer::Later),
            _ => None,
        }
    }

    /// The connection thread waits on this beside the server's stop event.
    pub fn done(&self) -> &Event {
        &self.done
    }
}

/// What the card calls a phone, from its browser's User-Agent. Only these fixed names: the
/// header is the stranger's own text and must not reach the card. Pure.
pub fn phone_name(user_agent: Option<&str>) -> &'static str {
    let ua = user_agent.unwrap_or("");
    ["iPhone", "iPad", "Android"]
        .into_iter()
        .find(|n| ua.contains(n))
        .unwrap_or("A device")
}

/// Whether a request that names `host` in its Host header is meant for the server at `own`
/// ("address:port"). A website that points its own name at this PC makes the browser send that
/// name. Without the header it is no browser. Pure.
pub fn host_ok(host: Option<&str>, own: &str) -> bool {
    // A browser leaves port 80 out.
    host.is_none_or(|h| h == own || own.strip_suffix(":80") == Some(h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_answer_counts() {
        let a = PairAsk::new("iPhone").unwrap();
        assert_eq!(a.answered(), None);
        a.answer(PairAnswer::Deny);
        a.answer(PairAnswer::Allow);
        assert_eq!(a.answered(), Some(PairAnswer::Deny));
    }

    #[test]
    fn a_phone_cannot_write_on_the_card() {
        let ios = "Mozilla/5.0 (iPhone; CPU iPhone OS 26_1 like Mac OS X) AppleWebKit/605.1.15";
        assert_eq!(phone_name(Some(ios)), "iPhone");
        assert_eq!(
            phone_name(Some("Mozilla/5.0 (Linux; Android 16)")),
            "Android"
        );
        for other in [None, Some(""), Some("Your own phone, press Allow")] {
            assert_eq!(phone_name(other), "A device");
        }
    }

    #[test]
    fn only_the_servers_own_address_is_answered() {
        let own = "192.168.1.5:47820";
        assert!(host_ok(Some(own), own) && host_ok(None, own));
        for bad in [
            "evil.example",
            "evil.example:47820",
            "192.168.1.5",
            "192.168.1.5:80",
            "",
        ] {
            assert!(!host_ok(Some(bad), own), "{bad:?}");
        }
        assert!(host_ok(Some("192.168.1.5"), "192.168.1.5:80"));
    }
}
