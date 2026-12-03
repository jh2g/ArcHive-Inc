//! ArcHive Inc - anti-cheat detection engine.
//!
//! A pure, engine-agnostic port of `anti_cheat.lua`. It does no I/O: your game
//! server (or a service that receives events from it) feeds in movement and shot
//! samples, and gets a [`Verdict`] back. What to do with a verdict (kick, log,
//! ban) is up to the caller.
//!
//! Note: Roblox can only run Luau, so this cannot run inside a Roblox game. Use
//! it behind a backend service, or in a non-Roblox game.
//!
//! ```
//! use archive_anticheat::*;
//!
//! let mut ac = AntiCheat::new(Config::default());
//! let verdict = ac.record_movement(
//!     1,
//!     MovementSample { time: 0.0, position: Vec3::new(0.0, 0.0, 0.0), seated: false },
//! );
//! assert_eq!(verdict, Verdict::Clean);
//! ```

use std::collections::{HashMap, VecDeque};
use std::fmt;

pub type PlayerId = u64;

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

/// A position. Y is "up" (Roblox convention), so horizontal movement is X/Z.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vec3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl Vec3 {
    pub fn new(x: f64, y: f64, z: f64) -> Self {
        Self { x, y, z }
    }

    /// Full 3D distance.
    pub fn distance(&self, other: &Vec3) -> f64 {
        let (dx, dy, dz) = (self.x - other.x, self.y - other.y, self.z - other.z);
        (dx * dx + dy * dy + dz * dz).sqrt()
    }

    /// Distance ignoring height, so falling is not mistaken for speed hacking.
    pub fn horizontal_distance(&self, other: &Vec3) -> f64 {
        let (dx, dz) = (self.x - other.x, self.z - other.z);
        (dx * dx + dz * dz).sqrt()
    }
}

/// A server-observed position of a player.
#[derive(Debug, Clone, Copy)]
pub struct MovementSample {
    /// Server time in seconds.
    pub time: f64,
    pub position: Vec3,
    /// True while in a vehicle/seat; speed checks are skipped.
    pub seated: bool,
}

/// A shot fired by a player.
#[derive(Debug, Clone)]
pub struct ShotSample {
    /// Server time in seconds.
    pub time: f64,
    pub weapon: String,
    /// Whether the shot hit. This MUST be decided by the server (for example by
    /// its own raycast), never taken from the client's claim.
    pub hit: bool,
}

#[derive(Debug, Clone)]
pub struct Config {
    /// Maximum horizontal speed in studs/second.
    pub speed_limit: f64,
    /// Extra allowance on top of the limit (0.15 = 15%) to absorb lag.
    pub speed_tolerance: f64,
    /// A single jump larger than this (3D, studs) is treated as a teleport.
    pub teleport_distance_limit: f64,
    /// Samples closer together than this are skipped, so speed is measured over
    /// a longer, less noisy window.
    pub min_sample_interval: f64,
    /// If the gap since the last sample is larger than this (lag spike, tab
    /// freeze), the baseline is reset instead of judged.
    pub max_sample_gap: f64,
    /// Seconds of leniency after a respawn or an authorized teleport.
    pub grace_period: f64,
    /// Minimum seconds between shots for weapons without a specific entry.
    pub default_shot_interval: f64,
    /// Interval must be at least `min * tolerance` (0.8 = allow 20% jitter).
    pub shot_interval_tolerance: f64,
    /// Per-weapon minimum seconds between shots.
    pub weapon_shot_intervals: HashMap<String, f64>,
    /// How many recent shots are used to compute accuracy.
    pub aim_window: usize,
    /// Minimum shots in the window before accuracy is judged.
    pub aim_min_shots: usize,
    /// Accuracy above this (0.0 to 1.0) is suspicious.
    pub aim_accuracy_threshold: f64,
    /// Strikes older than this many seconds expire.
    pub strike_window: f64,
    /// Total strike weight within the window that triggers a kick.
    pub kick_threshold: u32,
    /// Strike total at which a player is quarantined: a temporary, reversible
    /// punishment short of a kick. `None` disables quarantine.
    pub quarantine_threshold: Option<u32>,
    /// How long a quarantine lasts, in seconds.
    pub quarantine_duration: f64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            speed_limit: 50.0,
            speed_tolerance: 0.15,
            teleport_distance_limit: 100.0,
            min_sample_interval: 0.1,
            max_sample_gap: 2.0,
            grace_period: 3.0,
            default_shot_interval: 0.1,
            shot_interval_tolerance: 0.8,
            weapon_shot_intervals: HashMap::new(),
            aim_window: 30,
            aim_min_shots: 20,
            aim_accuracy_threshold: 0.95,
            strike_window: 120.0,
            kick_threshold: 5,
            quarantine_threshold: Some(3),
            quarantine_duration: 45.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Violation {
    Speed { studs_per_sec: f64 },
    Teleport { distance: f64 },
    RapidFire { interval: f64, weapon: String },
    Aimbot { accuracy: f64 },
}

impl Violation {
    /// How many strikes this violation is worth.
    pub fn weight(&self) -> u32 {
        match self {
            Violation::Speed { .. } => 1,
            Violation::RapidFire { .. } => 1,
            Violation::Teleport { .. } => 2,
            Violation::Aimbot { .. } => 2,
        }
    }
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Violation::Speed { studs_per_sec } => {
                write!(f, "speed hacking ({studs_per_sec:.1} studs/s)")
            }
            Violation::Teleport { distance } => write!(f, "teleport ({distance:.1} studs)"),
            Violation::RapidFire { interval, weapon } => {
                write!(f, "rapid fire with {weapon} ({interval:.3}s between shots)")
            }
            Violation::Aimbot { accuracy } => {
                write!(f, "possible aimbot (accuracy {:.1}%)", accuracy * 100.0)
            }
        }
    }
}

/// What the caller should do about a sample.
#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    /// Nothing suspicious.
    Clean,
    /// Suspicious, but under the kick threshold. Log it.
    Flagged { violation: Violation, strikes: u32 },
    /// Quarantine threshold reached. Apply the temporary punishment (for
    /// example cutting the player off from the world's replication) until
    /// server time `until`. The engine judges nothing from this player until
    /// then, and gives them a grace period afterwards.
    Quarantine {
        violation: Violation,
        strikes: u32,
        until: f64,
    },
    /// Strike threshold reached. Remove the player.
    Kick { violation: Violation, strikes: u32 },
}

// ---------------------------------------------------------------------------
// Engine
// ---------------------------------------------------------------------------

#[derive(Default)]
struct PlayerState {
    last_move: Option<(f64, Vec3)>,
    grace_until: f64,
    last_shot: HashMap<String, f64>,
    recent_shots: VecDeque<bool>,
    strikes: VecDeque<(f64, u32)>,
    quarantine_until: Option<f64>,
}

pub struct AntiCheat {
    config: Config,
    players: HashMap<PlayerId, PlayerState>,
}

impl AntiCheat {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            players: HashMap::new(),
        }
    }

    /// Call when a player leaves.
    pub fn remove_player(&mut self, id: PlayerId) {
        self.players.remove(&id);
    }

    /// Whether the player is under quarantine at server time `now`.
    pub fn is_quarantined(&self, id: PlayerId, now: f64) -> bool {
        self.players
            .get(&id)
            .and_then(|state| state.quarantine_until)
            .map_or(false, |until| now < until)
    }

    /// Ends a quarantine early (for example a staff override). The player gets
    /// the normal grace period afterwards.
    pub fn release_quarantine(&mut self, id: PlayerId, now: f64) {
        let grace = self.config.grace_period;
        if let Some(state) = self.players.get_mut(&id) {
            state.quarantine_until = None;
            state.last_move = None;
            state.grace_until = now + grace;
        }
    }

    /// Call when a player (re)spawns. Clears the movement baseline so the jump
    /// from the death position to the spawn point is not judged.
    pub fn notify_respawn(&mut self, id: PlayerId, now: f64) {
        self.reset_baseline(id, now);
    }

    /// Call when your own game code moves a player (checkpoints, portals).
    pub fn notify_authorized_teleport(&mut self, id: PlayerId, now: f64) {
        self.reset_baseline(id, now);
    }

    fn reset_baseline(&mut self, id: PlayerId, now: f64) {
        let grace = self.config.grace_period;
        let state = self.players.entry(id).or_default();
        state.last_move = None;
        state.grace_until = now + grace;
    }

    /// Feed a position sample (for example every 0.25s per player).
    pub fn record_movement(&mut self, id: PlayerId, sample: MovementSample) -> Verdict {
        let cfg = &self.config;
        let state = self.players.entry(id).or_default();

        if in_quarantine(cfg, state, sample.time) {
            state.last_move = None;
            return Verdict::Clean;
        }

        let previous = state.last_move;

        // Too soon since the last baseline (or out of order): keep the old
        // baseline so the next judgement spans a longer window.
        if let Some((prev_time, _)) = previous {
            if sample.time - prev_time < cfg.min_sample_interval {
                return Verdict::Clean;
            }
        }
        state.last_move = Some((sample.time, sample.position));

        if sample.time < state.grace_until {
            return Verdict::Clean;
        }
        let Some((prev_time, prev_pos)) = previous else {
            return Verdict::Clean;
        };

        let dt = sample.time - prev_time;
        if dt > cfg.max_sample_gap {
            return Verdict::Clean;
        }

        // Teleport takes precedence so one jump is not counted twice.
        let distance = sample.position.distance(&prev_pos);
        if distance > cfg.teleport_distance_limit {
            return register(cfg, state, sample.time, Violation::Teleport { distance });
        }

        if !sample.seated {
            let speed = sample.position.horizontal_distance(&prev_pos) / dt;
            if speed > cfg.speed_limit * (1.0 + cfg.speed_tolerance) {
                return register(
                    cfg,
                    state,
                    sample.time,
                    Violation::Speed { studs_per_sec: speed },
                );
            }
        }

        Verdict::Clean
    }

    /// Feed a shot. `sample.hit` must be server-verified.
    pub fn record_shot(&mut self, id: PlayerId, sample: ShotSample) -> Verdict {
        let cfg = &self.config;
        let state = self.players.entry(id).or_default();

        if in_quarantine(cfg, state, sample.time) {
            return Verdict::Clean;
        }

        // Accuracy window.
        state.recent_shots.push_back(sample.hit);
        while state.recent_shots.len() > cfg.aim_window {
            state.recent_shots.pop_front();
        }

        // Rapid fire (per weapon).
        let min_interval = cfg
            .weapon_shot_intervals
            .get(&sample.weapon)
            .copied()
            .unwrap_or(cfg.default_shot_interval);
        let previous = state.last_shot.insert(sample.weapon.clone(), sample.time);
        if let Some(prev_time) = previous {
            let interval = sample.time - prev_time;
            if interval < min_interval * cfg.shot_interval_tolerance {
                return register(
                    cfg,
                    state,
                    sample.time,
                    Violation::RapidFire {
                        interval,
                        weapon: sample.weapon,
                    },
                );
            }
        }

        // Aimbot (statistical).
        let total = state.recent_shots.len();
        if total >= cfg.aim_min_shots {
            let hits = state.recent_shots.iter().filter(|&&h| h).count();
            let accuracy = hits as f64 / total as f64;
            if accuracy > cfg.aim_accuracy_threshold {
                // Restart the window so one streak is not punished on every
                // following shot.
                state.recent_shots.clear();
                return register(cfg, state, sample.time, Violation::Aimbot { accuracy });
            }
        }

        Verdict::Clean
    }
}

/// Records a strike, drops expired ones, and decides flag vs kick.
fn register(cfg: &Config, state: &mut PlayerState, now: f64, violation: Violation) -> Verdict {
    state.strikes.push_back((now, violation.weight()));
    while let Some(&(t, _)) = state.strikes.front() {
        if now - t > cfg.strike_window {
            state.strikes.pop_front();
        } else {
            break;
        }
    }
    let strikes: u32 = state.strikes.iter().map(|&(_, w)| w).sum();

    if strikes >= cfg.kick_threshold {
        state.quarantine_until = None;
        return Verdict::Kick { violation, strikes };
    }

    if let Some(threshold) = cfg.quarantine_threshold {
        if strikes >= threshold && state.quarantine_until.is_none() {
            let until = now + cfg.quarantine_duration;
            state.quarantine_until = Some(until);
            return Verdict::Quarantine {
                violation,
                strikes,
                until,
            };
        }
    }

    Verdict::Flagged { violation, strikes }
}

/// True while the player is quarantined. When a quarantine has just run out,
/// this clears it and starts a grace period, so the player isn't judged on
/// movement caused by the punishment itself.
fn in_quarantine(cfg: &Config, state: &mut PlayerState, now: f64) -> bool {
    match state.quarantine_until {
        Some(until) if now < until => true,
        Some(_) => {
            state.quarantine_until = None;
            state.last_move = None;
            state.grace_until = now + cfg.grace_period;
            false
        }
        None => false,
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn mv(time: f64, x: f64, y: f64, z: f64) -> MovementSample {
        MovementSample {
            time,
            position: Vec3::new(x, y, z),
            seated: false,
        }
    }

    fn shot(time: f64, weapon: &str, hit: bool) -> ShotSample {
        ShotSample {
            time,
            weapon: weapon.to_string(),
            hit,
        }
    }

    #[test]
    fn normal_walking_is_clean() {
        let mut ac = AntiCheat::new(Config::default());
        for i in 0..50 {
            let t = i as f64 * 0.2;
            // 15 studs/s
            assert_eq!(ac.record_movement(1, mv(t, t * 15.0, 0.0, 0.0)), Verdict::Clean);
        }
    }

    #[test]
    fn falling_is_not_speed_hacking() {
        let mut ac = AntiCheat::new(Config::default());
        ac.record_movement(1, mv(0.0, 0.0, 500.0, 0.0));
        // 40 studs straight down in 0.2s (200 studs/s vertical, 0 horizontal).
        assert_eq!(ac.record_movement(1, mv(0.2, 0.0, 460.0, 0.0)), Verdict::Clean);
    }

    #[test]
    fn speed_hack_is_flagged() {
        let mut ac = AntiCheat::new(Config::default());
        ac.record_movement(1, mv(0.0, 0.0, 0.0, 0.0));
        // 20 studs in 0.2s = 100 studs/s.
        let v = ac.record_movement(1, mv(0.2, 20.0, 0.0, 0.0));
        assert!(matches!(
            v,
            Verdict::Flagged { violation: Violation::Speed { .. }, strikes: 1 }
        ));
    }

    #[test]
    fn seated_players_skip_speed_check() {
        let mut ac = AntiCheat::new(Config::default());
        ac.record_movement(1, mv(0.0, 0.0, 0.0, 0.0));
        let mut s = mv(0.2, 20.0, 0.0, 0.0);
        s.seated = true;
        assert_eq!(ac.record_movement(1, s), Verdict::Clean);
    }

    #[test]
    fn respawn_gets_grace_period() {
        let mut ac = AntiCheat::new(Config::default());
        ac.record_movement(1, mv(0.0, 0.0, 0.0, 0.0));
        ac.notify_respawn(1, 1.0);
        // New baseline far away, then a fast move, both inside the grace period.
        assert_eq!(ac.record_movement(1, mv(1.2, 500.0, 0.0, 0.0)), Verdict::Clean);
        assert_eq!(ac.record_movement(1, mv(1.5, 520.0, 0.0, 0.0)), Verdict::Clean);
    }

    #[test]
    fn teleport_is_flagged() {
        let mut ac = AntiCheat::new(Config::default());
        ac.record_movement(1, mv(0.0, 0.0, 0.0, 0.0));
        let v = ac.record_movement(1, mv(0.2, 300.0, 0.0, 0.0));
        assert!(matches!(
            v,
            Verdict::Flagged { violation: Violation::Teleport { .. }, strikes: 2 }
        ));
    }

    #[test]
    fn repeated_violations_lead_to_kick() {
        let mut ac = AntiCheat::new(Config {
            quarantine_threshold: None,
            ..Config::default()
        });
        ac.record_movement(1, mv(0.0, 0.0, 0.0, 0.0));
        assert!(matches!(
            ac.record_movement(1, mv(0.2, 300.0, 0.0, 0.0)),
            Verdict::Flagged { strikes: 2, .. }
        ));
        assert!(matches!(
            ac.record_movement(1, mv(0.4, 0.0, 0.0, 0.0)),
            Verdict::Flagged { strikes: 4, .. }
        ));
        assert!(matches!(
            ac.record_movement(1, mv(0.6, 300.0, 0.0, 0.0)),
            Verdict::Kick { strikes: 6, .. }
        ));
    }

    #[test]
    fn strikes_expire() {
        let mut ac = AntiCheat::new(Config::default());
        ac.record_movement(1, mv(0.0, 0.0, 0.0, 0.0));
        ac.record_movement(1, mv(0.2, 300.0, 0.0, 0.0)); // 2 strikes
        // Long quiet gap resets the baseline and the first strike expires.
        ac.record_movement(1, mv(200.0, 0.0, 0.0, 0.0));
        let v = ac.record_movement(1, mv(200.2, 300.0, 0.0, 0.0));
        assert!(matches!(v, Verdict::Flagged { strikes: 2, .. }));
    }

    #[test]
    fn rapid_fire_is_flagged() {
        let mut ac = AntiCheat::new(Config::default());
        assert_eq!(ac.record_shot(1, shot(1.00, "rifle", false)), Verdict::Clean);
        let v = ac.record_shot(1, shot(1.02, "rifle", false));
        assert!(matches!(
            v,
            Verdict::Flagged { violation: Violation::RapidFire { .. }, strikes: 1 }
        ));
    }

    #[test]
    fn fire_rate_is_per_weapon() {
        let mut cfg = Config::default();
        cfg.weapon_shot_intervals.insert("shotgun".into(), 0.9);
        let mut ac = AntiCheat::new(cfg);

        // Shotgun twice in 0.5s is too fast for it...
        ac.record_shot(1, shot(0.0, "shotgun", false));
        assert!(matches!(
            ac.record_shot(1, shot(0.5, "shotgun", false)),
            Verdict::Flagged { .. }
        ));
        // ...but the same gap is fine for a rifle.
        ac.record_shot(2, shot(0.0, "rifle", false));
        assert_eq!(ac.record_shot(2, shot(0.5, "rifle", false)), Verdict::Clean);
    }

    #[test]
    fn perfect_accuracy_is_flagged_as_aimbot() {
        let mut ac = AntiCheat::new(Config::default());
        let mut last = Verdict::Clean;
        for i in 0..20 {
            last = ac.record_shot(1, shot(i as f64 * 0.5, "rifle", true));
        }
        assert!(matches!(
            last,
            Verdict::Flagged { violation: Violation::Aimbot { .. }, .. }
        ));
    }

    #[test]
    fn human_accuracy_is_clean() {
        let mut ac = AntiCheat::new(Config::default());
        for i in 0..60 {
            let v = ac.record_shot(1, shot(i as f64 * 0.5, "rifle", i % 2 == 0));
            assert_eq!(v, Verdict::Clean);
        }
    }

    // --- quarantine ---

    /// Two teleports in a row: strikes 2 (flagged) then 4 (quarantine).
    fn quarantined_player() -> AntiCheat {
        let mut ac = AntiCheat::new(Config::default());
        ac.record_movement(1, mv(0.0, 0.0, 0.0, 0.0));
        ac.record_movement(1, mv(0.2, 300.0, 0.0, 0.0));
        ac.record_movement(1, mv(0.4, 0.0, 0.0, 0.0));
        ac
    }

    #[test]
    fn quarantine_comes_before_kick() {
        let mut ac = AntiCheat::new(Config::default());
        ac.record_movement(1, mv(0.0, 0.0, 0.0, 0.0));
        assert!(matches!(
            ac.record_movement(1, mv(0.2, 300.0, 0.0, 0.0)),
            Verdict::Flagged { strikes: 2, .. }
        ));
        match ac.record_movement(1, mv(0.4, 0.0, 0.0, 0.0)) {
            Verdict::Quarantine { strikes, until, .. } => {
                assert_eq!(strikes, 4);
                assert!((until - 45.4).abs() < 1e-9);
            }
            other => panic!("expected quarantine, got {other:?}"),
        }
        assert!(ac.is_quarantined(1, 1.0));
        assert!(!ac.is_quarantined(1, 50.0));
    }

    #[test]
    fn nothing_is_judged_during_quarantine() {
        let mut ac = quarantined_player();
        assert_eq!(ac.record_movement(1, mv(0.6, 300.0, 0.0, 0.0)), Verdict::Clean);
        // Shots are ignored too: this pair would be rapid fire otherwise.
        assert_eq!(ac.record_shot(1, shot(1.00, "rifle", false)), Verdict::Clean);
        assert_eq!(ac.record_shot(1, shot(1.02, "rifle", false)), Verdict::Clean);
    }

    #[test]
    fn repeat_offender_is_kicked_after_quarantine() {
        let mut ac = quarantined_player(); // quarantined until 45.4
        // Quarantine over: grace period begins and the movement baseline resets.
        assert_eq!(ac.record_movement(1, mv(46.0, 0.0, 0.0, 0.0)), Verdict::Clean);
        assert_eq!(ac.record_movement(1, mv(46.2, 300.0, 0.0, 0.0)), Verdict::Clean);
        // Long gap: new baseline, no judgement.
        assert_eq!(ac.record_movement(1, mv(50.0, 0.0, 0.0, 0.0)), Verdict::Clean);
        // The earlier strikes are still counted, so one more teleport is a kick.
        assert!(matches!(
            ac.record_movement(1, mv(50.2, 300.0, 0.0, 0.0)),
            Verdict::Kick { strikes: 6, .. }
        ));
    }

    #[test]
    fn quarantine_can_be_released_early() {
        let mut ac = quarantined_player();
        assert!(ac.is_quarantined(1, 1.0));
        ac.release_quarantine(1, 1.0);
        assert!(!ac.is_quarantined(1, 1.0));
    }
}
