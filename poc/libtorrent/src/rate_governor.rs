//! Experimental feedback controller for one global payload direction.
//!
//! Feed it actual aggregate payload rates for trailing 10 s and 3 s windows,
//! once per second. Apply the returned value as the libtorrent session limit.
//! This is a PoC safety controller, not a proof of a hard cap: queued network
//! data, delayed samples, other peer classes and public topologies can still
//! overshoot. The caller must supply monotonic whole-session counters, keep the
//! controller running for all torrents, and implement fail-safe handling.

use std::io;

#[derive(Debug, Clone)]
pub struct RateGovernor {
    requested_bps: i32,
    engine_bps: i32,
}

impl RateGovernor {
    /// Zero retains libtorrent's meaning of unlimited; negative values are invalid.
    pub fn new(requested_bps: i32) -> io::Result<Self> {
        if requested_bps < 0 { return Err(io::Error::other("rate limit cannot be negative")); }
        let engine_bps = if requested_bps == 0 { 0 } else {
            ((i64::from(requested_bps) * 70 / 100).max(1)) as i32
        };
        Ok(Self { requested_bps, engine_bps })
    }

    pub fn requested_bps(&self) -> i32 { self.requested_bps }
    pub fn engine_bps(&self) -> i32 { self.engine_bps }

    /// Feed measured aggregate payload bytes/sec from trailing 10 s and 3 s.
    /// The slower rise and faster fall are intentional; avoid a zero engine
    /// limit for a finite request because libtorrent interprets zero as unlimited.
    pub fn observe(&mut self, mean_10s_bps: f64, mean_3s_bps: f64) -> io::Result<i32> {
        if !mean_10s_bps.is_finite() || !mean_3s_bps.is_finite()
            || mean_10s_bps < 0.0 || mean_3s_bps < 0.0 {
            return Err(io::Error::other("invalid observed payload rate"));
        }
        if self.requested_bps == 0 { return Ok(0); }
        let target = f64::from(self.requested_bps);
        let up_step = (self.requested_bps / 100).max(1);
        let down_step = (self.requested_bps / 20).max(1);
        if mean_10s_bps > target * 0.88 || mean_3s_bps > target * 1.05 {
            self.engine_bps = self.engine_bps.saturating_sub(down_step).max(1);
        } else if mean_10s_bps < target * 0.80 && mean_3s_bps < target * 0.90 {
            self.engine_bps = self.engine_bps.saturating_add(up_step).min(self.requested_bps);
        }
        Ok(self.engine_bps)
    }
}
