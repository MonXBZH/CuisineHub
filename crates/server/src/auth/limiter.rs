//! Limiteur d'essais de connexion en mémoire : par IP du visiteur, plus un filet global.
//! Le temps est toujours passé en paramètre.

use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Échecs (ou essais en cours) tolérés par IP dans la fenêtre.
pub const PER_IP_MAX: usize = 5;
/// Échecs tolérés toutes IP confondues dans la fenêtre.
pub const GLOBAL_MAX: usize = 50;
/// Fenêtre de comptage des échecs.
pub const WINDOW: Duration = Duration::from_mins(15);
/// Durée du blocage une fois la limite atteinte.
pub const LOCK: Duration = Duration::from_mins(15);
/// Clés (IPv4 ou /64) ayant réussi une connexion, exemptées du verrou global.
pub const KNOWN_KEYS_MAX: usize = 32;
/// Intervalle minimal entre deux balayages complets de la table.
const SWEEP_EVERY: Duration = Duration::from_mins(1);

#[derive(Default)]
struct Bucket {
    /// Instants des essais réservés ou échoués, dans la fenêtre.
    attempts: VecDeque<Instant>,
    locked_until: Option<Instant>,
}

impl Bucket {
    fn purge(&mut self, now: Instant) {
        while let Some(&oldest) = self.attempts.front() {
            if now.saturating_duration_since(oldest) < WINDOW {
                break;
            }
            self.attempts.pop_front();
        }
        if self.locked_until.is_some_and(|until| until <= now) {
            self.locked_until = None;
        }
    }

    /// Temps restant avant qu'un nouvel essai soit possible, `None` si libre.
    fn wait(&self, now: Instant, max: usize) -> Option<Duration> {
        if let Some(until) = self.locked_until {
            return Some(until.saturating_duration_since(now));
        }
        if self.attempts.len() >= max {
            let oldest = self.attempts.front()?;
            return Some((*oldest + WINDOW).saturating_duration_since(now));
        }
        None
    }

    fn release(&mut self, reserved: Instant) {
        if let Some(pos) = self.attempts.iter().position(|&t| t == reserved) {
            self.attempts.remove(pos);
        }
    }

    /// Après le retrait d'un essai réussi : sous le maximum, le verrou posé par une
    /// course (un échec concurrent comptait cet essai) n'a plus de raison d'être.
    fn unlock_if_below(&mut self, max: usize) {
        if self.attempts.len() < max {
            self.locked_until = None;
        }
    }

    fn lock_if_full(&mut self, now: Instant, max: usize) {
        if self.locked_until.is_none() && self.attempts.len() >= max {
            self.locked_until = Some(now + LOCK);
        }
    }
}

#[derive(Default)]
struct State {
    per_ip: HashMap<IpAddr, Bucket>,
    global: Bucket,
    /// Clés ayant réussi une connexion, la plus ancienne en tête (persistées dans `known_clients`).
    known: VecDeque<IpAddr>,
    last_sweep: Option<Instant>,
}

/// Limiteur d'essais ; à partager derrière un `Arc` ou à cloner.
#[derive(Clone, Default)]
pub struct Limiter {
    state: Arc<Mutex<State>>,
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    // Un panic ailleurs ne doit pas désactiver la limite.
    state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Clé de comptage : IPv4 telle quelle (y compris mappée), IPv6 ramenée à son /64
/// (un abonné en possède au moins un et change d'adresse à volonté).
pub(super) fn client_key(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(v6) => IpAddr::V6((v6.to_bits() & (!0u128 << 64)).into()),
        IpAddr::V4(v4) => IpAddr::V4(v4),
    }
}

/// Refus d'un essai : attente restante et cause.
#[derive(Debug, Clone, Copy)]
pub struct Refusal {
    /// Blocage restant avant le prochain essai possible.
    pub wait: Duration,
    /// Le filet global s'applique à cette requête (une clé connue y échappe).
    pub global: bool,
}

impl Limiter {
    /// Limiteur vide.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Limiteur dont les clés connues viennent de la base (la plus ancienne en tête).
    #[must_use]
    pub fn with_known(keys: impl IntoIterator<Item = IpAddr>) -> Self {
        let known = keys.into_iter().map(client_key).collect::<VecDeque<_>>();
        let skip = known.len().saturating_sub(KNOWN_KEYS_MAX);
        Self {
            state: Arc::new(Mutex::new(State {
                known: known.into_iter().skip(skip).collect(),
                ..State::default()
            })),
        }
    }

    /// Réserve un essai avant la vérification du mot de passe.
    ///
    /// # Errors
    /// `Err(refus)` : blocage restant avant le prochain essai possible, et sa cause.
    pub fn reserve(&self, visitor: IpAddr, now: Instant) -> Result<Attempt, Refusal> {
        let ip = client_key(visitor);
        let mut state = lock(&self.state);
        // shortcut: balayage complet au plus 1×/min, mémoire bornée par le débit d'IP sur 15 min.
        if state
            .last_sweep
            .is_none_or(|last| now.saturating_duration_since(last) >= SWEEP_EVERY)
        {
            state.last_sweep = Some(now);
            state.per_ip.retain(|_, b| {
                b.purge(now);
                !b.attempts.is_empty() || b.locked_until.is_some()
            });
        }
        state.global.purge(now);
        let bucket = state.per_ip.entry(ip).or_default();
        bucket.purge(now);
        let ip_wait = bucket.wait(now, PER_IP_MAX);
        // Le verrou global ne vise pas les clés qui ont déjà réussi ; leur limite propre reste.
        let global_wait = if state.known.contains(&ip) {
            None
        } else {
            state.global.wait(now, GLOBAL_MAX)
        };
        if let Some(wait) = ip_wait.max(global_wait) {
            let global = global_wait.is_some();
            if state
                .per_ip
                .get(&ip)
                .is_some_and(|b| b.attempts.is_empty() && b.locked_until.is_none())
            {
                state.per_ip.remove(&ip);
            }
            return Err(Refusal { wait, global });
        }
        state.global.attempts.push_back(now);
        if let Some(b) = state.per_ip.get_mut(&ip) {
            b.attempts.push_back(now);
        }
        Ok(Attempt {
            state: Arc::clone(&self.state),
            ip,
            visitor,
            reserved: now,
            done: false,
        })
    }

    #[cfg(test)]
    fn tracked_ips(&self) -> usize {
        lock(&self.state).per_ip.len()
    }

    #[cfg(test)]
    fn locked_until(&self, ip: IpAddr) -> Option<Instant> {
        lock(&self.state).per_ip.get(&client_key(ip))?.locked_until
    }
}

/// Essai réservé ; abandonné sans appel, il compte comme un échec.
pub struct Attempt {
    state: Arc<Mutex<State>>,
    /// Clé de comptage (IPv4, ou /64 en IPv6).
    ip: IpAddr,
    /// Adresse réelle du visiteur, pour le journal.
    visitor: IpAddr,
    reserved: Instant,
    done: bool,
}

impl Attempt {
    /// Clé de comptage de ce visiteur (celle des clés connues).
    #[must_use]
    pub fn key(&self) -> IpAddr {
        self.ip
    }

    /// Le mot de passe était bon : l'essai est rendu.
    pub fn succeed(mut self) {
        self.done = true;
        let mut state = lock(&self.state);
        state.global.release(self.reserved);
        state.global.unlock_if_below(GLOBAL_MAX);
        state.known.retain(|k| *k != self.ip);
        state.known.push_back(self.ip);
        if state.known.len() > KNOWN_KEYS_MAX {
            state.known.pop_front();
        }
        if let Some(b) = state.per_ip.get_mut(&self.ip) {
            b.release(self.reserved);
            b.unlock_if_below(PER_IP_MAX);
        }
    }

    /// Le mot de passe était faux : l'essai reste compté, et peut déclencher un blocage.
    pub fn fail(mut self, now: Instant) {
        self.done = true;
        self.record_failure(now);
    }

    fn record_failure(&self, now: Instant) {
        let mut state = lock(&self.state);
        state.global.lock_if_full(now, GLOBAL_MAX);
        if let Some(b) = state.per_ip.get_mut(&self.ip) {
            b.lock_if_full(now, PER_IP_MAX);
        }
    }
}

impl Drop for Attempt {
    fn drop(&mut self) {
        if !self.done {
            tracing::warn!(ip = %self.visitor, "essai abandonné");
            // shortcut: horloge lue ici (Drop n'a pas de paramètre), seul écart à « temps passé en paramètre ».
            self.record_failure(Instant::now());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: Duration = Duration::from_mins(1);

    fn ip(n: u32) -> IpAddr {
        IpAddr::from(n.to_be_bytes())
    }

    fn fail_n(l: &Limiter, who: IpAddr, n: usize, at: Instant) {
        for _ in 0..n {
            l.reserve(who, at).unwrap().fail(at);
        }
    }

    #[test]
    fn attempt_is_send_and_static() {
        fn check<T: Send + 'static>() {}
        check::<Attempt>();
        check::<Limiter>();
    }

    #[test]
    fn five_failures_lock_the_ip() {
        let (l, t) = (Limiter::new(), Instant::now());
        fail_n(&l, ip(1), 5, t);
        let wait = l.reserve(ip(1), t).err().unwrap().wait;
        assert!(wait > 14 * MIN && wait <= 15 * MIN);
        assert!(l.reserve(ip(2), t).is_ok());
    }

    #[test]
    fn success_does_not_count() {
        let (l, t) = (Limiter::new(), Instant::now());
        fail_n(&l, ip(1), 4, t);
        l.reserve(ip(1), t).unwrap().succeed();
        assert!(l.reserve(ip(1), t).is_ok());

        let l = Limiter::new();
        fail_n(&l, ip(1), 4, t);
        l.reserve(ip(1), t).unwrap().succeed();
        l.reserve(ip(1), t).unwrap().fail(t);
        assert!(l.reserve(ip(1), t).is_err());
    }

    #[test]
    fn reservations_count_before_verification() {
        let (l, t) = (Limiter::new(), Instant::now());
        let held: Vec<_> = (0..5).map(|_| l.reserve(ip(1), t).unwrap()).collect();
        assert!(l.reserve(ip(1), t).is_err());
        drop(held);
    }

    #[test]
    fn dropped_attempt_counts_as_failure() {
        let (l, t) = (Limiter::new(), Instant::now());
        for _ in 0..5 {
            drop(l.reserve(ip(1), t).unwrap());
        }
        assert!(l.reserve(ip(1), t + MIN).is_err());
    }

    #[test]
    fn success_lifts_a_lock_caused_by_a_racing_failure() {
        let (l, t) = (Limiter::new(), Instant::now());
        fail_n(&l, ip(1), 3, t);
        let honest = l.reserve(ip(1), t).unwrap();
        let wrong = l.reserve(ip(1), t).unwrap();
        wrong.fail(t);
        assert!(l.reserve(ip(1), t).is_err());
        honest.succeed();
        assert!(l.reserve(ip(1), t).is_ok());
    }

    #[test]
    fn success_lifts_the_global_lock_it_caused() {
        let (l, t) = (Limiter::new(), Instant::now());
        for n in 0..48 {
            fail_n(&l, ip(n), 1, t);
        }
        let honest = l.reserve(ip(100), t).unwrap();
        let wrong = l.reserve(ip(101), t).unwrap();
        wrong.fail(t);
        assert!(l.reserve(ip(102), t).is_err());
        honest.succeed();
        assert!(l.reserve(ip(102), t).is_ok());
    }

    #[test]
    fn dropped_attempt_locks_from_the_present_not_from_the_reservation() {
        // Réservé à t0, abandonné 20 ms plus tard : le blocage part de l'abandon, pas de la réservation.
        let (l, t0) = (Limiter::new(), Instant::now());
        let held: Vec<_> = (0..5).map(|_| l.reserve(ip(1), t0).unwrap()).collect();
        std::thread::sleep(Duration::from_millis(20));
        drop(held);
        let until = l.locked_until(ip(1)).expect("bloquée");
        assert!(
            until >= t0 + Duration::from_millis(20) + LOCK,
            "daté de la réservation"
        );
    }

    /// Verrouille le filet global avec 50 échecs d'IP sans rapport.
    fn lock_global(l: &Limiter, at: Instant) {
        for n in 0..50 {
            fail_n(l, ip(10_000 + n), 1, at);
        }
    }

    #[test]
    fn known_key_passes_under_the_global_lock_but_stays_limited() {
        let (l, t) = (Limiter::new(), Instant::now());
        l.reserve(ip(1), t).unwrap().succeed();
        lock_global(&l, t);
        assert!(l.reserve(ip(2), t).is_err(), "clé inconnue bloquée");
        fail_n(&l, ip(1), 5, t);
        assert!(l.reserve(ip(1), t).is_err(), "limite par clé conservée");
    }

    #[test]
    fn known_key_is_allowed_while_global_is_locked() {
        let (l, t) = (Limiter::new(), Instant::now());
        l.reserve(ip(1), t).unwrap().succeed();
        lock_global(&l, t);
        assert!(l.reserve(ip(2), t).err().unwrap().global);
        assert!(l.reserve(ip(1), t).is_ok());
    }

    #[test]
    fn refusal_names_the_global_lock_only_when_it_applies() {
        let (l, t) = (Limiter::new(), Instant::now());
        l.reserve(ip(1), t).unwrap().succeed();
        lock_global(&l, t);
        fail_n(&l, ip(1), 5, t);
        let own = l.reserve(ip(1), t).err().unwrap();
        assert!(!own.global, "clé connue : bloquée par sa propre limite");
        assert!(l.reserve(ip(2), t).err().unwrap().global);
    }

    #[test]
    fn known_keys_loaded_at_startup_pass_the_global_lock() {
        let (l, t) = (Limiter::with_known([ip(1)]), Instant::now());
        lock_global(&l, t);
        assert!(l.reserve(ip(1), t).is_ok());
        assert!(l.reserve(ip(2), t).is_err());
    }

    #[test]
    fn attempt_keeps_the_real_visitor_next_to_the_key() {
        let l = Limiter::new();
        let host = IpAddr::V6(std::net::Ipv6Addr::new(0x2001, 0xdb8, 0, 1, 0, 0, 0, 7));
        let attempt = l.reserve(host, Instant::now()).unwrap();
        assert_eq!(attempt.visitor, host);
        assert_eq!(attempt.key(), client_key(host));
        assert_ne!(attempt.key(), host);
        attempt.succeed();
    }

    #[test]
    fn known_keys_are_bounded_to_32_oldest_leaves() {
        let (l, t) = (Limiter::new(), Instant::now());
        for n in 0..=32 {
            l.reserve(ip(n), t).unwrap().succeed();
        }
        lock_global(&l, t);
        assert!(l.reserve(ip(0), t).is_err(), "la plus ancienne est sortie");
        for n in 1..=32 {
            assert!(l.reserve(ip(n), t).is_ok(), "clé {n}");
        }
    }

    #[test]
    fn known_ipv6_key_is_the_slash_64() {
        let (l, t) = (Limiter::new(), Instant::now());
        let host = |n: u16| IpAddr::V6(std::net::Ipv6Addr::new(0x2001, 0xdb8, 0, 1, 0, 0, 0, n));
        l.reserve(host(1), t).unwrap().succeed();
        lock_global(&l, t);
        assert!(l.reserve(host(2), t).is_ok());
    }

    #[test]
    fn attempts_during_lock_do_not_extend_it() {
        let (l, t) = (Limiter::new(), Instant::now());
        fail_n(&l, ip(1), 5, t);
        assert!(l.reserve(ip(1), t + 5 * MIN).is_err());
        assert!(l.reserve(ip(1), t + 10 * MIN).is_err());
        assert!(l.reserve(ip(1), t + 15 * MIN).is_ok());
    }

    #[test]
    fn window_forgets_old_failures() {
        let (l, t) = (Limiter::new(), Instant::now());
        fail_n(&l, ip(1), 4, t);
        let later = t + 16 * MIN;
        fail_n(&l, ip(1), 1, later);
        assert!(l.reserve(ip(1), later).is_ok());
    }

    #[test]
    fn global_cap_locks_everyone() {
        let (l, t) = (Limiter::new(), Instant::now());
        for n in 0..50 {
            fail_n(&l, ip(n), 1, t);
        }
        assert!(l.reserve(ip(999), t).is_err());
        assert!(l.reserve(ip(0), t + 5 * MIN).is_err());
        assert!(l.reserve(ip(999), t + 15 * MIN).is_ok());
    }

    #[test]
    fn ipv6_attempts_count_per_slash_64() {
        let (l, t) = (Limiter::new(), Instant::now());
        let host = |net: u16, n: u16| -> IpAddr {
            IpAddr::V6(std::net::Ipv6Addr::new(0x2001, 0xdb8, 0, net, 0, 0, 0, n))
        };
        for n in 1..=5 {
            l.reserve(host(1, n), t).unwrap().fail(t);
        }
        assert!(l.reserve(host(1, 6), t).is_err());
        assert!(l.reserve(host(2, 1), t).is_ok());
    }

    #[test]
    fn mapped_ipv4_is_the_same_client_as_ipv4() {
        let (l, t) = (Limiter::new(), Instant::now());
        let v4 = std::net::Ipv4Addr::new(192, 0, 2, 1);
        fail_n(&l, IpAddr::V4(v4), 3, t);
        fail_n(&l, IpAddr::V6(v4.to_ipv6_mapped()), 2, t);
        assert!(l.reserve(IpAddr::V4(v4), t).is_err());
    }

    #[test]
    fn memory_is_bounded() {
        // Une IP neuve toutes les 20 s (sous le filet global) : 100 000 IP en tout.
        let (l, t) = (Limiter::new(), Instant::now());
        let step = Duration::from_secs(20);
        let mut at = t;
        for n in 0..100_000 {
            at = t + step * n;
            l.reserve(ip(n), at).unwrap().fail(at);
        }
        assert!(l.tracked_ips() < 100, "la table grossit sans borne");
        let _ = l.reserve(ip(1), at + 16 * MIN).unwrap();
        assert!(l.tracked_ips() <= 1);
    }
}
