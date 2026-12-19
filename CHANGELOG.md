# Changelog

**English** | [Português (Brasil)](CHANGELOG.pt-BR.md)

All notable changes to this project are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project
adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.7.0] - 2026-12-19

### Changed

- **100 % fan boost is now full speed.** It used to be the kernel's 255, while the Dell G15 5530
  already runs at full speed from about 100, so most of every fan slider changed nothing. Each fan
  now has its own scale, measured by ufod: 0 % is the lowest speed the firmware allows and 100 %
  is full speed. Sliders move in steps of 1 %. Profiles keep their speeds.
- Fan curves from 0.6.0 are converted to the new scale without slowing any fan down. The default
  curves reach full speed at the same temperatures as before.
- New icon: the saucer keeps its fan underneath and gets a glass dome with a small alien at the
  controls.

### Added

- D-Bus: `GetFanScales`.

## [0.6.0] - 2026-12-13

### Added

- **Fan curves.** While ufo controls the fans, the ones without a boost of their own follow a curve
  of the CPU or GPU temperature. Draw it by dragging points in Live control, or with
  `ufoctl curve`. Near the watchdog threshold the fans always run at full boost.
- When ufod stops or crashes while it controls the fans, they return to the firmware.
- D-Bus: `GetFanCurves` and `SetFanCurve`.

### Changed

- The fan sliders say who is in control at 0: the firmware or the curve.

### Fixed

- With a boost on one fan only, the other one stayed at a low fixed speed, at least up to 54 °C,
  although the app called it automatic. It now follows its curve.
- If another program had left the fans in manual mode before ufod started, going back to the
  firmware values went back to that. It now goes to `balanced`.

## [0.5.0] - 2026-12-13

### Added

- **The G key toggles G-Mode.** Pressing it again brings back the settings from before. A switch in
  Profiles and `ufoctl gmode key on|off` control it. The kernel hides every other key from ufod,
  so it never sees what you type.
- `ufoctl doctor` checks the G key.
- D-Bus: `GetGKey` and `SetGKey`.

### Fixed

- Restarting ufod, as a package upgrade does, left manual settings and confirmed profiles on the
  hardware without reconciliation or the thermal watchdog. ufod now takes them up again, or
  returns to the firmware values if it cannot.
- Leaving G-Mode went to `balanced` when manual settings were active before it; they now come back.
- After the desktop's power slider had moved G-Mode away, switching G-Mode on and off could leave
  it on.

## [0.4.0] - 2026-12-12

### Added

- **Tray icon.** Closing the window keeps ufo in the tray, where a menu switches between firmware
  and confirmed profiles. A switch in the sidebar turns this off. GNOME needs the AppIndicator
  extension; without a tray, closing the window quits, and the app says so.
- Desktop notifications for thermal watchdog trips while the window is closed.

### Changed

- Opening ufo twice brings the running window to the front.

## [0.3.0] - 2026-12-12

### Added

- **Light, dark or system theme**, chosen at the bottom of the sidebar.
- **Estimated fan speed on the boost sliders:** the minimum, the maximum, the speed to expect and
  how far it is from the current one. ufod measures it as you use the fans. On the G15 5530 the
  fans reach full speed at about +40 %, and the slider says so.
- D-Bus: `GetFanEstimates`.

### Changed

- New icon: a tilted saucer whose belly is a fan.
- The sidebar stays in view while a page scrolls.

### Fixed

- Returning a single fan to Auto left it at full speed instead of following the firmware's curve.
- White text on the main buttons had too little contrast.

## [0.2.0] - 2026-12-12

### Added

- **Remember my mode after a restart**, a switch in the app and `ufoctl remember on|off`, off by
  default. The last profile or manual settings you kept come back when the computer starts, and
  ufod holds them while tuned and the desktop apply their own power mode at startup and login.
  Drafts, unconfirmed settings and modes that overheated or hung a boot never come back.
- D-Bus: `GetRememberMode` and `SetRememberMode`.

### Changed

- The application menu describes ufo as a thermal control for Dell G-Series laptops.

### Fixed

- Restarting the computer within two minutes of a restore counted as a failed boot, and ufod
  forgot the profile. A clean stop no longer does.

## [0.1.0] - 2026-12-09

### Added

- Cargo workspace with the `ufo-core`, `ufo-hal`, `ufo-telemetry`, `ufo-daemon` (`ufod`) and
  `ufo-cli` (`ufoctl`) crates.
- Pinned toolchain, workspace lints (no `unwrap`/`expect` outside tests) and CI running the
  quality gate.
- Phase 0 documentation: Dell G15 5530 hardware inventory and experiment protocol
  (`docs/HARDWARE_DISCOVERY.md`), AWCC 1.15.0 parity (`docs/AWCC_PARITY.md`) and architecture
  with ADRs, D-Bus contract and threat model (`docs/ARCHITECTURE.md`).
- `ufo-core`: validated newtypes (`Watts`, `Celsius`, `Rpm`, `Percent`, `ClockMhz`,
  `FanBoost`), CPU limits with the `PL2 ≥ PL1` invariant, effective limit across RAPL MSR and
  MMIO, energy-based power with counter wraparound, kernel thermal profiles, GPU targets with
  locked-clock fallback and profiles with a `Draft → Confirmed → BootValidated` lifecycle.
- `ufo-core`: safety policy (`safety.toml`) with safe defaults, fail-closed validation and the
  intersection of hardware, policy and firmware ceiling.
- `ufo-core`: synchronous HAL ports and pure state machines for the thermal watchdog,
  dead-man's-switch experiments, reconciliation with contention detection and boot restore.
- `ufo-hal`: sysfs adapters below an injectable root, discovering devices by name (never by
  volatile indices): `platform-profile` handler selection (preferring `alienware-wmi`), fans
  with boost control only through `alienware_wmi`, CPU/EC temperatures, MSR and MMIO RAPL zones
  with ordered PL1/PL2 writes and read-back, turbo toggle, AC detection and PCI display devices
  with their runtime power state.
- `ufo-hal`: discovery that assembles the core `Hardware` ports plus a diagnostics report,
  validated read-only on the real Dell G15 5530.
- `ufo-hal` (`test-support` feature): simulated Dell G15 5530 sysfs tree and an in-memory
  `MockHal` with write log, injected failures and ignored writes.
- `ufo-hal` (`nvml` feature, on by default): NVIDIA GPU adapter loading `libnvidia-ml.so.1` at
  runtime, with readings (power, temperature, graphics clock, configured and enforced power
  limits), capabilities and writes (power limit, locked clocks, reset). A guard checks the PCI
  runtime power state before every driver call, so a suspended dGPU is never woken, and opens
  the NVML session lazily. Validated read-only on the RTX 3050 Laptop of the G15 5530.
- `ufo-core`: GPU readings report the configured power limit next to the enforced one, which
  differ under NVIDIA Dynamic Boost.
- `ufo-telemetry`: 1-hour ring buffer for live views and a SQLite store (WAL,
  `synchronous=NORMAL`, incremental auto-vacuum, versioned migrations, mode 0600) with metrics
  registered on first use, batched writes and a bounded backlog that survives database
  failures.
- `ufo-telemetry`: idempotent 1-minute and 1-hour rollups with count-weighted averages and
  watermarks that late samples rewind; retention of 24 h / 30 d / 365 d that never deletes
  data before its rollup; queries at raw, 1m, 5m, 15m and 1h with a point cap; and an event log
  for discrete state changes. About 37 MB in steady state with 8 metrics.
- `ufo-core` (`dbus` feature): D-Bus wire types for state, capabilities and telemetry.
- `ufod` (read-only, phase 6a): hardware actor thread, 1 Hz sampler feeding telemetry and the
  `Sample` signal, `Manager` (`GetState`, `GetCapabilities`, `StateChanged`) and `Telemetry`
  (`Recent`, `Query`, `Events`, `ListMetrics`) interfaces with typed errors, events for observed
  profile and power-source changes, fail-closed loading of `safety.toml`, detection of
  conflicting services through systemd (an active `awccd` forces observe-only), journald logging
  and systemd readiness and watchdog notifications. `--bus session --observe-only` runs it
  without root.
- `ufod` (control, phase 6b): profiles (built-in firmware profiles and user profiles with the
  `Draft → Confirmed → BootValidated` lifecycle), ordered apply transaction with rollback,
  experiments with a persisted dead-man's switch (deadline, revert, watchdog, suspend,
  shutdown and crash recovery), thermal watchdog falling back to `balanced`, reconciliation of
  external changes with contention detection, firmware power ceiling learned per BIOS version,
  boot restore behind a sentinel, G-Mode toggle, polkit authorization checked before the
  control lock and a rate limit on mutating calls.
- `ufo-hal`: the discovery report includes the machine model and the BIOS version.
- `ufoctl`: `status`, `caps`, `gmode toggle`, `events`, `restore-defaults`,
  `profile list|show|apply|save|try|delete|boot-validate`, `experiment start|confirm|revert`,
  `telemetry tail|query|metrics` and `doctor`, all with `--json`. On a terminal, experiments
  ask whether to keep the settings before the deadline. `doctor` reports the daemon state,
  kernel modules, platform-profile handlers, the tuned CPU frequency floor, NVML and
  conflicting services. It refuses to run as root.
- `ufo-gui`: desktop interface in Tauri v2 with a live dashboard (stat tiles and temperature,
  power and fan charts from live samples or rollups up to 7 days), profiles with apply, try,
  boot restore and delete, a settings form bounded by the effective limits, an experiment
  countdown with keep and revert, events, and diagnostics that can install the daemon package
  through PackageKit from the AppImage. It refuses to run as root and works around the
  WebKitGTK white screen on Wayland with NVIDIA.
- `ufo-core`: shared D-Bus client proxies (`dbus-client` feature) and TypeScript declarations of
  the wire types (`ts` feature).
- Packages: an `.rpm` (Fedora 40 or newer) and a `.deb` (Debian 13 or newer, Ubuntu 24.04 or
  newer) with the daemon, the CLI, the desktop interface, the systemd unit, the polkit actions,
  the bus policy and activation file, `/etc/ufo/safety.toml` as a configuration file, the
  desktop entry and icons; their scripts enable ufod on installation, restart it on upgrades and
  stop it, rolling back any experiment, before removal. An AppImage carries the interface alone.
  `packaging/build.sh` builds all three. Installation and removal were tested in Fedora 45,
  Debian 13 and Ubuntu 24.04 containers.
- Packaging: hardened `ufod.service` (exposure 1.3 in `systemd-analyze security`), polkit
  actions, system bus policy, D-Bus activation file and the default `/etc/ufo/safety.toml`,
  checked against the code by tests; `docs/INSTALL.md` with manual installation, migration
  from AWCC and the validation steps on the hardware.
- Bilingual documentation: English by default, with a Portuguese (pt-BR) version alongside
  each document.

- Live control without a profile (ADR-015): the `SetManual` D-Bus method and `ufoctl set`
  (`--fan N=PERCENT|auto`, `--pl1/--pl2`, `--gpu-power`, `--gpu-clocks`, `--turbo`, `--auto`).
  Settings within the factory values apply at once; beyond them they run as an experiment. New
  polkit action `io.github.lucastelso.ufo.tune`, allowed to the active session.
- `ActiveProfileDto` and `ExperimentDto` carry their settings, and `LimitsDto` the thermal
  watchdog thresholds. These changes alter the D-Bus signatures: update the daemon, the CLI and
  the GUI together.
- `ufoctl` shows fan boost in percent as well as the raw value.
- GUI: live control on the dashboard (fan boost in percent, PL1/PL2, GPU power and clock cap,
  Turbo), applied when a slider is released; a (?) explanation next to every concept; English
  and Brazilian Portuguese, following the system locale with an override in the sidebar; time
  axes with spaced, round ticks and the date on a second line; dashed watchdog and PL1 lines
  on the charts; tiles with the current limit, fan mode and a warning near the watchdog
  threshold; the services table explains what each service does and whether it matters.
- README with the app icon, screenshots in light and dark mode, the supported hardware and a
  diagram of how the pieces fit together.

### Fixed

- Services that are not installed (such as `power-profiles-daemon` on Fedora, which ships
  `tuned-ppd` instead) were reported as `inactive`; ufod, `ufoctl doctor` and the GUI now report
  them as not installed. `AgentDto` gained an `installed` field.

[Unreleased]: https://github.com/lucastelso/ufo/compare/v0.7.0...HEAD
[0.7.0]: https://github.com/lucastelso/ufo/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/lucastelso/ufo/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/lucastelso/ufo/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/lucastelso/ufo/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/lucastelso/ufo/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/lucastelso/ufo/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/lucastelso/ufo/releases/tag/v0.1.0
