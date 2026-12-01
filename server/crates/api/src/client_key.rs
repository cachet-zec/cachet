//! Per-client throttles that never learn who the client is.
//!
//! Two write paths need per-client bounds (metadata uploads and the
//! relay), and PRIVACY.md P2 forbids keeping client addresses anywhere.
//! The reconciliation: the key is `BLAKE2b(salt || address)` with a salt
//! drawn at process start and never written down. The maps hold hashes
//! that cannot be inverted without the salt, the salt dies with the
//! process, entries are pruned as they age, and nothing here is logged.
//! Same privacy class as the rate limiter's key map, one notch stricter.

use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::request::Parts;

/// Salted, non-invertible identity of a client for the lifetime of the
/// process.
pub type ClientKey = [u8; 32];

/// Metadata uploads one client may make per minute. A browser mint costs
/// seconds of zk proving each, so a human stays an order of magnitude
/// below; a script pushing name-only bundles hits it in one second and
/// bothers nobody else.
pub const UPLOADS_PER_MINUTE_PER_CLIENT: u32 = 60;

/// Bundle bytes one client may upload per [`UPLOAD_BYTES_WINDOW`]. The
/// count above bounds a minute, not what sits on disk: at sixty a minute,
/// an address could leave 1,800 bundles waiting out the collector's grace,
/// half a gigabyte at the largest image. Sixteen MiB is some sixty
/// bundles at the largest image, more than a person proves mints for in
/// half an hour; small bundles stay bounded by the count.
pub const UPLOAD_BYTES_PER_CLIENT: u64 = 16 * 1024 * 1024;

/// The window the byte budget covers: the bundle collector's grace, how
/// long an upload nothing mints stays stored (`gc_pass` in main.rs).
pub const UPLOAD_BYTES_WINDOW: Duration = Duration::from_secs(30 * 60);

/// Slices the byte window is counted in. It slides one slice (five
/// minutes) at a time, and a client costs these few counters of memory
/// however many uploads it sends: a log of every upload would grow with
/// them, which is what a flood would aim at.
const UPLOAD_BYTE_SLICES: usize = 6;

/// Relays one client may have in flight. A "client" is an address, and
/// an address can be a whole room behind one NAT (a workshop, a campus,
/// a mobile carrier): eight lets such a room queue on the relay lock as
/// it always did, while an abuser gains nothing - since a node verdict
/// rejects immediately, a slot is only held while a genuine block mines.
pub const RELAYS_IN_FLIGHT_PER_CLIENT: u32 = 8;

/// Relays one client may submit per minute. The in-flight cap bounds
/// concurrency, not rate: a script relaying one proof every half second
/// never has two in flight and was never refused (nine sealed mints in
/// five seconds, observed). A person proves a mint in seconds and then
/// reads the receipt, so ten a minute is an order of magnitude above
/// anyone real, including a room behind one NAT taking turns.
pub const RELAYS_PER_MINUTE_PER_CLIENT: u32 = 10;

/// Offers a client may post to the swap board in an hour. A maker has four
/// swap slots; six an hour leaves room for withdrawing and posting again,
/// and makes filling the board a matter of many addresses.
pub const OFFERS_PER_HOUR_PER_CLIENT: u32 = 6;

/// Above this many tracked clients, stale windows are swept on the next
/// call (a botnet must not make the map the thing that grows).
const PRUNE_ABOVE: usize = 10_000;

pub struct ClientLimits {
    salt: [u8; 32],
    /// Read `X-Forwarded-For` / `X-Real-IP` only when a reverse proxy is
    /// declared (CACHET_TRUST_PROXY); otherwise those are attacker-set.
    pub trust_proxy: bool,
    /// Where slice numbers of the byte window count from.
    started: Instant,
    uploads: Mutex<HashMap<ClientKey, (Instant, u32)>>,
    upload_bytes: Mutex<HashMap<ClientKey, ByteSlices>>,
    relays: Mutex<HashMap<ClientKey, u32>>,
    relay_minutes: Mutex<HashMap<ClientKey, (Instant, u32)>>,
    relay_shares: Mutex<HashMap<ClientKey, ShareUse>>,
    offer_hours: Mutex<HashMap<ClientKey, (Instant, u32)>>,
}

/// Bytes one client uploaded in each recent slice of the byte window, as
/// (slice number, bytes); a slot is reused when its slice comes round again.
#[derive(Default)]
struct ByteSlices([(u64, u64); UPLOAD_BYTE_SLICES]);

impl ByteSlices {
    /// A slice still counts while it is one of the window's last
    /// `UPLOAD_BYTE_SLICES`, the current one included.
    fn live(slice: u64, now: u64) -> bool {
        slice + UPLOAD_BYTE_SLICES as u64 > now
    }

    fn used(&self, now: u64) -> u64 {
        self.0
            .iter()
            .filter(|(slice, _)| Self::live(*slice, now))
            .map(|(_, bytes)| *bytes)
            .sum()
    }

    fn add(&mut self, now: u64, bytes: u64) {
        let slot = &mut self.0[(now % UPLOAD_BYTE_SLICES as u64) as usize];
        if slot.0 != now {
            *slot = (now, 0);
        }
        slot.1 = slot.1.saturating_add(bytes);
    }
}

/// What one client uses of its share of the breaker's window.
#[derive(Default)]
struct ShareUse {
    /// When each relay the node accepted landed, oldest first.
    landed: VecDeque<Instant>,
    /// Relays in flight: each holds a place until its outcome is known.
    in_flight: u32,
}

impl ClientLimits {
    pub fn new(trust_proxy: bool) -> Self {
        Self {
            salt: rand::random(),
            trust_proxy,
            started: Instant::now(),
            uploads: Mutex::new(HashMap::new()),
            upload_bytes: Mutex::new(HashMap::new()),
            relays: Mutex::new(HashMap::new()),
            relay_minutes: Mutex::new(HashMap::new()),
            relay_shares: Mutex::new(HashMap::new()),
            offer_hours: Mutex::new(HashMap::new()),
        }
    }

    /// `CACHET_TRUST_PROXY=1|true` declares a reverse proxy in front.
    pub fn trust_proxy_from_env() -> bool {
        matches!(
            std::env::var("CACHET_TRUST_PROXY").as_deref(),
            Ok("1") | Ok("true")
        )
    }

    /// The salted key for an address. `None` (no connection info, e.g. a
    /// test harness) maps to one shared bucket rather than a rejection.
    pub fn key_for(&self, address: Option<IpAddr>) -> ClientKey {
        let text = address.map(|ip| ip.to_string()).unwrap_or_default();
        let hash = blake2b_simd::Params::new()
            .hash_length(32)
            .key(&self.salt)
            .hash(text.as_bytes());
        let mut key = [0u8; 32];
        key.copy_from_slice(hash.as_bytes());
        key
    }

    /// Reserve one upload in the client's current minute. `false` when the
    /// budget is spent.
    pub fn take_upload(&self, key: ClientKey) -> bool {
        take_in_minute(&self.uploads, key, UPLOADS_PER_MINUTE_PER_CLIENT)
    }

    /// Count `bytes` of bundle against the client's budget for the last
    /// half hour ([`UPLOAD_BYTES_PER_CLIENT`]). `false`, with nothing
    /// counted, when they would take it past the budget.
    pub fn take_upload_bytes(&self, key: ClientKey, bytes: u64) -> bool {
        self.take_upload_bytes_in(key, bytes, UPLOAD_BYTES_PER_CLIENT, UPLOAD_BYTES_WINDOW)
    }

    fn take_upload_bytes_in(
        &self,
        key: ClientKey,
        bytes: u64,
        budget: u64,
        window: Duration,
    ) -> bool {
        let slice_nanos = (window / UPLOAD_BYTE_SLICES as u32).as_nanos().max(1);
        let now = (self.started.elapsed().as_nanos() / slice_nanos) as u64;
        let mut windows = self
            .upload_bytes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if windows.len() > PRUNE_ABOVE {
            windows.retain(|_, slices| slices.used(now) > 0);
        }
        let used = windows.get(&key).map_or(0, |slices| slices.used(now));
        if used.saturating_add(bytes) > budget {
            return false;
        }
        windows.entry(key).or_default().add(now, bytes);
        true
    }

    /// Reserve one relay in the client's current minute. `false` when the
    /// budget is spent. Checked before the in-flight slot, so a refused
    /// request holds nothing.
    pub fn take_relay(&self, key: ClientKey) -> bool {
        take_in_minute(&self.relay_minutes, key, RELAYS_PER_MINUTE_PER_CLIENT)
    }

    /// Reserve one swap-board offer in the client's current hour.
    pub fn take_offer(&self, key: ClientKey) -> bool {
        take_in_window(&self.offer_hours, key, OFFERS_PER_HOUR_PER_CLIENT, 3600)
    }

    /// Reserve one of the `share` relays this client may land per breaker
    /// window ([`crate::breaker::Breaker::client_share`]). `None` when the
    /// share is spent: a landed relay counts for the window, a relay in
    /// flight until its outcome is known. Dropping the returned place gives
    /// it back, so a transaction the node refuses costs its sender nothing
    /// here; [`RelayShare::landed`] keeps it.
    pub fn reserve_relay_share(self: &Arc<Self>, key: ClientKey, share: u32) -> Option<RelayShare> {
        self.reserve_relay_share_in(key, share, crate::breaker::WINDOW)
    }

    fn reserve_relay_share_in(
        self: &Arc<Self>,
        key: ClientKey,
        share: u32,
        window: Duration,
    ) -> Option<RelayShare> {
        let mut shares = self
            .relay_shares
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let now = Instant::now();
        let aged_out = |landed: &Instant| now.duration_since(*landed) > window;
        if shares.len() > PRUNE_ABOVE {
            shares.retain(|_, used| {
                used.in_flight > 0 || used.landed.back().is_some_and(|last| !aged_out(last))
            });
        }
        let used = match shares.get_mut(&key) {
            Some(used) => {
                while used.landed.front().is_some_and(aged_out) {
                    used.landed.pop_front();
                }
                used.landed.len() as u32 + used.in_flight
            }
            None => 0,
        };
        if used >= share {
            return None;
        }
        shares.entry(key).or_default().in_flight += 1;
        Some(RelayShare {
            limits: Arc::clone(self),
            key,
            landed: false,
        })
    }

    /// Reserve a relay slot; released when the returned guard drops.
    pub fn begin_relay(self: &Arc<Self>, key: ClientKey) -> Option<RelaySlot> {
        let mut relays = self
            .relays
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let in_flight = relays.entry(key).or_insert(0);
        if *in_flight >= RELAYS_IN_FLIGHT_PER_CLIENT {
            return None;
        }
        *in_flight += 1;
        Some(RelaySlot {
            limits: Arc::clone(self),
            key,
        })
    }
}

/// Count one event in the client's current minute against `budget`.
fn take_in_minute(
    windows: &Mutex<HashMap<ClientKey, (Instant, u32)>>,
    key: ClientKey,
    budget: u32,
) -> bool {
    take_in_window(windows, key, budget, 60)
}

/// Count one event in the client's current window of `window_secs`.
fn take_in_window(
    windows: &Mutex<HashMap<ClientKey, (Instant, u32)>>,
    key: ClientKey,
    budget: u32,
    window_secs: u64,
) -> bool {
    let mut windows = windows
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let now = Instant::now();
    if windows.len() > PRUNE_ABOVE {
        windows.retain(|_, (started, _)| started.elapsed().as_secs() < window_secs);
    }
    match windows.get_mut(&key) {
        Some((started, count)) if started.elapsed().as_secs() < window_secs => {
            if *count >= budget {
                return false;
            }
            *count += 1;
        }
        _ => {
            windows.insert(key, (now, 1));
        }
    }
    true
}

/// One in-flight relay; dropping it frees the slot, whatever the outcome.
pub struct RelaySlot {
    limits: Arc<ClientLimits>,
    key: ClientKey,
}

impl Drop for RelaySlot {
    fn drop(&mut self) {
        let mut relays = self
            .limits
            .relays
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(in_flight) = relays.get_mut(&self.key) {
            *in_flight = in_flight.saturating_sub(1);
            if *in_flight == 0 {
                relays.remove(&self.key);
            }
        }
    }
}

/// One place in a client's share of the breaker's window, held by a relay
/// in flight. Dropped, it is given back; landed, it counts for the window.
pub struct RelayShare {
    limits: Arc<ClientLimits>,
    key: ClientKey,
    landed: bool,
}

impl RelayShare {
    /// The node accepted the relay: the place is used until the window
    /// slides past this moment.
    pub fn landed(mut self) {
        self.landed = true;
    }
}

impl Drop for RelayShare {
    fn drop(&mut self) {
        let mut shares = self
            .limits
            .relay_shares
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(used) = shares.get_mut(&self.key) {
            used.in_flight = used.in_flight.saturating_sub(1);
            if self.landed {
                used.landed.push_back(Instant::now());
            }
            if used.in_flight == 0 && used.landed.is_empty() {
                shares.remove(&self.key);
            }
        }
    }
}

/// The caller's salted key, extracted without ever surfacing the address
/// itself. Never rejects: a request with no connection info shares one
/// bucket.
pub struct Client(pub ClientKey);

impl FromRequestParts<crate::AppState> for Client {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &crate::AppState,
    ) -> Result<Self, Self::Rejection> {
        let limits = &state.client_limits;
        let forwarded = if limits.trust_proxy {
            parts
                .headers
                .get("x-forwarded-for")
                .and_then(|value| value.to_str().ok())
                .and_then(|list| list.split(',').next())
                .or_else(|| {
                    parts
                        .headers
                        .get("x-real-ip")
                        .and_then(|value| value.to_str().ok())
                })
                .and_then(|text| text.trim().parse::<IpAddr>().ok())
        } else {
            None
        };
        let peer = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|info| info.0.ip());
        Ok(Client(limits.key_for(forwarded.or(peer))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_salted_and_stable_within_a_process() {
        let a = ClientLimits::new(false);
        let b = ClientLimits::new(false);
        let ip: IpAddr = "203.0.113.7".parse().unwrap();
        assert_eq!(a.key_for(Some(ip)), a.key_for(Some(ip)));
        assert_ne!(a.key_for(Some(ip)), b.key_for(Some(ip)));
        assert_ne!(a.key_for(Some(ip)), a.key_for(None));
    }

    #[test]
    fn the_upload_budget_is_per_client() {
        let limits = ClientLimits::new(false);
        let alice = limits.key_for(Some("203.0.113.1".parse().unwrap()));
        let bob = limits.key_for(Some("203.0.113.2".parse().unwrap()));
        for _ in 0..UPLOADS_PER_MINUTE_PER_CLIENT {
            assert!(limits.take_upload(alice));
        }
        assert!(!limits.take_upload(alice), "alice spent her minute");
        assert!(limits.take_upload(bob), "bob is unaffected");
    }

    #[test]
    fn the_upload_byte_budget_is_per_client() {
        let limits = ClientLimits::new(false);
        let alice = limits.key_for(Some("203.0.113.9".parse().unwrap()));
        let bob = limits.key_for(Some("203.0.113.10".parse().unwrap()));
        let window = Duration::from_secs(3600);
        let take = |key, bytes| limits.take_upload_bytes_in(key, bytes, 100, window);
        assert!(take(alice, 60));
        assert!(take(alice, 40), "up to the budget exactly");
        assert!(!take(alice, 1), "alice spent her budget");
        assert!(take(bob, 100), "bob is unaffected");
        // A refusal counts for nothing: what fits still fits.
        let carol = limits.key_for(Some("203.0.113.11".parse().unwrap()));
        assert!(!take(carol, 101), "one bundle over the budget");
        assert!(take(carol, 100));
        // The real budget holds the largest bundle many times over.
        assert!(
            UPLOAD_BYTES_PER_CLIENT > 50 * cachet_domain::metadata::MAX_IMAGE_DATA_URI_BYTES as u64
        );
    }

    #[test]
    fn the_upload_byte_budget_comes_back_as_the_window_slides() {
        let limits = ClientLimits::new(false);
        let key = limits.key_for(Some("203.0.113.12".parse().unwrap()));
        let window = Duration::from_millis(30);
        assert!(limits.take_upload_bytes_in(key, 100, 100, window));
        assert!(!limits.take_upload_bytes_in(key, 1, 100, window));
        // Past a whole window, every slice it counted has aged out.
        std::thread::sleep(Duration::from_millis(80));
        assert!(
            limits.take_upload_bytes_in(key, 100, 100, window),
            "the uploads aged out of the window"
        );
    }

    #[test]
    fn the_relay_budget_is_per_client_and_separate_from_slots() {
        let limits = Arc::new(ClientLimits::new(false));
        let alice = limits.key_for(Some("203.0.113.4".parse().unwrap()));
        let bob = limits.key_for(Some("203.0.113.5".parse().unwrap()));
        for _ in 0..RELAYS_PER_MINUTE_PER_CLIENT {
            assert!(limits.take_relay(alice));
            // Each relay settles before the next: never more than one in flight.
            drop(limits.begin_relay(alice).expect("slot free"));
        }
        assert!(!limits.take_relay(alice), "alice spent her minute");
        assert!(
            limits.begin_relay(alice).is_some(),
            "slots are a separate bound"
        );
        assert!(limits.take_relay(bob), "bob is unaffected");
    }

    #[test]
    fn a_relay_share_counts_what_landed_and_what_is_in_flight() {
        let limits = Arc::new(ClientLimits::new(false));
        let alice = limits.key_for(Some("203.0.113.6".parse().unwrap()));
        let bob = limits.key_for(Some("203.0.113.7".parse().unwrap()));
        let reserve = |key| limits.reserve_relay_share(key, 2);

        // Refused by the node, as often as it likes: the place comes back.
        for _ in 0..100 {
            drop(reserve(alice).expect("nothing landed"));
        }
        assert!(limits.relay_shares.lock().unwrap().is_empty(), "no residue");

        // In flight, each relay holds its place.
        let first = reserve(alice).expect("first place");
        let second = reserve(alice).expect("second place");
        assert!(reserve(alice).is_none(), "both places held in flight");
        drop(second);
        let second = reserve(alice).expect("given back by the refusal");

        // Landed, they hold it for the window.
        first.landed();
        second.landed();
        assert!(reserve(alice).is_none(), "alice landed her share");
        assert!(reserve(bob).is_some(), "bob is unaffected");
    }

    #[test]
    fn a_relay_share_comes_back_as_the_window_slides() {
        let limits = Arc::new(ClientLimits::new(false));
        let key = limits.key_for(Some("203.0.113.8".parse().unwrap()));
        let window = Duration::from_millis(5);
        limits
            .reserve_relay_share_in(key, 1, window)
            .expect("nothing landed")
            .landed();
        std::thread::sleep(Duration::from_millis(25));
        assert!(
            limits.reserve_relay_share_in(key, 1, window).is_some(),
            "the landing aged out of the window"
        );
    }

    #[test]
    fn relay_slots_are_released_on_drop() {
        let limits = Arc::new(ClientLimits::new(false));
        let key = limits.key_for(Some("203.0.113.3".parse().unwrap()));
        let mut held: Vec<RelaySlot> = (0..RELAYS_IN_FLIGHT_PER_CLIENT)
            .map(|_| limits.begin_relay(key).expect("slot within the cap"))
            .collect();
        assert!(limits.begin_relay(key).is_none(), "cap reached");
        drop(held.pop());
        let freed = limits.begin_relay(key).expect("slot freed by drop");
        drop(held);
        drop(freed);
        assert!(limits.relays.lock().unwrap().is_empty(), "no residue");
    }
}
