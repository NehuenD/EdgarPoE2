//! The speedrun timer.
//!
//! A stopwatch with automatic zone splits, PB tracking, and signed deltas:
//! start/stop/split/finish/reset from hotkeys, the in-game Dock, or the Campaign
//! page, rendered inside the click-through composite HUD overlay. Zone changes
//! from the game's `Client.txt` arrive through the engine and become named
//! splits; views render from a [`Snapshot`] cloned out of the lock, so they
//! never hold the timer while drawing.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// One named zone split, handed back to whoever asked for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Split {
    /// The zone name, exactly as it was passed in.
    pub zone: String,
    /// Total run time when the split was taken.
    pub at: Duration,
    /// How this zone's segment compares with the previous split of the same zone
    /// name in this run: `Some(Duration::ZERO)` means same speed or faster (a
    /// `Duration` cannot be negative), `Some(t)` means `t` slower, and `None`
    /// means this is the zone's first split of the run.
    pub delta: Option<Duration>,
}

/// One display row derived from a [`Snapshot`], pairing cumulative and segment
/// times with the matching PB visit for signed ahead/behind deltas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitRow {
    pub zone: String,
    pub segment: Duration,
    pub total: Duration,
    pub pb_segment: Option<Duration>,
    pub pb_total: Option<Duration>,
    /// Signed difference in milliseconds against PB cumulative time (`total - pb_total`).
    /// Negative means ahead of PB; positive means behind PB.
    pub delta_ms: Option<i64>,
}

/// Everything the overlay and control UI need, cloned out of the lock in one trip.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub running: bool,
    pub started: bool,
    pub finished: bool,
    pub new_pb: bool,
    /// Total run time so far, including the segment still in progress.
    pub total: Duration,
    /// `(zone, segment)` in split order, where a segment is the time from the
    /// previous split (or the start of the run) to this one. A zone visited
    /// twice appears twice; the segments are per-visit, not per-zone totals.
    pub splits: Vec<(String, Duration)>,
    /// The best finished run, if there is one.
    pub best: Option<Duration>,
    /// The delta of the most recent [`Timer::split_on`] against an earlier visit
    /// to the same zone in this run; `None` before the first repeat.
    pub last_delta: Option<Duration>,
    /// Signed delta in milliseconds against the prior PB when the run finished.
    pub last_finish_delta_ms: Option<i64>,
    /// The best run's splits, so a split list can be compared without a second
    /// lock. Empty until a best run is finished or restored.
    pub best_splits: Vec<(String, Duration)>,
    /// Monotonic counter incremented on every timer state mutation.
    pub version: u64,
    /// Monotonic counter incremented whenever the persisted PB record changes.
    pub best_version: u64,
}

impl Snapshot {
    /// Build per-split display rows paired with the matching k-th visit in `best_splits`.
    pub fn split_rows(&self) -> Vec<SplitRow> {
        let mut pb_totals: HashMap<(String, usize), (Duration, Duration)> = HashMap::new();
        let mut pb_counts: HashMap<String, usize> = HashMap::new();
        let mut pb_acc = Duration::ZERO;
        for (zone, seg) in &self.best_splits {
            pb_acc += *seg;
            let visit = {
                let entry = pb_counts.entry(zone.clone()).or_insert(0);
                let current = *entry;
                *entry += 1;
                current
            };
            pb_totals.insert((zone.clone(), visit), (*seg, pb_acc));
        }

        let mut cur_counts: HashMap<String, usize> = HashMap::new();
        let mut cur_acc = Duration::ZERO;
        let mut rows = Vec::with_capacity(self.splits.len());
        for (zone, seg) in &self.splits {
            cur_acc += *seg;
            let visit = {
                let entry = cur_counts.entry(zone.clone()).or_insert(0);
                let current = *entry;
                *entry += 1;
                current
            };
            let matched = pb_totals.get(&(zone.clone(), visit)).copied();
            let delta_ms = matched.map(|(_, pb_total)| signed_ms(cur_acc, pb_total));
            rows.push(SplitRow {
                zone: zone.clone(),
                segment: *seg,
                total: cur_acc,
                pb_segment: matched.map(|(s, _)| s),
                pb_total: matched.map(|(_, t)| t),
                delta_ms,
            });
        }
        rows
    }

    /// The live signed delta against PB in milliseconds, if available.
    ///
    /// The last split that has a PB counterpart decides the delta — exactly the last
    /// `Some` row of [`Snapshot::split_rows`], but computed without building rows.
    pub fn live_pb_delta_ms(&self) -> Option<i64> {
        if self.finished {
            return self.last_finish_delta_ms;
        }
        if self.splits.is_empty() || self.best_splits.is_empty() {
            return None;
        }

        // The PB cumulative time at the k-th visit of each zone. Keys borrow the zone
        // names, so this walk allocates no per-split Strings.
        let mut pb_visits: HashMap<&str, usize> = HashMap::new();
        let mut pb_total_at: HashMap<(&str, usize), Duration> = HashMap::new();
        let mut pb_total = Duration::ZERO;
        for (zone, segment) in &self.best_splits {
            pb_total += *segment;
            let visit = {
                let entry = pb_visits.entry(zone.as_str()).or_insert(0);
                let current = *entry;
                *entry += 1;
                current
            };
            pb_total_at.insert((zone.as_str(), visit), pb_total);
        }

        let mut visits: HashMap<&str, usize> = HashMap::new();
        let mut total = Duration::ZERO;
        let mut delta = None;
        for (zone, segment) in &self.splits {
            total += *segment;
            let visit = {
                let entry = visits.entry(zone.as_str()).or_insert(0);
                let current = *entry;
                *entry += 1;
                current
            };
            if let Some(pb) = pb_total_at.get(&(zone.as_str(), visit)) {
                delta = Some(signed_ms(total, *pb));
            }
        }
        delta
    }
}

#[derive(Debug, Default)]
pub struct Timer {
    running_since: Option<Instant>,
    accumulated: Duration,
    /// Set by the first start and cleared by `reset`. `finish` needs it to tell
    /// "never started" from "started and stopped", which the clock alone cannot.
    started: bool,
    finished: bool,
    new_pb: bool,
    /// `(zone, segment)` for this run, appended by `split_on`.
    splits: Vec<(String, Duration)>,
    /// Run time at the previous split, or at `reset`; the next segment starts
    /// here, so segments add up to the total.
    last_split_at: Duration,
    /// The best finished run's total and splits. A record, not part of the run
    /// in progress, so it survives `reset`.
    best: Option<Duration>,
    best_splits: Vec<(String, Duration)>,
    last_delta: Option<Duration>,
    last_finish_delta_ms: Option<i64>,
    version: u64,
    best_version: u64,
}

impl Timer {
    pub fn is_running(&self) -> bool {
        self.running_since.is_some()
    }

    pub fn is_started(&self) -> bool {
        self.started
    }

    pub fn is_new_pb(&self) -> bool {
        self.new_pb
    }

    #[cfg(test)]
    pub fn is_finished(&self) -> bool {
        self.finished
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn best_version(&self) -> u64 {
        self.best_version
    }

    pub fn elapsed(&self) -> Duration {
        match self.running_since {
            Some(start) => self.accumulated + start.elapsed(),
            None => self.accumulated,
        }
    }

    /// Start if not already running. Returns `true` if the clock transitioned to running.
    pub fn start(&mut self) -> bool {
        if self.running_since.is_some() {
            return false;
        }
        self.running_since = Some(Instant::now());
        self.started = true;
        self.finished = false;
        self.new_pb = false;
        self.last_finish_delta_ms = None;
        self.version = self.version.wrapping_add(1);
        true
    }

    /// Start a fresh run from zero, discarding the previous run's splits.
    ///
    /// [`Timer::start`] resumes: it keeps the accumulated clock, which is what the
    /// pause/resume button needs. [`Timer::finish`] deliberately leaves the finished
    /// run's data on screen, so pressing Start again has to begin a new attempt — this
    /// is that entry point. The best run is a record, so it survives.
    ///
    /// Returns `true` if the clock transitioned to running, like [`Timer::start`].
    pub fn start_new_run(&mut self) -> bool {
        self.reset();
        self.start()
    }

    /// Start if stopped, stop if running.
    ///
    /// A finished run is deliberately left on screen, so starting again begins a *new*
    /// attempt ([`Timer::start_new_run`]) rather than resuming the finished clock.
    pub fn toggle(&mut self) {
        if self.running_since.is_none() && self.finished {
            self.start_new_run();
            return;
        }
        match self.running_since.take() {
            Some(start) => {
                self.accumulated += start.elapsed();
                self.version = self.version.wrapping_add(1);
            }
            None => {
                self.running_since = Some(Instant::now());
                self.started = true;
                self.finished = false;
                self.new_pb = false;
                self.last_finish_delta_ms = None;
                self.version = self.version.wrapping_add(1);
            }
        }
    }

    /// Start a fresh run. The best run is a record, so it survives a reset.
    pub fn reset(&mut self) {
        self.running_since = None;
        self.accumulated = Duration::ZERO;
        self.started = false;
        self.finished = false;
        self.new_pb = false;
        self.splits.clear();
        self.last_split_at = Duration::ZERO;
        self.last_delta = None;
        self.last_finish_delta_ms = None;
        self.version = self.version.wrapping_add(1);
    }

    /// Clear the saved Personal Best and its splits.
    pub fn clear_best(&mut self) {
        if self.best.is_some() || !self.best_splits.is_empty() {
            self.best = None;
            self.best_splits.clear();
            self.new_pb = false;
            self.last_finish_delta_ms = None;
            self.version = self.version.wrapping_add(1);
            self.best_version = self.best_version.wrapping_add(1);
        }
    }

    /// Take an unnamed split: stop the current segment and immediately continue
    /// timing. The segment is ended but not recorded, because it has no name.
    ///
    /// Returns the total elapsed time at the split.
    #[allow(dead_code)] // covered by tests; named splits go through `split_on`
    pub fn split(&mut self) -> Duration {
        let total = self.elapsed();
        if self.running_since.is_some() {
            self.accumulated = total;
            self.running_since = Some(Instant::now());
            self.last_split_at = total;
            self.version = self.version.wrapping_add(1);
        }
        total
    }

    /// Split the run on a zone, keeping the total running.
    ///
    /// The segment just ended is recorded against `zone`; the next segment starts
    /// now, so segments add up to the total. When this run already has a split
    /// under exactly the same zone name, the returned delta compares the two
    /// segments (most recent earlier one wins). Repeated zone names are kept as
    /// separate entries.
    ///
    /// A split before the first start, or while the clock is stopped, is not a
    /// split: it returns `None` and changes nothing.
    pub fn split_on(&mut self, zone: &str) -> Option<Split> {
        if !self.started || !self.is_running() {
            return None;
        }

        let at = self.elapsed();
        let segment = at.saturating_sub(self.last_split_at);
        let delta = self
            .splits
            .iter()
            .rev()
            .find(|(name, _)| name.as_str() == zone)
            .map(|(_, previous)| segment.saturating_sub(*previous));

        // Stop this segment and start the next one, exactly like `split`.
        self.accumulated = at;
        self.running_since = Some(Instant::now());
        self.last_split_at = at;

        self.splits.push((zone.to_string(), segment));
        self.last_delta = delta;
        self.version = self.version.wrapping_add(1);

        Some(Split {
            zone: zone.to_string(),
            at,
            delta,
        })
    }

    /// Stop the clock and report the run's total.
    ///
    /// `None` means the run was never started, so there is nothing to finish.
    /// Calling it again on a finished run returns the same total rather than
    /// growing it. A total better than the current best replaces the best and
    /// the splits recorded beside it, so saving after every run keeps the best
    /// run's own splits.
    pub fn finish(&mut self) -> Option<Duration> {
        if !self.started {
            return None;
        }
        if self.finished {
            return Some(self.elapsed());
        }

        let total = self.elapsed();
        if self.running_since.is_some() {
            self.accumulated = total;
            self.running_since = None;
        }

        let prev_best = self.best;
        self.last_finish_delta_ms = prev_best.map(|best| {
            let cur_ms = millis(total).min(i64::MAX as u64) as i64;
            let best_ms = millis(best).min(i64::MAX as u64) as i64;
            cur_ms.saturating_sub(best_ms)
        });

        let improved = match prev_best {
            Some(best) => total < best,
            None => true,
        };
        if improved {
            self.best = Some(total);
            self.best_splits = self.splits.clone();
            self.new_pb = true;
            self.best_version = self.best_version.wrapping_add(1);
        } else {
            self.new_pb = false;
        }

        self.finished = true;
        self.version = self.version.wrapping_add(1);
        Some(total)
    }

    /// Finish the run, closing any trailing in-progress segment under `final_zone`
    /// when a zone label is provided and unsplit time remains.
    pub fn finish_run(&mut self, final_zone: Option<&str>) -> Option<Duration> {
        if !self.started {
            return None;
        }
        if self.finished {
            return Some(self.elapsed());
        }
        if let Some(zone) = final_zone.map(str::trim).filter(|z| !z.is_empty()) {
            let at = self.elapsed();
            if at > self.last_split_at {
                let segment = at.saturating_sub(self.last_split_at);
                self.last_delta = self
                    .splits
                    .iter()
                    .rev()
                    .find(|(name, _)| name.as_str() == zone)
                    .map(|(_, previous)| segment.saturating_sub(*previous));
                self.last_split_at = at;
                self.splits.push((zone.to_string(), segment));
            }
        }
        self.finish()
    }

    /// The state the overlay renders, cloned so the lock is released at once.
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            running: self.is_running(),
            started: self.started,
            finished: self.finished,
            new_pb: self.new_pb,
            total: self.elapsed(),
            splits: self.splits.clone(),
            best: self.best,
            last_delta: self.last_delta,
            last_finish_delta_ms: self.last_finish_delta_ms,
            best_splits: self.best_splits.clone(),
            version: self.version,
            best_version: self.best_version,
        }
    }

    /// Load a saved best run. Authoritative: it replaces whatever was in memory,
    /// including the "no best yet" state.
    pub fn restore_best(&mut self, best_ms: Option<u64>, splits: &[(String, u64)]) {
        self.best = best_ms.map(Duration::from_millis);
        self.best_splits = splits
            .iter()
            .map(|(zone, ms)| (zone.clone(), Duration::from_millis(*ms)))
            .collect();
        self.version = self.version.wrapping_add(1);
    }
}

/// Milliseconds, saturating rather than wrapping for a run that is absurdly long.
fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// `cur - pb` in milliseconds, saturating on conversion and on the subtraction.
fn signed_ms(cur: Duration, pb: Duration) -> i64 {
    let cur_ms = millis(cur).min(i64::MAX as u64) as i64;
    let pb_ms = millis(pb).min(i64::MAX as u64) as i64;
    cur_ms.saturating_sub(pb_ms)
}

/// Shared with hotkeys, the engine (writers), and the overlays/UI (readers).
#[derive(Clone, Default)]
pub struct Shared(Arc<Mutex<Timer>>);

impl Shared {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with<R>(&self, f: impl FnOnce(&Timer) -> R) -> R {
        let guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        f(&guard)
    }

    pub fn update(&self, f: impl FnOnce(&mut Timer)) {
        let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut guard);
    }

    pub fn best_version(&self) -> u64 {
        self.with(Timer::best_version)
    }

    /// One trip through the lock for the whole overlay.
    pub fn snapshot(&self) -> Snapshot {
        self.with(Timer::snapshot)
    }

    /// The best run's total in milliseconds, for `SpeedrunState::best_ms`.
    /// `None` until a run has been finished (or a save restored).
    pub fn publish_best(&self) -> Option<u64> {
        self.with(|timer| timer.best.map(millis))
    }

    /// The best run's per-zone splits in milliseconds, for
    /// `SpeedrunState::splits`. Always the splits that belong to
    /// [`Shared::publish_best`], not the run in progress.
    pub fn publish_best_splits(&self) -> Vec<(String, u64)> {
        self.with(|timer| {
            timer
                .best_splits
                .iter()
                .map(|(zone, segment)| (zone.clone(), millis(*segment)))
                .collect()
        })
    }

    /// Load a saved best run through the shared timer.
    pub fn restore_best(&self, best_ms: Option<u64>, splits: &[(String, u64)]) {
        self.update(|timer| timer.restore_best(best_ms, splits));
    }
}

/// The digits both clock formats share: `(hours, minutes, seconds, tenths)`.
///
/// Tenths are truncated, never rounded, so a value just under a boundary cannot
/// render as `00:60.0` or `59:60.0` and the overlay's digit count is stable.
fn fields(duration: Duration) -> (u128, u128, u128, u128) {
    let tenths = duration.as_millis() / 100;
    (
        tenths / 36_000,
        (tenths / 600) % 60,
        (tenths / 10) % 60,
        tenths % 10,
    )
}

/// `mm:ss.d`, or `h:mm:ss.d` once an hour is reached.
pub fn format_clock(duration: Duration) -> String {
    let (hours, minutes, seconds, tenths) = fields(duration);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}.{tenths}")
    } else {
        format!("{minutes:02}:{seconds:02}.{tenths}")
    }
}

/// `+0:03.4` for a delay, `-0:01.2` for a gain: an explicit sign, minutes without
/// a leading zero, and `h:mm:ss.d` past an hour.
///
/// `Duration` is unsigned, so [`format_delta`] always shows `+`; a delta that can
/// be negative goes through [`format_delta_signed`].
#[allow(dead_code)] // covered by tests; signed PB deltas use `format_delta_signed`
pub fn format_delta(delta: Duration) -> String {
    format!("+{}", delta_digits(delta))
}

/// [`format_delta`] for a delta that may be negative, in milliseconds.
pub fn format_delta_signed(ms: i64) -> String {
    let sign = if ms < 0 { '-' } else { '+' };
    format!(
        "{sign}{}",
        delta_digits(Duration::from_millis(ms.unsigned_abs()))
    )
}

fn delta_digits(duration: Duration) -> String {
    let (hours, minutes, seconds, tenths) = fields(duration);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}.{tenths}")
    } else {
        format!("{minutes}:{seconds:02}.{tenths}")
    }
}

/// `mm:ss.d`, or `h:mm:ss.d` past an hour.
///
/// Kept because the app and the overlay already call it; it is [`format_clock`]
/// under an older name.
pub fn format(elapsed: Duration) -> String {
    format_clock(elapsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fresh_timer_is_zero_and_stopped() {
        let t = Timer::default();
        assert!(!t.is_running());
        assert_eq!(t.elapsed(), Duration::ZERO);
    }

    #[test]
    fn toggle_starts_then_stops_accumulating() {
        let mut t = Timer::default();
        t.toggle();
        assert!(t.is_running());
        std::thread::sleep(Duration::from_millis(15));
        t.toggle();
        assert!(!t.is_running());
        let stopped = t.elapsed();
        assert!(stopped >= Duration::from_millis(10), "got {stopped:?}");
        // Stopped time must not grow.
        std::thread::sleep(Duration::from_millis(10));
        assert_eq!(t.elapsed(), stopped);
    }

    #[test]
    fn reset_clears_everything() {
        let mut t = Timer::default();
        t.toggle();
        std::thread::sleep(Duration::from_millis(10));
        t.reset();
        assert!(!t.is_running());
        assert_eq!(t.elapsed(), Duration::ZERO);
    }

    #[test]
    fn split_keeps_timing() {
        let mut t = Timer::default();
        t.toggle();
        std::thread::sleep(Duration::from_millis(10));
        let at_split = t.split();
        assert!(t.is_running(), "a split continues the run");
        assert!(at_split >= Duration::from_millis(5));
        assert!(t.elapsed() >= at_split);
    }

    #[test]
    fn formatting_covers_seconds_minutes_hours() {
        assert_eq!(format(Duration::from_millis(1500)), "00:01.5");
        assert_eq!(format(Duration::from_secs(65)), "01:05.0");
        assert_eq!(format(Duration::from_secs(3725)), "1:02:05.0");
        assert_eq!(format(Duration::ZERO), "00:00.0");
    }

    #[test]
    fn shared_is_usable_from_two_handles() {
        let a = Shared::new();
        let b = a.clone();
        a.update(|t| t.toggle());
        assert!(b.with(|t| t.is_running()));
        b.update(|t| t.reset());
        assert!(!a.with(|t| t.is_running()));
    }

    // ------------------------------------------------------------ named splits

    #[test]
    fn split_on_records_the_zone_and_keeps_timing() {
        let mut t = Timer::default();
        t.toggle();
        std::thread::sleep(Duration::from_millis(8));

        let split = t.split_on("The Riverbank").expect("a running timer splits");
        assert_eq!(split.zone, "The Riverbank");
        assert_eq!(
            split.delta, None,
            "the zone's first split has no comparison"
        );
        assert!(split.at >= Duration::from_millis(5), "got {:?}", split.at);
        assert!(t.is_running(), "a split continues the run");

        let snapshot = t.snapshot();
        assert_eq!(
            snapshot.splits,
            vec![("The Riverbank".to_string(), split.at)],
            "the first segment is the whole run so far"
        );
        assert!(t.elapsed() >= split.at, "the clock kept going");
    }

    #[test]
    fn a_repeated_zone_keeps_both_segments_and_reports_a_delta() {
        let mut t = Timer::default();
        t.toggle();
        std::thread::sleep(Duration::from_millis(6));

        let first = t.split_on("Clearfell Encampment").unwrap();
        let other = t.split_on("Clearfell").unwrap();
        assert_eq!(other.delta, None, "a zone seen once has nothing to compare");
        std::thread::sleep(Duration::from_millis(6));

        let second = t.split_on("Clearfell Encampment").unwrap();
        let snapshot = t.snapshot();
        assert_eq!(snapshot.splits.len(), 3, "both visits are kept");
        assert_eq!(snapshot.splits[0].0, "Clearfell Encampment");
        assert_eq!(snapshot.splits[1].0, "Clearfell");
        assert_eq!(snapshot.splits[2].0, "Clearfell Encampment");

        // The delta is this segment minus the earlier same-zone segment.
        let earlier = snapshot.splits[0].1;
        let current = snapshot.splits[2].1;
        assert_eq!(second.delta, Some(current.saturating_sub(earlier)));
        assert_eq!(snapshot.last_delta, second.delta);
        assert!(first.at < second.at, "the total runs across segments");

        let summed: Duration = snapshot.splits.iter().map(|(_, at)| *at).sum();
        assert!(
            summed <= snapshot.total,
            "segments add up to no more than the total"
        );
    }

    #[test]
    fn splitting_while_stopped_returns_none_and_changes_nothing() {
        let mut t = Timer::default();
        assert_eq!(t.split_on("Mud Flats"), None, "never started");

        t.toggle();
        std::thread::sleep(Duration::from_millis(6));
        t.toggle();
        let stopped = t.snapshot();
        assert_eq!(
            t.split_on("Mud Flats"),
            None,
            "a stopped clock cannot split"
        );
        assert_eq!(t.snapshot(), stopped, "a refused split changes nothing");

        // Toggling back on does not retroactively record the refused split.
        t.toggle();
        assert!(t.split_on("Mud Flats").is_some());
        assert_eq!(t.snapshot().splits.len(), 1);
    }

    // -------------------------------------------------------------- best runs

    #[test]
    fn finish_stops_and_returns_the_total() {
        let mut t = Timer::default();
        assert_eq!(
            t.finish(),
            None,
            "there is nothing to finish before a start"
        );

        t.toggle();
        std::thread::sleep(Duration::from_millis(8));
        let total = t.finish().expect("a started run finishes");
        assert!(!t.is_running(), "finish stops the clock");
        assert!(total >= Duration::from_millis(5), "got {total:?}");
        assert_eq!(t.elapsed(), total, "a finished clock does not grow");
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(t.elapsed(), total);
        assert_eq!(
            t.finish(),
            Some(total),
            "finishing twice is not a new total"
        );
    }

    #[test]
    fn best_survives_through_shared_publish_and_restore() {
        let a = Shared::new();
        assert_eq!(a.publish_best(), None, "no run has finished yet");
        assert!(a.publish_best_splits().is_empty());

        a.update(|t| {
            t.toggle();
            std::thread::sleep(Duration::from_millis(6));
            let _ = t.split_on("Ogham Farmland");
        });
        let mut finished = None;
        a.update(|t| finished = t.finish());
        let total = finished.expect("a started run finishes");

        let best_ms = a.publish_best().expect("a finished run publishes a best");
        assert_eq!(best_ms, millis(total));
        let splits_ms = a.publish_best_splits();
        assert_eq!(splits_ms.len(), 1);
        assert_eq!(splits_ms[0].0, "Ogham Farmland");

        // A fresh shared timer loads what the app would have saved.
        let b = Shared::new();
        b.restore_best(Some(best_ms), &splits_ms);
        assert_eq!(b.publish_best(), Some(best_ms));
        let snapshot = b.snapshot();
        assert_eq!(snapshot.best, Some(Duration::from_millis(best_ms)));
        assert_eq!(
            snapshot.best_splits,
            vec![(
                "Ogham Farmland".to_string(),
                Duration::from_millis(splits_ms[0].1)
            )]
        );
        assert!(!snapshot.running, "restoring a best does not start a clock");

        // Restoring "no best" clears the record rather than keeping it.
        b.restore_best(None, &[]);
        assert_eq!(b.publish_best(), None);
        assert!(b.snapshot().best_splits.is_empty());
    }

    #[test]
    fn a_faster_finish_keeps_the_better_best() {
        let mut t = Timer::default();

        t.toggle();
        std::thread::sleep(Duration::from_millis(15));
        let slow = t.finish().expect("a started run finishes");
        assert_eq!(t.snapshot().best, Some(slow), "the first run sets the best");

        t.reset();
        assert_eq!(t.snapshot().best, Some(slow), "the record survives a reset");
        t.toggle();
        let fast = t.finish().expect("a started run finishes");
        assert!(
            fast < slow,
            "an instant run is faster: {fast:?} vs {slow:?}"
        );
        assert_eq!(t.snapshot().best, Some(fast), "a faster run takes the best");

        t.reset();
        t.toggle();
        std::thread::sleep(Duration::from_millis(15));
        let slower = t.finish().expect("a started run finishes");
        assert!(slower > fast, "the third run is slower: {slower:?}");
        assert_eq!(
            t.snapshot().best,
            Some(fast),
            "a slower run must not overwrite the best"
        );
    }

    // --------------------------------------------------------------- snapshots

    #[test]
    fn snapshot_reflects_running_then_paused() {
        let mut t = Timer::default();
        let idle = t.snapshot();
        assert!(!idle.running);
        assert_eq!(idle.total, Duration::ZERO);
        assert!(idle.splits.is_empty());
        assert_eq!(idle.best, None);
        assert_eq!(idle.last_delta, None);

        t.toggle();
        std::thread::sleep(Duration::from_millis(6));
        let running = t.snapshot();
        assert!(running.running);
        assert!(
            running.total >= Duration::from_millis(4),
            "got {:?}",
            running.total
        );

        t.toggle();
        let paused = t.snapshot();
        assert!(!paused.running);
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(
            t.snapshot().total,
            paused.total,
            "a paused snapshot stops growing"
        );
    }

    // ------------------------------------------------------------- formatting

    #[test]
    fn clock_formatting_keeps_its_digit_count_at_the_boundaries() {
        assert_eq!(format_clock(Duration::ZERO), "00:00.0");
        assert_eq!(format_clock(Duration::from_millis(999)), "00:00.9");
        assert_eq!(
            format_clock(Duration::from_millis(59_950)),
            "00:59.9",
            "truncated, never rounded into 00:60.0"
        );
        assert_eq!(format_clock(Duration::from_secs(65)), "01:05.0");
        assert_eq!(format_clock(Duration::from_secs(3_599)), "59:59.0");
        assert_eq!(format_clock(Duration::from_secs(3_600)), "1:00:00.0");
        assert_eq!(format_clock(Duration::from_secs(3_725)), "1:02:05.0");
        assert_eq!(format_clock(Duration::from_secs(36_000)), "10:00:00.0");
        // The overlay's existing entry point renders the same digits.
        assert_eq!(
            format(Duration::from_millis(59_950)),
            format_clock(Duration::from_millis(59_950))
        );
    }

    #[test]
    fn delta_formatting_carries_an_explicit_sign() {
        assert_eq!(format_delta(Duration::ZERO), "+0:00.0");
        assert_eq!(format_delta(Duration::from_millis(3_400)), "+0:03.4");
        assert_eq!(format_delta(Duration::from_secs(59)), "+0:59.0");
        assert_eq!(format_delta(Duration::from_secs(65)), "+1:05.0");
        assert_eq!(format_delta(Duration::from_secs(3_725)), "+1:02:05.0");
        assert_eq!(format_delta_signed(3_400), "+0:03.4");
        assert_eq!(format_delta_signed(-1_200), "-0:01.2");
        assert_eq!(format_delta_signed(0), "+0:00.0");
        assert_eq!(format_delta_signed(-3_725_000), "-1:02:05.0");
        assert_eq!(format_delta_signed(59_950), "+0:59.9");
    }

    #[test]
    fn start_is_idempotent_and_tracks_started_finished_states() {
        let mut t = Timer::default();
        assert!(!t.is_started());
        assert!(!t.is_finished());
        assert!(t.start(), "first start transitions to running");
        assert!(!t.start(), "second start is a no-op");
        assert!(t.is_running());
        assert!(t.is_started());
        assert!(!t.is_finished());

        let total = t.finish().expect("started run finishes");
        assert!(t.is_finished());
        assert!(!t.is_running());
        assert_eq!(t.snapshot().new_pb, true);
        assert_eq!(t.snapshot().best, Some(total));
        assert_eq!(t.snapshot().last_finish_delta_ms, None);
    }

    #[test]
    fn toggle_after_a_finish_starts_a_new_run() {
        let mut t = Timer::default();
        t.start();
        std::thread::sleep(Duration::from_millis(8));
        assert!(t.split_on("The Riverbank").is_some());
        let total = t.finish().expect("the run finishes");
        assert!(total > Duration::ZERO);

        // Start (the F7 chord and the page button both land here) must not resume the
        // finished clock: the finished run stays on screen, so this begins a new attempt.
        t.toggle();
        assert!(t.is_running(), "start after a finish runs the next attempt");
        assert!(!t.is_finished());
        assert!(t.elapsed() < total / 2, "the new attempt starts from zero");
        assert!(t.snapshot().splits.is_empty(), "the old splits are gone");
        assert_eq!(t.best, Some(total), "the record survives");
    }

    #[test]
    fn start_new_run_discards_the_finished_run() {
        let mut t = Timer::default();
        t.start();
        std::thread::sleep(Duration::from_millis(8));
        assert!(t.split_on("The Riverbank").is_some());
        let previous = t.finish().expect("the first run finishes");
        assert!(t.is_finished(), "the finished run stays on screen");
        assert_eq!(t.snapshot().splits.len(), 1);

        assert!(t.start_new_run(), "a finished timer starts a new run");
        let fresh = t.snapshot();
        assert!(fresh.running);
        assert!(!fresh.finished);
        assert!(fresh.splits.is_empty(), "the old run's splits are gone");
        assert!(
            fresh.total < previous,
            "the new run counts from zero: {:?} vs {:?}",
            fresh.total,
            previous
        );
        assert_eq!(
            t.snapshot().best,
            Some(previous),
            "the record survives starting a new run"
        );
    }

    #[test]
    fn split_rows_compute_cumulative_times_and_signed_pb_deltas() {
        let mut t = Timer::default();
        t.restore_best(
            Some(5_000),
            &[
                ("Clearfell Encampment".to_string(), 2_000),
                ("Clearfell".to_string(), 3_000),
            ],
        );

        let snap = Snapshot {
            running: true,
            started: true,
            total: Duration::from_millis(4_500),
            splits: vec![
                ("Clearfell Encampment".to_string(), Duration::from_millis(1_500)),
                ("Clearfell".to_string(), Duration::from_millis(3_000)),
            ],
            best: t.snapshot().best,
            best_splits: t.snapshot().best_splits,
            ..Default::default()
        };

        let rows = snap.split_rows();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].total, Duration::from_millis(1_500));
        assert_eq!(rows[0].pb_total, Some(Duration::from_millis(2_000)));
        assert_eq!(rows[0].delta_ms, Some(-500), "500ms ahead of PB");

        assert_eq!(rows[1].total, Duration::from_millis(4_500));
        assert_eq!(rows[1].pb_total, Some(Duration::from_millis(5_000)));
        assert_eq!(rows[1].delta_ms, Some(-500), "cumulative 500ms ahead of PB");
        assert_eq!(snap.live_pb_delta_ms(), Some(-500));
    }

    #[test]
    fn live_pb_delta_matches_the_last_split_row_it_replaces() {
        // The newest split is a zone the PB never visited, so the live delta must come
        // from the most recent _matching_ split, not from the newest row.
        let snap = Snapshot {
            running: true,
            started: true,
            splits: vec![
                ("Clearfell Encampment".to_string(), Duration::from_millis(1_500)),
                ("Clearfell".to_string(), Duration::from_millis(3_000)),
                ("Mud Flats".to_string(), Duration::from_millis(500)),
            ],
            best_splits: vec![
                ("Clearfell Encampment".to_string(), Duration::from_millis(2_000)),
                ("Clearfell".to_string(), Duration::from_millis(3_000)),
            ],
            ..Default::default()
        };
        let last_row_delta = snap
            .split_rows()
            .into_iter()
            .rev()
            .find_map(|row| row.delta_ms);
        assert_eq!(last_row_delta, Some(-500), "500ms ahead at the Clearfell split");
        assert_eq!(snap.live_pb_delta_ms(), last_row_delta);
    }

    #[test]
    fn live_pb_delta_pairs_a_repeated_zone_by_visit() {
        let snap = Snapshot {
            running: true,
            started: true,
            splits: vec![
                ("The Riverbank".to_string(), Duration::from_secs(10)),
                ("The Riverbank".to_string(), Duration::from_secs(12)),
            ],
            best_splits: vec![
                ("The Riverbank".to_string(), Duration::from_secs(9)),
                ("The Riverbank".to_string(), Duration::from_secs(11)),
            ],
            ..Default::default()
        };
        // 10 s then 22 s of run against 9 s then 20 s of PB: the second visit decides.
        assert_eq!(snap.live_pb_delta_ms(), Some(2_000));
    }

    #[test]
    fn finish_run_records_trailing_zone_and_clear_best_resets_record() {
        let mut t = Timer::default();
        let initial_best_ver = t.best_version();
        t.start();
        std::thread::sleep(Duration::from_millis(10));
        let total = t
            .finish_run(Some("The Ziggurat Refuge"))
            .expect("finishes run");
        assert!(t.is_finished());
        assert_eq!(t.snapshot().splits.len(), 1);
        assert_eq!(t.snapshot().splits[0].0, "The Ziggurat Refuge");
        assert_eq!(t.snapshot().best, Some(total));
        assert!(t.best_version() > initial_best_ver);

        let after_finish_ver = t.best_version();
        t.clear_best();
        assert_eq!(t.snapshot().best, None);
        assert!(t.snapshot().best_splits.is_empty());
        assert!(t.best_version() > after_finish_ver);
    }
}
