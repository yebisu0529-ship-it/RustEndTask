use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

pub const DEFAULT_THRESHOLD_SECS: u64 = 10;
pub const MIN_THRESHOLD_SECS: u64 = 3;
pub const MAX_THRESHOLD_SECS: u64 = 300;

pub const DEFAULT_COUNTDOWN_SECS: u64 = 5;
pub const MIN_COUNTDOWN_SECS: u64 = 1;
pub const MAX_COUNTDOWN_SECS: u64 = 30;

pub const DEFAULT_SNOOZE_SECS: u64 = 60;
pub const MIN_SNOOZE_SECS: u64 = 10;
pub const MAX_SNOOZE_SECS: u64 = 3600;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FreezeGuardMode {
    #[default]
    Prompt,
    AutoKill,
    Off,
}

fn default_threshold_secs() -> u64 {
    DEFAULT_THRESHOLD_SECS
}

fn default_countdown_secs() -> u64 {
    DEFAULT_COUNTDOWN_SECS
}

fn default_snooze_secs() -> u64 {
    DEFAULT_SNOOZE_SECS
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreezeGuardConfig {
    #[serde(default)]
    pub mode: FreezeGuardMode,
    #[serde(default = "default_threshold_secs")]
    pub threshold_secs: u64,
    #[serde(default = "default_countdown_secs")]
    pub auto_kill_countdown_secs: u64,
    #[serde(default = "default_snooze_secs")]
    pub snooze_secs: u64,
    #[serde(default)]
    pub ignored_exes: Vec<String>,
}

impl Default for FreezeGuardConfig {
    fn default() -> Self {
        Self {
            mode: FreezeGuardMode::Prompt,
            threshold_secs: DEFAULT_THRESHOLD_SECS,
            auto_kill_countdown_secs: DEFAULT_COUNTDOWN_SECS,
            snooze_secs: DEFAULT_SNOOZE_SECS,
            ignored_exes: Vec::new(),
        }
    }
}

fn normalize_exe_name(exe: &str) -> String {
    let trimmed = exe.trim();
    let base = trimmed
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(trimmed)
        .trim();
    base.to_ascii_lowercase()
}

impl FreezeGuardConfig {
    pub fn sanitized(mut self) -> Self {
        self.threshold_secs = self
            .threshold_secs
            .clamp(MIN_THRESHOLD_SECS, MAX_THRESHOLD_SECS);
        self.auto_kill_countdown_secs = self
            .auto_kill_countdown_secs
            .clamp(MIN_COUNTDOWN_SECS, MAX_COUNTDOWN_SECS);
        self.snooze_secs = self.snooze_secs.clamp(MIN_SNOOZE_SECS, MAX_SNOOZE_SECS);

        let mut seen = HashSet::new();
        let mut deduped = Vec::with_capacity(self.ignored_exes.len());
        for raw in self.ignored_exes {
            let norm = normalize_exe_name(&raw);
            if !norm.is_empty() && seen.insert(norm.clone()) {
                deduped.push(norm);
            }
        }
        self.ignored_exes = deduped;
        self
    }

    pub fn is_exe_ignored(&self, exe: &str) -> bool {
        let norm = normalize_exe_name(exe);
        !norm.is_empty()
            && self
                .ignored_exes
                .iter()
                .any(|entry| entry.eq_ignore_ascii_case(&norm))
    }

    pub fn add_ignored_exe(&mut self, exe: &str) -> bool {
        let norm = normalize_exe_name(exe);
        if norm.is_empty() || self.is_exe_ignored(&norm) {
            return false;
        }
        self.ignored_exes.push(norm);
        true
    }

    pub fn remove_ignored_exe(&mut self, exe: &str) -> bool {
        let norm = normalize_exe_name(exe);
        if norm.is_empty() {
            return false;
        }
        let before = self.ignored_exes.len();
        self.ignored_exes
            .retain(|entry| !entry.eq_ignore_ascii_case(&norm));
        self.ignored_exes.len() != before
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrozenObservation {
    pub pid: u32,
    pub hwnd: isize,
    pub exe_name: String,
    pub display_name: String,
    pub creation_time: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveFreezeAlert {
    pub pid: u32,
    pub hwnd: isize,
    pub exe_name: String,
    pub display_name: String,
    pub creation_time: u64,
    pub frozen_secs: u64,
    pub countdown_remaining: Option<u64>,
    pub countdown_total: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FreezeDecision {
    None,
    ShowOrUpdate(ActiveFreezeAlert),
    AutoKillNow(ActiveFreezeAlert),
    Dismiss(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ActiveState {
    key: (u32, u64),
    countdown_started_at: Option<u64>,
}

#[derive(Debug, Default)]
pub struct FreezeTracker {
    first_frozen_at: HashMap<(u32, u64), u64>,
    snoozed_until: HashMap<(u32, u64), u64>,
    ignored_session: HashSet<(u32, u64)>,
    active_alert: Option<ActiveState>,
}

impl FreezeTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn tick(
        &mut self,
        now_secs: u64,
        observations: &[FrozenObservation],
        cfg: &FreezeGuardConfig,
    ) -> FreezeDecision {
        if cfg.mode == FreezeGuardMode::Off {
            self.first_frozen_at.clear();
            if self.active_alert.take().is_some() {
                return FreezeDecision::Dismiss("mode_off");
            }
            return FreezeDecision::None;
        }

        let obs_keys: HashSet<(u32, u64)> = observations
            .iter()
            .map(|o| (o.pid, o.creation_time))
            .collect();

        // Recovery resets continuous freeze duration immediately.
        self.first_frozen_at.retain(|k, _| obs_keys.contains(k));
        self.snoozed_until.retain(|_, until| *until > now_secs);

        for obs in observations {
            let key = (obs.pid, obs.creation_time);
            if cfg.is_exe_ignored(&obs.exe_name)
                || self.ignored_session.contains(&key)
                || self.snoozed_until.contains_key(&key)
            {
                self.first_frozen_at.remove(&key);
                continue;
            }
            self.first_frozen_at.entry(key).or_insert(now_secs);
        }

        if let Some(mut active) = self.active_alert {
            let Some(obs) = observations
                .iter()
                .find(|o| (o.pid, o.creation_time) == active.key)
            else {
                self.active_alert = None;
                return FreezeDecision::Dismiss("recovered");
            };

            if cfg.is_exe_ignored(&obs.exe_name)
                || self.ignored_session.contains(&active.key)
                || self.snoozed_until.contains_key(&active.key)
            {
                self.active_alert = None;
                return FreezeDecision::Dismiss("recovered");
            }

            let first_seen = *self.first_frozen_at.get(&active.key).unwrap_or(&now_secs);
            let frozen_secs = now_secs.saturating_sub(first_seen);

            match cfg.mode {
                FreezeGuardMode::AutoKill => {
                    let cd_start = active.countdown_started_at.unwrap_or(now_secs);
                    active.countdown_started_at = Some(cd_start);
                    let cd_elapsed = now_secs.saturating_sub(cd_start);
                    if cd_elapsed >= cfg.auto_kill_countdown_secs {
                        self.active_alert = None;
                        return FreezeDecision::AutoKillNow(ActiveFreezeAlert {
                            pid: obs.pid,
                            hwnd: obs.hwnd,
                            exe_name: obs.exe_name.clone(),
                            display_name: obs.display_name.clone(),
                            creation_time: obs.creation_time,
                            frozen_secs,
                            countdown_remaining: Some(0),
                            countdown_total: Some(cfg.auto_kill_countdown_secs),
                        });
                    }
                    self.active_alert = Some(active);
                    return FreezeDecision::ShowOrUpdate(ActiveFreezeAlert {
                        pid: obs.pid,
                        hwnd: obs.hwnd,
                        exe_name: obs.exe_name.clone(),
                        display_name: obs.display_name.clone(),
                        creation_time: obs.creation_time,
                        frozen_secs,
                        countdown_remaining: Some(cfg.auto_kill_countdown_secs - cd_elapsed),
                        countdown_total: Some(cfg.auto_kill_countdown_secs),
                    });
                }
                FreezeGuardMode::Prompt => {
                    active.countdown_started_at = None;
                    self.active_alert = Some(active);
                    return FreezeDecision::ShowOrUpdate(ActiveFreezeAlert {
                        pid: obs.pid,
                        hwnd: obs.hwnd,
                        exe_name: obs.exe_name.clone(),
                        display_name: obs.display_name.clone(),
                        creation_time: obs.creation_time,
                        frozen_secs,
                        countdown_remaining: None,
                        countdown_total: None,
                    });
                }
                FreezeGuardMode::Off => unreachable!(),
            }
        }

        let candidate = observations
            .iter()
            .filter_map(|obs| {
                let key = (obs.pid, obs.creation_time);
                let first_seen = self.first_frozen_at.get(&key)?;
                let elapsed = now_secs.saturating_sub(*first_seen);
                if elapsed >= cfg.threshold_secs {
                    Some((elapsed, obs))
                } else {
                    None
                }
            })
            .max_by_key(|(elapsed, obs)| (*elapsed, obs.pid));

        let Some((frozen_secs, obs)) = candidate else {
            return FreezeDecision::None;
        };

        let key = (obs.pid, obs.creation_time);
        let (countdown_started_at, countdown_remaining, countdown_total) = match cfg.mode {
            FreezeGuardMode::AutoKill => (
                Some(now_secs),
                Some(cfg.auto_kill_countdown_secs),
                Some(cfg.auto_kill_countdown_secs),
            ),
            FreezeGuardMode::Prompt => (None, None, None),
            FreezeGuardMode::Off => unreachable!(),
        };

        self.active_alert = Some(ActiveState {
            key,
            countdown_started_at,
        });

        FreezeDecision::ShowOrUpdate(ActiveFreezeAlert {
            pid: obs.pid,
            hwnd: obs.hwnd,
            exe_name: obs.exe_name.clone(),
            display_name: obs.display_name.clone(),
            creation_time: obs.creation_time,
            frozen_secs,
            countdown_remaining,
            countdown_total,
        })
    }

    fn collect_pid_keys(&self, pid: u32) -> Vec<(u32, u64)> {
        let mut keys = Vec::new();
        if let Some(active) = self.active_alert {
            if active.key.0 == pid {
                keys.push(active.key);
            }
        }
        for &k in self.first_frozen_at.keys() {
            if k.0 == pid && !keys.contains(&k) {
                keys.push(k);
            }
        }
        keys
    }

    pub fn on_wait(&mut self, pid: u32, now_secs: u64, snooze_secs: u64) {
        let keys = self.collect_pid_keys(pid);
        let until = now_secs.saturating_add(snooze_secs);
        for key in keys {
            self.snoozed_until.insert(key, until);
        }
        self.first_frozen_at.retain(|k, _| k.0 != pid);
        if self.active_alert.is_some_and(|a| a.key.0 == pid) {
            self.active_alert = None;
        }
    }

    pub fn on_ignore_session(&mut self, pid: u32) {
        let keys = self.collect_pid_keys(pid);
        for key in keys {
            self.ignored_session.insert(key);
        }
        self.first_frozen_at.retain(|k, _| k.0 != pid);
        if self.active_alert.is_some_and(|a| a.key.0 == pid) {
            self.active_alert = None;
        }
    }

    pub fn on_killed(&mut self, pid: u32) {
        self.first_frozen_at.retain(|k, _| k.0 != pid);
        self.snoozed_until.retain(|k, _| k.0 != pid);
        if self.active_alert.is_some_and(|a| a.key.0 == pid) {
            self.active_alert = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obs(pid: u32, ctime: u64, exe: &str) -> FrozenObservation {
        FrozenObservation {
            pid,
            hwnd: 100 + pid as isize,
            exe_name: exe.to_string(),
            display_name: format!("App {pid}"),
            creation_time: ctime,
        }
    }

    #[test]
    fn continuous_threshold_vs_transient_reset() {
        let cfg = FreezeGuardConfig {
            threshold_secs: 5,
            ..Default::default()
        };
        let mut tracker = FreezeTracker::new();
        let o = [obs(101, 5000, "app.exe")];

        assert_eq!(tracker.tick(10, &o, &cfg), FreezeDecision::None);
        assert_eq!(tracker.tick(13, &o, &cfg), FreezeDecision::None);
        // App responds briefly at t=14 -> resets continuous timer.
        assert_eq!(tracker.tick(14, &[], &cfg), FreezeDecision::None);
        // Freezes again at t=15 -> must wait full 5s (until t=20).
        assert_eq!(tracker.tick(15, &o, &cfg), FreezeDecision::None);
        assert_eq!(tracker.tick(19, &o, &cfg), FreezeDecision::None);
        match tracker.tick(20, &o, &cfg) {
            FreezeDecision::ShowOrUpdate(alert) => {
                assert_eq!(alert.pid, 101);
                assert_eq!(alert.frozen_secs, 5);
                assert_eq!(alert.countdown_remaining, None);
            }
            other => panic!("expected ShowOrUpdate, got {other:?}"),
        }
    }

    #[test]
    fn active_alert_auto_dismisses_on_recovery() {
        let cfg = FreezeGuardConfig {
            threshold_secs: 3,
            ..Default::default()
        };
        let mut tracker = FreezeTracker::new();
        let o = [obs(202, 7000, "editor.exe")];

        assert_eq!(tracker.tick(0, &o, &cfg), FreezeDecision::None);
        assert!(matches!(
            tracker.tick(3, &o, &cfg),
            FreezeDecision::ShowOrUpdate(_)
        ));
        assert_eq!(
            tracker.tick(4, &[], &cfg),
            FreezeDecision::Dismiss("recovered")
        );
        assert_eq!(tracker.tick(5, &[], &cfg), FreezeDecision::None);
    }

    #[test]
    fn wait_snoozes_and_realerts_after_expiry() {
        let cfg = FreezeGuardConfig {
            threshold_secs: 3,
            snooze_secs: 20,
            ..Default::default()
        };
        let mut tracker = FreezeTracker::new();
        let o = [obs(303, 9000, "game.exe")];

        assert_eq!(tracker.tick(100, &o, &cfg), FreezeDecision::None);
        assert!(matches!(
            tracker.tick(103, &o, &cfg),
            FreezeDecision::ShowOrUpdate(_)
        ));

        tracker.on_wait(303, 104, cfg.snooze_secs);
        // Suppressed throughout [104..124)
        assert_eq!(tracker.tick(110, &o, &cfg), FreezeDecision::None);
        assert_eq!(tracker.tick(123, &o, &cfg), FreezeDecision::None);
        // At t=124 snooze expires and fresh tracking starts; alerts after 3s at t=127.
        assert_eq!(tracker.tick(124, &o, &cfg), FreezeDecision::None);
        assert_eq!(tracker.tick(126, &o, &cfg), FreezeDecision::None);
        assert!(matches!(
            tracker.tick(127, &o, &cfg),
            FreezeDecision::ShowOrUpdate(_)
        ));
    }

    #[test]
    fn ignore_session_suppresses_same_process_instance_but_allows_new_creation_time() {
        let cfg = FreezeGuardConfig {
            threshold_secs: 3,
            ..Default::default()
        };
        let mut tracker = FreezeTracker::new();
        let o1 = [obs(404, 1111, "worker.exe")];

        tracker.tick(0, &o1, &cfg);
        assert!(matches!(
            tracker.tick(3, &o1, &cfg),
            FreezeDecision::ShowOrUpdate(_)
        ));
        tracker.on_ignore_session(404);

        assert_eq!(tracker.tick(4, &o1, &cfg), FreezeDecision::None);
        assert_eq!(tracker.tick(20, &o1, &cfg), FreezeDecision::None);

        // Reused PID with a new creation_time must NOT inherit previous ignore.
        let o2 = [obs(404, 2222, "worker.exe")];
        assert_eq!(tracker.tick(25, &o2, &cfg), FreezeDecision::None);
        assert!(matches!(
            tracker.tick(28, &o2, &cfg),
            FreezeDecision::ShowOrUpdate(_)
        ));
    }

    #[test]
    fn autokill_countdown_fires_and_cancels_on_recovery() {
        let cfg = FreezeGuardConfig {
            mode: FreezeGuardMode::AutoKill,
            threshold_secs: 3,
            auto_kill_countdown_secs: 4,
            ..Default::default()
        };
        let mut tracker = FreezeTracker::new();
        let o = [obs(505, 3333, "hung.exe")];

        assert_eq!(tracker.tick(0, &o, &cfg), FreezeDecision::None);
        match tracker.tick(3, &o, &cfg) {
            FreezeDecision::ShowOrUpdate(a) => {
                assert_eq!(a.countdown_remaining, Some(4));
                assert_eq!(a.countdown_total, Some(4));
            }
            other => panic!("expected ShowOrUpdate(4), got {other:?}"),
        }
        match tracker.tick(5, &o, &cfg) {
            FreezeDecision::ShowOrUpdate(a) => {
                assert_eq!(a.countdown_remaining, Some(2));
            }
            other => panic!("expected ShowOrUpdate(2), got {other:?}"),
        }
        match tracker.tick(7, &o, &cfg) {
            FreezeDecision::AutoKillNow(a) => {
                assert_eq!(a.pid, 505);
                assert_eq!(a.countdown_remaining, Some(0));
            }
            other => panic!("expected AutoKillNow, got {other:?}"),
        }
        tracker.on_killed(505);

        // Recovery before countdown hits 0 dismisses cleanly.
        let o2 = [obs(606, 4444, "recovering.exe")];
        tracker.tick(10, &o2, &cfg);
        assert!(matches!(
            tracker.tick(13, &o2, &cfg),
            FreezeDecision::ShowOrUpdate(_)
        ));
        assert!(matches!(
            tracker.tick(15, &o2, &cfg),
            FreezeDecision::ShowOrUpdate(a) if a.countdown_remaining == Some(2)
        ));
        assert_eq!(
            tracker.tick(16, &[], &cfg),
            FreezeDecision::Dismiss("recovered")
        );
    }

    #[test]
    fn off_mode_dismisses_active_alert_and_sanitizes_config() {
        let mut cfg = FreezeGuardConfig {
            mode: FreezeGuardMode::Prompt,
            threshold_secs: 1,
            auto_kill_countdown_secs: 99,
            snooze_secs: 2,
            ignored_exes: vec![
                " C:\\Apps\\Foo.EXE ".into(),
                "foo.exe".into(),
                "".into(),
                "Bar.exe".into(),
            ],
        }
        .sanitized();

        assert_eq!(cfg.threshold_secs, MIN_THRESHOLD_SECS);
        assert_eq!(cfg.auto_kill_countdown_secs, MAX_COUNTDOWN_SECS);
        assert_eq!(cfg.snooze_secs, MIN_SNOOZE_SECS);
        assert_eq!(cfg.ignored_exes, vec!["foo.exe", "bar.exe"]);
        assert!(cfg.is_exe_ignored("FOO.EXE"));
        assert!(!cfg.add_ignored_exe("foo.exe"));
        assert!(cfg.add_ignored_exe("baz.exe"));
        assert!(cfg.remove_ignored_exe("BAR.EXE"));
        assert_eq!(cfg.ignored_exes, vec!["foo.exe", "baz.exe"]);

        let mut tracker = FreezeTracker::new();
        let o = [obs(707, 5555, "other.exe")];
        tracker.tick(0, &o, &cfg);
        assert!(matches!(
            tracker.tick(3, &o, &cfg),
            FreezeDecision::ShowOrUpdate(_)
        ));

        cfg.mode = FreezeGuardMode::Off;
        assert_eq!(
            tracker.tick(4, &o, &cfg),
            FreezeDecision::Dismiss("mode_off")
        );
        assert_eq!(tracker.tick(5, &o, &cfg), FreezeDecision::None);
    }
}
