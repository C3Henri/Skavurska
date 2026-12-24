use std::time::{Duration, Instant};

const MIN: u32 = 2_500_000;
const MAX: u32 = 80_000_000;
const TUNNEL: u32 = 40_000_000;
// Soma para todos que assistem pelo túnel, para não lotar o envio de quem joga.
const TUNNEL_TOTAL: u32 = 60_000_000;

pub(super) struct Rate {
    now: u32,
    roof: u32,
    last_cut: Instant,
    bytes: u64,
}

impl Rate {
    pub(super) fn new() -> Self {
        Self {
            now: 12_000_000,
            roof: MAX,
            last_cut: Instant::now(),
            bytes: 0,
        }
    }

    pub(super) fn get(&self) -> u32 {
        self.now
    }

    pub(super) fn sent(&mut self, bytes: usize) {
        self.bytes += bytes as u64;
    }

    pub(super) fn idle(&mut self) {
        self.bytes = 0;
    }

    pub(super) fn adapt(&mut self, congested: bool, far: u32) {
        let real = (std::mem::take(&mut self.bytes) * 8 * 5).min(u32::MAX as u64) as u32;
        let since = self.last_cut.elapsed();
        if congested && since > Duration::from_millis(500) {
            self.roof = (self.now as f32 * 0.9) as u32;
            self.now = (self.now as f32 * 0.8) as u32;
            self.last_cut = Instant::now();
        } else if !congested && since > Duration::from_millis(1500) && real > self.now / 2 {
            // Longe do último engasgo sobe rápido; perto dele, tateando.
            let free = self.now < self.roof || since > Duration::from_secs(30);
            self.now += if free {
                (self.now / 50).max(200_000)
            } else {
                40_000
            };
        }
        let max = match far {
            0 => MAX,
            n => TUNNEL.min(TUNNEL_TOTAL / n),
        };
        self.now = self.now.clamp(MIN, max);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn climb(rate: &mut Rate, far: u32) {
        rate.last_cut = Instant::now() - Duration::from_secs(40);
        for _ in 0..2000 {
            rate.sent(rate.get() as usize / 40);
            rate.adapt(false, far);
        }
    }

    #[test]
    fn climbs_to_each_limit_and_backs_off() {
        let mut rate = Rate::new();
        climb(&mut rate, 0);
        assert_eq!(rate.get(), MAX);
        rate.adapt(false, 1);
        assert_eq!(rate.get(), TUNNEL);
        rate.adapt(false, 3);
        assert_eq!(rate.get(), TUNNEL_TOTAL / 3);
        rate.adapt(true, 3);
        assert_eq!(rate.get(), 16_000_000);
        for _ in 0..50 {
            rate.last_cut = Instant::now() - Duration::from_secs(1);
            rate.adapt(true, 0);
        }
        assert_eq!(rate.get(), MIN);
    }

    #[test]
    fn does_not_climb_without_using_the_band() {
        let mut rate = Rate::new();
        rate.last_cut = Instant::now() - Duration::from_secs(40);
        rate.adapt(false, 0);
        assert_eq!(rate.get(), 12_000_000);
    }
}
