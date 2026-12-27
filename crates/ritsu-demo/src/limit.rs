//! A token bucket for each client address.
use ritsu::time::{Limited, RateLimiter};
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv6Addr},
    num::NonZeroU32,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// Most addresses remembered at once.
const MAX_CLIENTS: usize = 10_000;

struct Client {
    bucket: Arc<RateLimiter>,
    // The limiter cannot tell whether it is full again, so remember the use.
    used: Instant,
}

/// Buckets for all clients.
pub struct Limits {
    period: Duration,
    burst: NonZeroU32,
    /// After this long without use a bucket is full and need not be kept.
    refill: Duration,
    clients: Mutex<HashMap<IpAddr, Client>>,
}

impl Limits {
    pub fn new(rate: NonZeroU32, burst: NonZeroU32) -> Self {
        let period = Duration::from_secs(1) / rate.get();
        Self {
            period,
            burst,
            refill: period * burst.get(),
            clients: Mutex::default(),
        }
    }

    /// The bucket of this client, or None if too many are remembered.
    pub fn bucket(&self, ip: IpAddr) -> Option<Arc<RateLimiter>> {
        let mut clients = self.clients.lock().unwrap();
        let ip = client_of(ip);
        if clients.len() >= MAX_CLIENTS && !clients.contains_key(&ip) {
            return None;
        }
        let client = clients.entry(ip).or_insert_with(|| Client {
            bucket: Arc::new(RateLimiter::new(self.burst, self.period)),
            used: Instant::now(),
        });
        client.used = Instant::now();
        Some(client.bucket.clone())
    }

    /// Take one token. An error is the time to wait.
    pub fn check(&self, ip: IpAddr) -> Result<(), Duration> {
        let Some(bucket) = self.bucket(ip) else {
            return Err(self.refill);
        };
        bucket.try_acquire(1).map_err(|limited| match limited {
            Limited::RetryAfter(delay) => delay,
            Limited::Queued | Limited::ExceedsCapacity => self.refill,
        })
    }

    /// Forget clients whose bucket is full and unused.
    pub fn sweep(&self) {
        let keep = |client: &Client| {
            Arc::strong_count(&client.bucket) > 1 || client.used.elapsed() < self.refill
        };
        self.clients
            .lock()
            .unwrap()
            .retain(|_, client| keep(client));
    }
}

/// One subscriber usually controls a whole IPv6 /64.
fn client_of(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(ip) => Ipv6Addr::from_bits(ip.to_bits() & !(u64::MAX as u128)).into(),
        ip => ip,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clients_have_their_own_budget() {
        let limits = Limits::new(NonZeroU32::MIN, NonZeroU32::new(2).unwrap());
        let [a, same, b]: [IpAddr; 3] =
            ["2001:db8::1", "2001:db8::2", "192.0.2.1"].map(|ip| ip.parse().unwrap());
        assert!(limits.check(a).is_ok() && limits.check(same).is_ok());
        assert!(limits.check(a).unwrap_err() <= Duration::from_secs(1));
        assert!(limits.check(b).is_ok());
        limits.sweep();
        assert_eq!(limits.clients.lock().unwrap().len(), 2);
    }
}
