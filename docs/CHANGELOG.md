# Changelog

All notable changes to this project will be documented in this file.

## [Unreleased]

### Hit Validation & Game-Side Hardening

**As of December (End of Q4)**

**[1] HitValidator (Luau)**

- Added `scripts/anti-cheat/HitValidator.lua`, which checks every hit claim on the server
  - Tool must belong to the shooter, hit parts must belong to the target, and the target must be within range
  - Hit rate is limited to each weapon's own fire rate (read from its Setting module), with shotgun, burst and explosive allowances
  - Reports (but by default does not cancel) hits through walls
- Starts in log-only mode: problems are reported but hits are still allowed

**[2] Anti-Cheat Integration**

- Added an `AntiCheatReport` event so other server scripts can report violations
- New violation types `HitRate`, `InvalidHit` and `WallShot`, which feed the same strike, quarantine and kick tiers
- `AntiCheatGrace` is now used by the vehicle spawner so spawning a car isn't flagged as a teleport

**[3] Fixes in Game Scripts**

- Gun server script: stopped trusting the client-supplied shooter, added hit validation, kicks now stop the hit, and the temporary ban list now works (it stored objects but compared names)
- VehicleService: spawn requests now only accept the real spawn pads, and no longer error when every pad is occupied
- Cmdr: fixed an infinite loop in the tokenizer when input contained newlines

**Result:** Normal play (all guns, sprinting, car spawning) produces no false flags in testing. HitValidator and the anti-cheat are still in log-only/dry-run mode.

--- ### Anti-Cheat Quarantine & Experimental Lag Compensation

**As of December (End of Q4)**

**[1] Quarantine Tier (Luau + Rust)**

- Added a temporary punishment between flagging and kicking
  - Flag (under 3 strikes) → quarantine (3 strikes, 45 seconds) → kick (5 strikes)
  - In Luau, a quarantined player's `ReplicationFocus` is moved to a far-away empty part, so the world stops streaming to them (requires `Workspace.StreamingEnabled`)
  - Nothing is judged during quarantine, and the player gets a grace period afterwards
  - Sets an `AntiCheatQuarantined` attribute on the player for UI use
- Rust engine gained a matching `Quarantine` verdict (4 new tests); the HTTP service now returns a `quarantine` action
- Dry-run mode (on by default) logs "would quarantine" without changing anything for the player
- The Rust bridge only logs quarantine verdicts unless `ApplyQuarantine` is enabled

**[2] Lag Compensation Crate (Experimental)**

- Added `scripts/lag-compensation/`, an engine-agnostic Rust crate for rewinding hit detection (position history, interpolation, capsule hit tests, capped rewind)
- Intended for a possible future non-Roblox build; it cannot run inside Roblox and is not connected to the current game
- 14 unit tests

**[3] Tooling**

- The Rust workflow now tests both crates and uses `actions/checkout@v5`

**Result:** Both Rust crates build and pass tests in CI. The Luau quarantine has not been tested in live play.

---
### Repository Cleanup, Anti-Cheat Rewrite & Experimental Rust Service

**As of December (End of Q4)**

**[1] Repository Structure**

- Reorganized the repo into `docs/`, `scripts/` and `.github/`
  - `CHANGELOG.md` → `docs/`
  - `anti_cheat.lua` → `scripts/anti-cheat/`
  - `military_group_tracker.py` → `scripts/tools/`
  - `bug_report.md`, `feature_request.md` → `.github/ISSUE_TEMPLATE/`
- Expanded `CONTRIBUTING.md` (multi-language style, testing notes, security reporting, license note)
- Enabled private vulnerability reporting
- Added `target/` to `.gitignore`
- Updated the README structure diagram and added an Experimental: Rust section

**[2] Anti-Cheat Rewrite (`anti_cheat.lua` v2)**

- Fixed sources of false kicks:
  - Speed now measured horizontally (falling no longer triggers it)
  - Grace period after join and respawn, plus an `AntiCheatGrace` hook for authorized teleports
  - Vehicle seats skipped, lag spikes ignored
  - Strike system with expiring strikes instead of instant kicks
- Shot hits are now verified by a server-side raycast instead of trusting the client
- Per-weapon fire-rate limits with jitter tolerance
- Added dry-run mode (log only, on by default)

**[3] Experimental Rust Service**

- Rust port of the detection engine in `scripts/anti-cheat/rust/` (12 unit tests)
- Added an `axum` HTTP service that receives event batches and returns verdicts
- Added an optional bridge in `anti_cheat.lua` (disabled by default; Rust verdicts are log-only)
- Added a GitHub Actions workflow that runs the Rust tests on every change

**Result:** Rust crate builds and all tests pass in CI. Not used in production.

---

### Package Restoration, API Fixes & Input Conflict Resolution
**As of December (End of Q4)**

#### [1] ReplicatedStorage.Packages — Restored (24 packages)
- Moved `Workspace.Assets` → `ReplicatedStorage.Assets` (fixes asset references)
- Inserted TopbarPlus v3 from Creator Store, restructured to match game's expected API
- Built custom replacement modules for missing libraries (exact API signatures):
  - Spring, WaitFor, FindHumanoid, InstanceUtil, NumberUtil, Suppression
  - Animation, PartCache, FastWait, Util, Red, FastCastRedux
- Built lightweight Cmdr replacement (69 commands registered) + CmdrClient
  - Supports definition modules, *Server Run pairs, ClientRun, BeforeRun/AfterRun hooks
  - Type registration (enum/listable/fuzzy-finder/union), RemoteFunction bridge
  - Permissions and Logs hooks working
- ServerScriptService.Packages: ProfileService and ReplicaService restored

#### [2] Deprecated API Fixes
- Replaced `Humanoid:LoadAnimation()` with `Animator:LoadAnimation()` in 4 scripts:
  - Controllers.CharacterController
  - Controllers.EmoteController
  - StarterPlayerScripts.IntroPackClient
  - StarterCharacterScripts.LocalScript
- Fixed unsafe Animator access that could crash (now uses WaitForChild with fallback)

#### [3] Service Fixes
- TimeService: fixed broken streetlight reference
- Cmdr server command modules (announcement, ban, Teamannouncement, RacingMode)
  fail gracefully when game assets like `ReplicatedStorage.AnnounceGui` are missing

#### [4] Key Binding Conflicts Resolved
- **DISABLED**: StarterCharacterScripts.LocalScript (legacy sprint/crouch prototype)
  - Hardcoded WalkSpeed values fought CharacterController's managed speeds
  - CharacterController is now sole owner of LeftShift (sprint) / C,Y,RightCtrl (crouch)
- **DISABLED**: StarterCharacterScripts.Animations (standalone Z/X emote script)
  - Conflicted with Knit EmoteController's Salute (Z) / AtEase (X) bindings
  - EmoteController is the authoritative emote system
- **REBOUND**: StarterGui.Leaderboard.LeaderboardScript Tab → L
  - Tab now solely owned by Knit large leaderboard (hold-to-view)
  - Teams leaderboard toggles on L

Verified clean: CustomWalkAnimation, VR script, PromptReplacer, FirearmComponent gamepad overlap is contextual only.

**Result**: All 24 packages load, Knit controllers unblocked, no input conflicts remain.

---

### Summary

**FIXED**
- TimeService → broken streetlight reference corrected
- CharacterController → Humanoid:LoadAnimation → Animator:LoadAnimation
- EmoteController → Humanoid:LoadAnimation → Animator:LoadAnimation
- IntroPackClient → Humanoid:LoadAnimation → Animator:LoadAnimation
- StarterChar.LocalScript → Humanoid:LoadAnimation → Animator:LoadAnimation
- LeaderboardScript → toggle key rebound Tab → L

**DISABLED**
- StarterCharacterScripts.LocalScript → legacy sprint/crouch
- StarterCharacterScripts.Animations → Z/X emotes

**CREATED** (ReplicatedStorage.Packages)
- Spring, WaitFor, FindHumanoid, InstanceUtil, NumberUtil, Suppression
- Animation, PartCache, FastWait, Util, Red, FastCastRedux
- Cmdr (69 commands) + CmdrClient

**CREATED** (ServerScriptService.Packages)
- ProfileService, ReplicaService

**INSERTED**
- TopbarPlus v3 (Creator Store, restructured)

**MOVED**
- Workspace.Assets → ReplicatedStorage.Assets

---

**Known Issues**
- Quarantine (ReplicationFocus culling) not yet tested in live play; behavior of the quarantined player's own character and physics is unverified
- Lag compensation crate is not integrated with any game; hitscan only (no projectile support)
- Anti-cheat v2 thresholds not yet tuned against live play (dry-run mode on)
- Anti-cheat shot checks expect `ShotFired:FireServer(weaponName, direction)`; weapon scripts still need updating
- Cmdr server commands log a warning and skip when referenced assets are missing
- Roblox animation restrictions still under investigation
