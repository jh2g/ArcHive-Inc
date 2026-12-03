# ArcHive Inc

**Official repository for ArcHive Inc** a Roblox game studio building polished multiplayer experiences.

We are currently focused on our flagship Roblox title, with active development on core systems including anti-cheat, animation pipelines, networking, and player management tools.

---

## About the Project

ArcHive Inc is building a high-quality Roblox experience with an emphasis on:

- Robust server-authoritative anti-cheat
- Clean animation and character systems
- Modular architecture (Knit + custom packages)
- Supporting tools for group systems and data tracking

This repository contains selected development tools, systems, and documentation related to the game.

---

## Repository Structure

```
ArcHive-Inc/
├── .github/
│   ├── ISSUE_TEMPLATE/
│   │   ├── bug_report.md
│   │   └── feature_request.md
│   └── workflows/
│       └── rust.yml
├── docs/
│   └── CHANGELOG.md
├── scripts/
│   ├── anti-cheat/
│   │   ├── anti_cheat.lua
│   │   └── rust/                (experimental)
│   │       ├── Cargo.toml
│   │       └── src/
│   │           ├── lib.rs
│   │           └── main.rs
│   ├── lag-compensation/        (experimental)
│   │   ├── Cargo.toml
│   │   └── src/
│   │       └── lib.rs
│   └── tools/
│       └── military_group_tracker.py
├── .gitignore
├── CONTRIBUTING.md
├── LICENSE
└── README.md
```

## Experimental: Rust

[![Rust tests](https://github.com/jh2g/ArcHive-Inc/actions/workflows/rust.yml/badge.svg)](https://github.com/jh2g/ArcHive-Inc/actions/workflows/rust.yml)

We are experimenting with Rust. None of this code runs inside Roblox, which only supports Luau, and none of it is used in production.

- `scripts/anti-cheat/rust/` is a Rust port of our anti-cheat detection logic, plus a small HTTP service that a Roblox server can send events to. The Luau script in `scripts/anti-cheat/anti_cheat.lua` remains the one that runs in-game.
- `scripts/lag-compensation/` is an engine-agnostic lag compensation library, written with a possible future non-Roblox build in mind. It is not connected to any game yet.

Both crates have automated tests that run in CI. Expect this part of the repo to change.

---

## Tech Stack

- **Platform**: Roblox
- **Language**: Luau / Lua
- **Framework**: Knit
- **Key Systems**: Custom anti-cheat, ProfileService, ReplicaService, Cmdr, FastCastRedux, TopbarPlus
- **Tools**: Python (supporting scripts)

---

## Getting Started

1. Clone the repository
2. Open the relevant scripts in Roblox Studio or your preferred editor
3. Review the anti-cheat and tool scripts under `/scripts`
4. Check `/docs/CHANGELOG.md` for recent major changes

> **Note**: Full game source is managed privately. This public repository currently hosts selected systems and development tools.

---

## License

This project is licensed under the **MIT License** — see the [LICENSE](LICENSE) file for details.

---

## Contributing

We are currently a small studio. If you’d like to contribute or collaborate, please read [CONTRIBUTING.md](CONTRIBUTING.md) and open an issue.

---

**ArcHive Inc**  
Building the next generation of Roblox experiences.
