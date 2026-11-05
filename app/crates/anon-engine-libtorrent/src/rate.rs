//! Session-wide rate governor.
//!
//! libtorrent's own `download_rate_limit` overshoots the requested value by
//! about 15 % (measured on loopback in the PoC, T0.9 attempt 1), so the adapter
//! asks the engine for slightly less and corrects once a second from the
//! aggregate payload counters. Ported from `poc/libtorrent/src/rate_governor.rs`.
//!
//! This is a feedback controller, not a hard cap: queued data, delayed samples
//! and other peer classes can still push a short window over the request.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use anon_engine_core::SessionLimits;

/// The engine starts below the request; the gap closes only while the measured
/// average stays under it.
const RAMP_PERCENT: i64 = 70;
/// Enough history for the longest mean plus one sample.
const HISTORY: Duration = Duration::from_secs(12);

#[derive(Debug, Clone)]
pub(crate) struct RateGovernor {
    requested_bps: i32,
    engine_bps: i32,
}

impl RateGovernor {
    /// Zero keeps libtorrent's meaning of unlimited. The value is already
    /// validated at the `SessionLimits` boundary, so it only has to fit `i32`.
    pub(crate) fn new(requested_bps: u32) -> RateGovernor {
        let requested = requested_bps.min(i32::MAX as u32) as i32;
        let engine_bps = if requested == 0 {
            0
        } else {
            ((i64::from(requested) * RAMP_PERCENT / 100).max(1)) as i32
        };
        RateGovernor {
            requested_bps: requested,
            engine_bps,
        }
    }

    pub(crate) fn engine_bps(&self) -> i32 {
        self.engine_bps
    }

    /// Feeds the measured aggregate payload rates for the trailing 10 s and
    /// 3 s windows and returns the limit to hand to the engine.
    ///
    /// The slower rise and faster fall are intentional; a finite request never
    /// becomes zero, because libtorrent reads zero as unlimited.
    pub(crate) fn observe(&mut self, mean_10s_bps: f64, mean_3s_bps: f64) -> i32 {
        if self.requested_bps == 0 {
            return 0;
        }
        let target = f64::from(self.requested_bps);
        let up_step = (self.requested_bps / 100).max(1);
        let down_step = (self.requested_bps / 20).max(1);
        if mean_10s_bps > target * 0.88 || mean_3s_bps > target * 1.05 {
            self.engine_bps = self.engine_bps.saturating_sub(down_step).max(1);
        } else if mean_10s_bps < target * 0.80 && mean_3s_bps < target * 0.90 {
            self.engine_bps = self
                .engine_bps
                .saturating_add(up_step)
                .min(self.requested_bps);
        }
        self.engine_bps
    }
}

/// Whole-session payload totals sampled once a second.
#[derive(Debug, Default)]
pub(crate) struct CounterWindow {
    samples: VecDeque<(Instant, u64)>,
}

impl CounterWindow {
    pub(crate) fn new() -> CounterWindow {
        CounterWindow::default()
    }

    /// Adds one total. A total that went down means a torrent left the session,
    /// so the earlier samples are not comparable and are dropped.
    pub(crate) fn push(&mut self, now: Instant, total: u64) {
        if self.samples.back().is_some_and(|(_, last)| total < *last) {
            self.samples.clear();
        }
        self.samples.push_back((now, total));
        while let Some((at, _)) = self.samples.front() {
            if now.duration_since(*at) > HISTORY {
                self.samples.pop_front();
            } else {
                break;
            }
        }
    }

    /// Mean bytes per second over the trailing `window`; `None` while the
    /// history is too short to be a rate rather than one sample.
    pub(crate) fn mean(&self, now: Instant, window: Duration) -> Option<f64> {
        let (start_at, start_total) = self
            .samples
            .iter()
            .find(|(at, _)| now.duration_since(*at) <= window)
            .copied()?;
        let (end_at, end_total) = self.samples.back().copied()?;
        let elapsed = end_at.duration_since(start_at).as_secs_f64();
        if elapsed < 1.0 {
            return None;
        }
        Some(end_total.saturating_sub(start_total) as f64 / elapsed)
    }
}

/// Both directions together, because one settings apply covers the session.
#[derive(Debug)]
pub(crate) struct LimitController {
    download: RateGovernor,
    upload: RateGovernor,
    applied_download: i32,
    applied_upload: i32,
    down: CounterWindow,
    up: CounterWindow,
}

impl LimitController {
    pub(crate) fn new(limits: SessionLimits) -> LimitController {
        let download = RateGovernor::new(limits.download_bytes_per_sec());
        let upload = RateGovernor::new(limits.upload_bytes_per_sec());
        LimitController {
            applied_download: download.engine_bps(),
            applied_upload: upload.engine_bps(),
            download,
            upload,
            down: CounterWindow::new(),
            up: CounterWindow::new(),
        }
    }

    /// Replaces the requested limits and starts measuring from scratch; the old
    /// samples describe a different target.
    pub(crate) fn reset(&mut self, limits: SessionLimits) {
        *self = LimitController::new(limits);
    }

    pub(crate) fn applied(&self) -> (i32, i32) {
        (self.applied_download, self.applied_upload)
    }

    /// Adds one sample and returns the new engine limits when they changed, so
    /// the caller only touches the session when there is something to apply.
    pub(crate) fn sample(
        &mut self,
        now: Instant,
        download_total: u64,
        upload_total: u64,
    ) -> Option<(i32, i32)> {
        self.down.push(now, download_total);
        self.up.push(now, upload_total);
        let mut changed = false;
        if let (Some(slow), Some(fast)) = (
            self.down.mean(now, Duration::from_secs(10)),
            self.down.mean(now, Duration::from_secs(3)),
        ) {
            let next = self.download.observe(slow, fast);
            if next != self.applied_download {
                self.applied_download = next;
                changed = true;
            }
        }
        if let (Some(slow), Some(fast)) = (
            self.up.mean(now, Duration::from_secs(10)),
            self.up.mean(now, Duration::from_secs(3)),
        ) {
            let next = self.upload.observe(slow, fast);
            if next != self.applied_upload {
                self.applied_upload = next;
                changed = true;
            }
        }
        changed.then_some((self.applied_download, self.applied_upload))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits(download: i64, upload: i64) -> SessionLimits {
        SessionLimits::new(download, upload).expect("valid limits")
    }

    #[test]
    fn a_finite_limit_starts_below_the_request() {
        let governor = RateGovernor::new(262_144);
        assert_eq!(governor.engine_bps(), 183_500);
    }

    #[test]
    fn zero_stays_unlimited() {
        let mut governor = RateGovernor::new(0);
        assert_eq!(governor.engine_bps(), 0);
        assert_eq!(governor.observe(0.0, 0.0), 0);
    }

    #[test]
    fn overshoot_lowers_the_limit_and_undershoot_raises_it_back() {
        let mut governor = RateGovernor::new(262_144);
        let start = governor.engine_bps();
        let lowered = governor.observe(300_000.0, 300_000.0);
        assert!(lowered < start, "an overshoot must lower the limit");
        let raised = governor.observe(100_000.0, 100_000.0);
        assert!(raised > lowered, "an undershoot must raise the limit");
        assert!(
            raised <= 262_144_i32,
            "the controller must never ask for more than requested"
        );
    }

    #[test]
    fn a_counter_window_reports_the_mean_rate() {
        let start = Instant::now();
        let mut window = CounterWindow::new();
        window.push(start, 0);
        window.push(start + Duration::from_secs(1), 1000);
        window.push(start + Duration::from_secs(2), 2000);
        let mean = window
            .mean(start + Duration::from_secs(2), Duration::from_secs(10))
            .expect("two seconds are enough");
        assert!((mean - 1000.0).abs() < 1.0, "unexpected mean: {mean}");
        assert!(
            window
                .mean(start + Duration::from_secs(2), Duration::from_secs(10))
                .is_some_and(|value| value > 0.0)
        );
    }

    #[test]
    fn a_window_needs_more_than_one_sample() {
        let start = Instant::now();
        let mut window = CounterWindow::new();
        window.push(start, 100);
        assert!(
            window.mean(start, Duration::from_secs(10)).is_none(),
            "one sample is not a rate"
        );
    }

    #[test]
    fn a_falling_total_resets_the_history() {
        let start = Instant::now();
        let mut window = CounterWindow::new();
        window.push(start, 0);
        window.push(start + Duration::from_secs(1), 1000);
        window.push(start + Duration::from_secs(2), 10);
        assert!(
            window
                .mean(start + Duration::from_secs(2), Duration::from_secs(10))
                .is_none(),
            "a removed torrent must not turn into a negative rate"
        );
    }
    #[test]
    fn the_controller_only_reports_a_change() {
        let start = Instant::now();
        let mut controller = LimitController::new(limits(262_144, 0));
        assert_eq!(controller.applied(), (183_500, 0));
        assert_eq!(
            controller.sample(start, 0, 0),
            None,
            "one sample is not a rate"
        );

        // A steady 100 kB/s is far below the request, so the limit rises one
        // percent per second until it reaches it and then stops changing.
        for second in 1..=40_u64 {
            let _ = controller.sample(start + Duration::from_secs(second), second * 100_000, 0);
        }
        assert_eq!(
            controller.applied(),
            (262_144, 0),
            "an undershoot must converge on the request"
        );
        assert_eq!(
            controller.sample(start + Duration::from_secs(41), 41 * 100_000, 0),
            None,
            "a converged controller stops reporting changes"
        );
    }

    #[test]
    fn resetting_to_unlimited_clears_both_directions() {
        let mut controller = LimitController::new(limits(262_144, 262_144));
        controller.reset(SessionLimits::unlimited());
        assert_eq!(controller.applied(), (0, 0));
    }
}
