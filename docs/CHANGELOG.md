# Changelog

All notable changes to this project will be documented in this file.

## [Unreleased]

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
- Anti-cheat v2 thresholds not yet tuned against live play (dry-run mode on)
- Anti-cheat shot checks expect `ShotFired:FireServer(weaponName, direction)`; weapon scripts still need updating
- Cmdr server commands log a warning and skip when referenced assets are missing
- Roblox animation restrictions still under investigation
