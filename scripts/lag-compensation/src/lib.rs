//! ArcHive Inc - server-side lag compensation.
//!
//! The server keeps a short history of every entity's position. When a shot
//! arrives, the server works out what the shooter was looking at when they
//! pulled the trigger (their latency plus the delay their client uses to render
//! other players), rewinds all targets to that moment, and runs the hit test
//! there. This makes hitscan shots feel fair for players with some latency,
//! while a hard cap on the rewind limits how much high-ping players can abuse it.
//!
//! This crate is engine-agnostic and does no I/O. The game server feeds it
//! positions every tick and asks it to resolve shots.
//!
//! Units are whatever your game uses, as long as they're consistent
//! (the defaults assume meters and seconds).
//!
//! Important rules for callers:
//!  * Never trust a client-supplied timestamp or latency. Measure latency on the
//!    server (for example from round-trip time) and pass that in.
//!  * `Shot::origin` should come from the server's own idea of where the
//!    shooter's eye is, not from the client.
//!  * Static world geometry doesn't need rewinding. Raycast against it yourself
//!    and pass the distance to the nearest wall as `Shot::max_range`, so targets
//!    behind walls can't be hit.
//!
//! ```
//! use archive_lagcomp::*;
//!
//! let mut lc = LagCompensator::new(Config::default());
//! lc.record(2, 0.0, Vec3::new(0.0, 0.0, 10.0));
//! lc.record(2, 0.2, Vec3::new(0.0, 0.0, 10.0));
//!
//! let shot = Shot {
//!     shooter: 1,
//!     origin: Vec3::new(0.0, 0.0, 0.0),
//!     direction: Vec3::new(0.0, 0.0, 1.0),
//!     latency: 0.05,
//!     interp_delay: 0.1,
//!     max_range: 100.0,
//! };
//! let result = lc.resolve_shot(&shot, 0.2, |_| true);
//! assert!(matches!(result, ShotResult::Hit(_)));
//! ```

use std::collections::{HashMap, VecDeque};

pub type EntityId = u64;

// ---------------------------------------------------------------------------
// Math
// ---------------------------------------------------------------------------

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

    pub fn add(self, o: Vec3) -> Vec3 {
        Vec3::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }

    pub fn sub(self, o: Vec3) -> Vec3 {
        Vec3::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }

    pub fn scale(self, s: f64) -> Vec3 {
        Vec3::new(self.x * s, self.y * s, self.z * s)
    }

    pub fn dot(self, o: Vec3) -> f64 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }

    pub fn length(self) -> f64 {
        self.dot(self).sqrt()
    }

    pub fn lerp(self, o: Vec3, t: f64) -> Vec3 {
        self.add(o.sub(self).scale(t))
    }

    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite() && self.z.is_finite()
    }
}

/// Distance along a normalized ray to a sphere, or `None` for a miss.
/// If the ray starts inside the sphere the distance is 0.
fn ray_sphere(o: Vec3, d: Vec3, center: Vec3, radius: f64) -> Option<f64> {
    let m = o.sub(center);
    let b = m.dot(d);
    let c = m.dot(m) - radius * radius;
    if c > 0.0 && b > 0.0 {
        return None; // outside and pointing away
    }
    let disc = b * b - c;
    if disc < 0.0 {
        return None;
    }
    Some((-b - disc.sqrt()).max(0.0))
}

/// Side wall of a cylinder whose axis runs along Y, limited to
/// `center.y +/- half_height`.
fn ray_cylinder_y(o: Vec3, d: Vec3, center: Vec3, radius: f64, half_height: f64) -> Option<f64> {
    let mx = o.x - center.x;
    let mz = o.z - center.z;
    let a = d.x * d.x + d.z * d.z;
    if a < 1e-12 {
        return None; // parallel to the axis: only the end caps can be hit
    }
    let b = mx * d.x + mz * d.z;
    let c = mx * mx + mz * mz - radius * radius;
    let disc = b * b - a * c;
    if disc < 0.0 {
        return None;
    }
    let t = (-b - disc.sqrt()) / a;
    if t < 0.0 {
        // Starting inside the cylinder's radius and within its height counts as a hit.
        if c <= 0.0 && o.y >= center.y - half_height && o.y <= center.y + half_height {
            return Some(0.0);
        }
        return None;
    }
    let y = o.y + t * d.y;
    if y >= center.y - half_height && y <= center.y + half_height {
        Some(t)
    } else {
        None
    }
}

/// Distance along a normalized ray to a vertical capsule, or `None`.
/// The capsule is a cylinder of `half_height` either side of `center`, with a
/// hemisphere of `radius` on each end.
fn ray_capsule(o: Vec3, d: Vec3, center: Vec3, radius: f64, half_height: f64) -> Option<f64> {
    let top = Vec3::new(center.x, center.y + half_height, center.z);
    let bottom = Vec3::new(center.x, center.y - half_height, center.z);
    [
        ray_sphere(o, d, top, radius),
        ray_sphere(o, d, bottom, radius),
        ray_cylinder_y(o, d, center, radius, half_height),
    ]
    .into_iter()
    .flatten()
    .fold(None, |best: Option<f64>, t| {
        Some(match best {
            Some(b) => b.min(t),
            None => t,
        })
    })
}

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

/// A vertical capsule hitbox centered on the entity's position.
/// Total height is `2 * (half_height + radius)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hitbox {
    pub radius: f64,
    pub half_height: f64,
}

#[derive(Debug, Clone)]
pub struct Config {
    /// The furthest back in time (seconds) a shot may be rewound. Players with
    /// more latency than this stop getting extra compensation.
    pub max_rewind: f64,
    /// Extra history kept beyond `max_rewind`, in seconds.
    pub history_margin: f64,
    /// If an entity's newest snapshot is older than this relative to the rewind
    /// time, it is treated as absent (stale or disconnected).
    pub max_stale: f64,
    /// Hitbox given to entities that haven't had one set.
    pub default_hitbox: Hitbox,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            max_rewind: 0.25,
            history_margin: 0.1,
            max_stale: 0.25,
            default_hitbox: Hitbox {
                radius: 0.35,
                half_height: 0.55,
            },
        }
    }
}

/// A shot to resolve.
#[derive(Debug, Clone)]
pub struct Shot {
    pub shooter: EntityId,
    /// Where the shot starts (server-determined eye position).
    pub origin: Vec3,
    /// Aim direction. Does not need to be normalized.
    pub direction: Vec3,
    /// Server-measured one-way latency of the shooter, in seconds.
    pub latency: f64,
    /// Delay the shooter's client adds when rendering other entities, in seconds.
    pub interp_delay: f64,
    /// Maximum distance of the shot (for example the distance to the nearest wall).
    pub max_range: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HitInfo {
    pub target: EntityId,
    pub distance: f64,
    pub point: Vec3,
    /// The moment in time the world was rewound to.
    pub rewind_to: f64,
    /// True if the shooter's latency exceeded `max_rewind` and was capped.
    pub clamped: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ShotResult {
    Hit(HitInfo),
    Miss { rewind_to: f64, clamped: bool },
    /// The shot had non-finite numbers, a zero direction, or a bad range.
    Invalid,
}

#[derive(Debug, Clone, Copy)]
struct Snapshot {
    time: f64,
    position: Vec3,
}

struct EntityHistory {
    snapshots: VecDeque<Snapshot>,
    hitbox: Hitbox,
}

impl EntityHistory {
    fn new(hitbox: Hitbox) -> Self {
        Self {
            snapshots: VecDeque::new(),
            hitbox,
        }
    }

    /// Interpolated position at `t`. Returns `None` if `t` is before the oldest
    /// snapshot, or too long after the newest one.
    fn position_at(&self, t: f64, max_stale: f64) -> Option<Vec3> {
        let idx = self.snapshots.partition_point(|s| s.time <= t);
        if idx == 0 {
            return None;
        }
        if idx == self.snapshots.len() {
            let last = self.snapshots.back()?;
            if t - last.time > max_stale {
                return None;
            }
            return Some(last.position);
        }
        let a = self.snapshots[idx - 1];
        let b = self.snapshots[idx];
        let alpha = (t - a.time) / (b.time - a.time);
        Some(a.position.lerp(b.position, alpha))
    }
}

// ---------------------------------------------------------------------------
// Engine
// ---------------------------------------------------------------------------

pub struct LagCompensator {
    config: Config,
    entities: HashMap<EntityId, EntityHistory>,
}

impl LagCompensator {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            entities: HashMap::new(),
        }
    }

    /// Record an entity's position at a server time. Call this every tick for
    /// every entity that can be shot. Times must strictly increase per entity;
    /// out-of-order or non-finite samples are rejected (returns `false`).
    pub fn record(&mut self, id: EntityId, time: f64, position: Vec3) -> bool {
        if !time.is_finite() || !position.is_finite() {
            return false;
        }
        let window = self.config.max_rewind + self.config.history_margin;
        let default_hitbox = self.config.default_hitbox;
        let entity = self
            .entities
            .entry(id)
            .or_insert_with(|| EntityHistory::new(default_hitbox));

        if let Some(last) = entity.snapshots.back() {
            if time <= last.time {
                return false;
            }
        }
        entity.snapshots.push_back(Snapshot { time, position });

        // Drop old snapshots, keeping one at or before the cutoff so we can
        // still interpolate right at the edge of the window.
        let cutoff = time - window;
        while entity.snapshots.len() >= 2 && entity.snapshots[1].time <= cutoff {
            entity.snapshots.pop_front();
        }
        true
    }

    /// Record a position and discard the entity's history. Use this for
    /// teleports and respawns, so shots are never resolved against a ghost
    /// position interpolated between the old and new location.
    pub fn reset(&mut self, id: EntityId, time: f64, position: Vec3) -> bool {
        if !time.is_finite() || !position.is_finite() {
            return false;
        }
        let default_hitbox = self.config.default_hitbox;
        let entity = self
            .entities
            .entry(id)
            .or_insert_with(|| EntityHistory::new(default_hitbox));
        entity.snapshots.clear();
        entity.snapshots.push_back(Snapshot { time, position });
        true
    }

    pub fn set_hitbox(&mut self, id: EntityId, hitbox: Hitbox) {
        let default_hitbox = self.config.default_hitbox;
        self.entities
            .entry(id)
            .or_insert_with(|| EntityHistory::new(default_hitbox))
            .hitbox = hitbox;
    }

    /// Call when an entity leaves or is destroyed.
    pub fn remove(&mut self, id: EntityId) {
        self.entities.remove(&id);
    }

    pub fn position_at(&self, id: EntityId, time: f64) -> Option<Vec3> {
        self.entities
            .get(&id)?
            .position_at(time, self.config.max_stale)
    }

    /// Returns `(time to rewind to, whether it was capped at max_rewind)`.
    pub fn rewind_time(&self, now: f64, latency: f64, interp_delay: f64) -> (f64, bool) {
        let wanted = now - latency.max(0.0) - interp_delay.max(0.0);
        let floor = now - self.config.max_rewind;
        if wanted < floor {
            (floor, true)
        } else {
            (wanted, false)
        }
    }

    /// Resolves a hitscan shot. `now` is the current server time, and `can_hit`
    /// lets the caller exclude targets (teammates, dead players, and so on).
    pub fn resolve_shot<F: Fn(EntityId) -> bool>(
        &self,
        shot: &Shot,
        now: f64,
        can_hit: F,
    ) -> ShotResult {
        let len = shot.direction.length();
        if !now.is_finite()
            || !shot.origin.is_finite()
            || !len.is_finite()
            || len < 1e-9
            || !shot.max_range.is_finite()
            || shot.max_range <= 0.0
        {
            return ShotResult::Invalid;
        }
        let dir = shot.direction.scale(1.0 / len);
        let (rewind_to, clamped) = self.rewind_time(now, shot.latency, shot.interp_delay);

        let mut best: Option<(f64, EntityId)> = None;
        for (&id, entity) in &self.entities {
            if id == shot.shooter || !can_hit(id) {
                continue;
            }
            let Some(pos) = entity.position_at(rewind_to, self.config.max_stale) else {
                continue;
            };
            let Some(t) = ray_capsule(
                shot.origin,
                dir,
                pos,
                entity.hitbox.radius,
                entity.hitbox.half_height,
            ) else {
                continue;
            };
            if t > shot.max_range {
                continue;
            }
            let better = match best {
                None => true,
                Some((best_t, best_id)) => t < best_t || (t == best_t && id < best_id),
            };
            if better {
                best = Some((t, id));
            }
        }

        match best {
            Some((t, target)) => ShotResult::Hit(HitInfo {
                target,
                distance: t,
                point: shot.origin.add(dir.scale(t)),
                rewind_to,
                clamped,
            }),
            None => ShotResult::Miss { rewind_to, clamped },
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    fn v(x: f64, y: f64, z: f64) -> Vec3 {
        Vec3::new(x, y, z)
    }

    fn expect_hit(result: ShotResult) -> HitInfo {
        match result {
            ShotResult::Hit(h) => h,
            other => panic!("expected a hit, got {other:?}"),
        }
    }

    /// Target 2 moves along +x at 10 units/s at z = 20, sampled every 0.05s up to t = 1.0.
    fn moving_target_world() -> LagCompensator {
        let mut lc = LagCompensator::new(Config::default());
        for i in 0..=20 {
            let t = i as f64 * 0.05;
            assert!(lc.record(2, t, v(10.0 * t, 0.0, 20.0)));
        }
        lc
    }

    fn shot_at(direction: Vec3, latency: f64) -> Shot {
        Shot {
            shooter: 1,
            origin: v(0.0, 0.0, 0.0),
            direction,
            latency,
            interp_delay: 0.0,
            max_range: 100.0,
        }
    }

    // --- geometry ---

    #[test]
    fn ray_hits_capsule_side() {
        let t = ray_capsule(v(0.0, 0.0, -10.0), v(0.0, 0.0, 1.0), v(0.0, 0.0, 0.0), 1.0, 1.0);
        assert!(approx(t.unwrap(), 9.0));
    }

    #[test]
    fn ray_hits_capsule_cap() {
        let t = ray_capsule(v(0.0, 1.5, -10.0), v(0.0, 0.0, 1.0), v(0.0, 0.0, 0.0), 1.0, 1.0);
        assert!(approx(t.unwrap(), 10.0 - 0.75_f64.sqrt()));
    }

    #[test]
    fn ray_over_capsule_misses() {
        let t = ray_capsule(v(0.0, 2.5, -10.0), v(0.0, 0.0, 1.0), v(0.0, 0.0, 0.0), 1.0, 1.0);
        assert!(t.is_none());
    }

    #[test]
    fn ray_straight_down_hits_top() {
        let t = ray_capsule(v(0.0, 10.0, 0.0), v(0.0, -1.0, 0.0), v(0.0, 0.0, 0.0), 1.0, 1.0);
        assert!(approx(t.unwrap(), 8.0));
    }

    // --- history ---

    #[test]
    fn interpolates_between_snapshots() {
        let mut lc = LagCompensator::new(Config::default());
        lc.record(2, 0.0, v(0.0, 0.0, 0.0));
        lc.record(2, 1.0, v(10.0, 0.0, 0.0));
        let p = lc.position_at(2, 0.5).unwrap();
        assert!(approx(p.x, 5.0));
    }

    #[test]
    fn no_position_before_history_or_when_stale() {
        let mut lc = LagCompensator::new(Config::default());
        lc.record(2, 1.0, v(0.0, 0.0, 0.0));
        assert!(lc.position_at(2, 0.5).is_none()); // before the oldest snapshot
        assert!(lc.position_at(2, 1.1).is_some()); // slightly after: still fresh
        assert!(lc.position_at(2, 5.0).is_none()); // long after: stale
    }

    #[test]
    fn out_of_order_samples_are_rejected() {
        let mut lc = LagCompensator::new(Config::default());
        assert!(lc.record(2, 1.0, v(0.0, 0.0, 0.0)));
        assert!(!lc.record(2, 0.5, v(1.0, 0.0, 0.0)));
        assert!(!lc.record(2, 1.0, v(1.0, 0.0, 0.0)));
        assert!(!lc.record(2, f64::NAN, v(1.0, 0.0, 0.0)));
    }

    #[test]
    fn reset_discards_old_history() {
        let mut lc = LagCompensator::new(Config::default());
        lc.record(2, 0.0, v(0.0, 0.0, 0.0));
        lc.reset(2, 0.1, v(100.0, 0.0, 0.0));
        assert!(lc.position_at(2, 0.05).is_none());
        assert!(approx(lc.position_at(2, 0.1).unwrap().x, 100.0));
    }

    // --- shots ---

    #[test]
    fn shot_at_stationary_target_hits() {
        let mut lc = LagCompensator::new(Config::default());
        lc.record(2, 1.0, v(0.0, 0.0, 10.0));
        let hit = expect_hit(lc.resolve_shot(&shot_at(v(0.0, 0.0, 1.0), 0.0), 1.0, |_| true));
        assert_eq!(hit.target, 2);
        assert!(approx(hit.distance, 10.0 - 0.35));
    }

    #[test]
    fn rewinding_hits_where_the_shooter_saw_the_target() {
        let lc = moving_target_world();
        // At t = 0.9 the target was at x = 9. The shooter has 0.1s of latency.
        let aim = v(9.0, 0.0, 20.0);

        let hit = expect_hit(lc.resolve_shot(&shot_at(aim, 0.1), 1.0, |_| true));
        assert_eq!(hit.target, 2);
        assert!(!hit.clamped);

        // Without compensation the target has already moved on to x = 10.
        let miss = lc.resolve_shot(&shot_at(aim, 0.0), 1.0, |_| true);
        assert!(matches!(miss, ShotResult::Miss { .. }));
    }

    #[test]
    fn rewind_is_capped() {
        let lc = moving_target_world();
        // 0.5s of latency, but only 0.25s of rewind is allowed: the world is rewound to t = 0.75.
        let hit = expect_hit(lc.resolve_shot(&shot_at(v(7.5, 0.0, 20.0), 0.5), 1.0, |_| true));
        assert!(hit.clamped);
        assert!(approx(hit.rewind_to, 0.75));

        // Aiming where the target was 0.5s ago (x = 5) no longer hits.
        let miss = lc.resolve_shot(&shot_at(v(5.0, 0.0, 20.0), 0.5), 1.0, |_| true);
        assert!(matches!(miss, ShotResult::Miss { clamped: true, .. }));
    }

    #[test]
    fn shooter_is_never_hit_and_nearest_target_wins() {
        let mut lc = LagCompensator::new(Config::default());
        lc.record(1, 1.0, v(0.0, 0.0, 0.0)); // the shooter, standing at the ray origin
        lc.record(2, 1.0, v(0.0, 0.0, 10.0));
        lc.record(3, 1.0, v(0.0, 0.0, 20.0));
        let shot = shot_at(v(0.0, 0.0, 1.0), 0.0);

        let hit = expect_hit(lc.resolve_shot(&shot, 1.0, |_| true));
        assert_eq!(hit.target, 2);

        // Exclude the nearer target (for example a teammate): the one behind it is hit.
        let hit = expect_hit(lc.resolve_shot(&shot, 1.0, |id| id != 2));
        assert_eq!(hit.target, 3);
    }

    #[test]
    fn max_range_limits_the_shot() {
        let mut lc = LagCompensator::new(Config::default());
        lc.record(2, 1.0, v(0.0, 0.0, 20.0));
        let mut shot = shot_at(v(0.0, 0.0, 1.0), 0.0);
        shot.max_range = 10.0; // for example, a wall in the way
        assert!(matches!(
            lc.resolve_shot(&shot, 1.0, |_| true),
            ShotResult::Miss { .. }
        ));
    }

    #[test]
    fn bad_input_is_invalid() {
        let lc = LagCompensator::new(Config::default());
        assert_eq!(
            lc.resolve_shot(&shot_at(v(0.0, 0.0, 0.0), 0.0), 1.0, |_| true),
            ShotResult::Invalid
        );
        assert_eq!(
            lc.resolve_shot(&shot_at(v(f64::NAN, 0.0, 1.0), 0.0), 1.0, |_| true),
            ShotResult::Invalid
        );
    }
}
