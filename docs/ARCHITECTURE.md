# ufo architecture

**English** | [Português (Brasil)](ARCHITECTURE.pt-BR.md)

Architecture decision records (ADRs), D-Bus contract and threat model. The hardware findings
behind each decision are in `HARDWARE_DISCOVERY.md`; the relationship with AWCC is in
`AWCC_PARITY.md`.

## 1. Overview

```text
 User session (unprivileged)                       root — ufod.service (systemd, sandbox)
 ┌──────────────┐  ┌──────────────┐               ┌─────────────────────────────────────────────┐
 │ ufoctl (CLI) │  │ ufo-gui      │  system       │ ufod                                        │
 │              │  │ (Tauri v2)   │──D-Bus───────▶│  zbus ─▶ polkit ─▶ validation (ufo-core)    │
 └──────────────┘  └──────────────┘  io.github.   │              │                              │
                                     lucastelso.  │              ▼                              │
                                     Ufo1         │  hardware actor (serializes all I/O)        │
                                                  │   ├─ ufo-hal/sysfs: hwmon, powercap,        │
                                                  │   │   platform-profile, intel_pstate        │
                                                  │   └─ ufo-hal/nvml: libnvidia-ml.so.1        │
                                                  │  1 Hz sampler ─▶ ring buffer ─▶ Sample sig. │
                                                  │              └─▶ ufo-telemetry (SQLite WAL) │
                                                  │  watchdog · experiments · reconciler        │
                                                  └─────────────────────────────────────────────┘
```

### 1.1 Crates and dependencies

| Crate | Depends on | Rules |
|---|---|---|
| `ufo-core` | — | pure domain, no I/O; newtypes, safety policy, HAL ports (traits), state machines, D-Bus DTOs (`dbus` feature) |
| `ufo-hal` | `ufo-core` | sysfs/NVML adapters; injectable `sysfs_root`; `MockHal` and fixtures behind the `test-support` feature |
| `ufo-telemetry` | `ufo-core` | ring buffer, SQLite, rollups and retention; time comes in as a parameter |
| `ufo-daemon` (`ufod`) | core, hal, telemetry | orchestration: D-Bus, polkit, hardware actor, periodic tasks |
| `ufo-cli` (`ufoctl`) | `ufo-core` | D-Bus client; refuses to run as root |
| `ufo-gui` (Tauri) | `ufo-core` | D-Bus client; refuses to run as root |

Libraries use `thiserror` and binaries use `anyhow`. `unwrap`/`expect` are forbidden outside
tests (workspace lint).

### 1.2 Runtime paths

| Path | Owner / mode | Contents |
|---|---|---|
| `/etc/ufo/safety.toml` | root, 0644 | hard limits; editable only as root, never over D-Bus |
| `/var/lib/ufo/telemetry.db` | root, 0600 | time series (SQLite WAL) |
| `/var/lib/ufo/profiles/*.toml` | root, 0600 | user profiles and their status |
| `/var/lib/ufo/firmware-ceiling.json` | root, 0600 | power ceiling learned from the firmware, per BIOS version |
| `/var/lib/ufo/baseline.json` | root, 0600 | firmware values captured before ufo's first write in the boot, + `boot_id` |
| `/var/lib/ufo/last-profile.json` | root, 0600 | last profile or manual settings the user kept, candidate for boot restore |
| `/var/lib/ufo/fan-curves.json` | root, 0600 | fan speeds measured per boost |
| `/var/lib/ufo/cooling-curves.json` | root, 0600 | fan curves drawn by the user, in percent of each fan's scale (`version: 2`) |
| `/var/lib/ufo/fan-hold.json` | root, 0600 | exists while ufod holds `custom`; how to release the fans |
| `/var/lib/ufo/settings.json` | root, 0600 | daemon choices: "remember my mode" and the G key |
| `/var/lib/ufo/experiment.json` | root, 0600 | snapshot of the running experiment + `boot_id` |
| `/var/lib/ufo/boot-sentinel.json` | root, 0600 | boot restore sentinel |
| `/usr/lib/systemd/system/ufod.service` | — | hardened unit |
| `/usr/share/dbus-1/system.d/io.github.lucastelso.Ufo1.conf` | — | bus policy |
| `/usr/share/dbus-1/system-services/io.github.lucastelso.Ufo1.service` | — | activation through systemd |
| `/usr/share/polkit-1/actions/io.github.lucastelso.ufo.policy` | — | polkit actions |

## 2. ADRs

All accepted on 2026-12-06.

### ADR-001 — Kernel interfaces only; no `acpi_call`

- **Context:** AWCC 1.15.0 calls arbitrary ACPI methods through `acpi_call` using shell
  strings. The kernel `alienware-wmi` driver already exposes profiles (including G-Mode and
  `custom`), fan boost and sensors.
- **Decision:** use only kernel interfaces: the `platform-profile` class (the `alienware-wmi`
  handler, located by `name`), hwmon, powercap, `intel_pstate` and NVML. Never write to the
  legacy `/sys/firmware/acpi/platform_profile` file, which replicates the write to every
  handler.
- **Handler selection:** `alienware-wmi` when present; otherwise the only handler, if there is
  exactly one; with several unknown handlers, profiles stay read-only instead of writing to an
  arbitrary one. The legacy file is used only on kernels without the class.
- **Consequences:** models without kernel support run read-only; features the kernel does not
  expose stay out until the driver evolves.

### ADR-002 — Hexagonal, with a hardware actor

- **Context:** several sources compete for the hardware: D-Bus requests, the sampler, the
  watchdog, the reconciler and power events.
- **Decision:** ports are synchronous traits in `ufo-core` and adapters live in `ufo-hal`. In
  the daemon, one dedicated thread (the hardware actor) owns the HAL and processes commands in
  sequence, received over a channel. All discovery starts from names (`name` in hwmon and
  platform-profile, the `Mains` type in `power_supply`, the PCI vendor), never from indices.
- **Consequences:** no concurrent writes, deterministic ordering, simple transactions. Blocking
  I/O (sysfs, NVML FFI) does not stall the async runtime.

### ADR-003 — Pure state machines with injected time

- **Decision:** the Watchdog, Experiment, Reconciler and BootGuard live in `ufo-core` as state
  machines that receive `now` and the readings as parameters and return actions.
- **Consequences:** deterministic tests without a real clock. The daemon only wires these
  machines to timers and to the actor.

### ADR-004 — Ordered apply transaction, with rollback

- **Context:** the EC is suspected of reprogramming PL1/PL2 and the boosts on profile changes
  (confirmation in E1).
- **Decision:** apply in this order:
  1. snapshot of the current state;
  2. platform profile;
  3. settle delay (duration measured in E1);
  4. RAPL;
  5. turbo;
  6. fans;
  7. GPU.

  Every write is verified by read-after-write, with a tolerance of one hardware unit (measured
  in E3). On failure, roll back to the snapshot and return a structured error to the client.
- **Consequences:** applying a profile stops being a series of loose writes and becomes an
  atomic operation from the user's point of view.

### ADR-005 — Intel RAPL strategy

- **Context:** the MSR (`intel-rapl:N`) and MMIO (`intel-rapl-mmio:N`) zones coexist, and the
  effective limit is the lower of the two. `constraint_0_max_power_uw` (55 W) is below the
  factory PL1 (60 W).
- **Decision:**
  - Write only to the MSR zone. MMIO is read as an external ceiling, and the displayed
    effective value is the lower of the two.
  - The allowed range is the intersection of: the `safety.toml` floor and ceiling; the learned
    firmware ceiling (the highest value the firmware itself programmed, persisted per BIOS
    version), ignored when `allow_above_factory = true`; and the `PL2 ≥ PL1` rule.
  - `max_power_uw` is informational, never a ceiling.
  - Out-of-range requests are rejected and the error reports the effective range (no silent
    clamping).
  - `EACCES`/`EPERM` on write become `LockedByFirmware`/`PermissionDenied`.
  - Write order keeps `PL2 ≥ PL1` after each individual write: PL1 first, except when the new
    PL1 is above the PL2 currently programmed, in which case PL2 goes first.
- **Consequences:** lowering power always works while MMIO ≥ target. If an agent lowers MMIO,
  it shows up as an external ceiling, not as a ufo failure.

### ADR-006 — GPU: NVML loaded at runtime, locked clocks and an RTD3 guard

- **Decision:**
  - `nvml-wrapper` loads `libnvidia-ml.so.1` at runtime; without NVIDIA the capability simply
    does not exist.
  - The power limit must fit the dynamic `[min, max]` ∩ safety. If it returns `NotSupported` or
    has no effect (for example with `nvidia-powerd`), the fallback is locked clocks
    (`set_gpu_locked_clocks`).
  - Before any NVML call, check the dGPU `power/runtime_status` on PCI. If it is `suspended`,
    skip the call and use the EC temperature (`alienware_wmi/temp2`). If the state cannot be
    read, fail closed: no NVML call.
  - The NVML session opens lazily, only while the GPU is awake. Until then the port reports only
    the PCI identity as capabilities. `discover()` stays driver-free; the daemon attaches the
    GPU port explicitly with `Discovery::attach_nvml_gpu`.
  - Power-limit writes are read back through the configured limit. When the driver cannot report
    it (the RTX 3050 Laptop answers `N/A`), the write is accepted unverified and logged, as for
    locked clocks, which have no NVML getter.
  - **Open question:** whether an open NVML session keeps an RTD3-capable dGPU from suspending.
    RTD3 is disabled on the development host, so this needs another machine; if it does, the
    mitigation is to close the session while the GPU is idle.
- **Consequences:** GPU control stays deterministic on laptops with Dynamic Boost, and
  telemetry never keeps the dGPU from sleeping.

### ADR-007 — External agents and reconciliation

- **Context:** `awccd`, `thermald --adaptive`, `tuned-ppd` (KDE slider, AC/battery switch) and
  `nvidia-powerd` write to the same hardware.
- **Decision:**
  - **Detection:** through the systemd D-Bus API (`GetUnit`/`ActiveState`), without
    subprocesses.
  - **`awccd` active:** ufod stays observe-only and refuses writes.
  - **Platform profile changed externally:** `follow` by default. ufod records an
    `ExternalOverride` event and re-applies the other knobs of the active profile; `reassert`
    is optional.
  - **RAPL, turbo or GPU drift:** re-apply with exponential backoff. After N reverts within a
    window, enter `Contended { agent }`, stop insisting and report it in the UI.
  - The parameters live in `[reconcile]` in `safety.toml`.
- **Consequences:** no write "war" with the firmware or with tuned, and the user sees who is
  overriding what.

### ADR-008 — Telemetry

- **Decision:**
  - **Sampling:** 1 Hz into a ring buffer of 3600 samples.
  - **Database:** SQLite in WAL mode (`synchronous=NORMAL`, `auto_vacuum=INCREMENTAL`,
    migrations through `user_version`).
  - **Schema:** `metrics(id, key, unit)` plus narrow `WITHOUT ROWID` tables keyed by
    `(metric_id, ts)`: `samples_raw` (value), `samples_1m` and `samples_1h` (`avg`, `min`,
    `max`, `count`).
  - **Writes:** batched every 10 s. A failed write keeps the backlog for the next flush; the
    backlog is capped at 10 minutes, after which the oldest unsaved samples are dropped.
  - **Rollups:** idempotent, with a watermark in `rollup_state`; the average is weighted by
    count. Buckets are recomputed from their source and replaced. A sample older than the
    watermark rewinds it, and so does a wall clock that moved backwards, so late data is
    re-aggregated. Maintenance always flushes before rolling up.
  - **Retention:** 24 h / 30 d / 365 d, and 365 d for events. Raw samples and minutes are never
    deleted before they have been rolled up.
  - **Discrete state** (profile, power source, experiments, watchdog, external overrides): an
    `events` table, written immediately rather than batched.
  - **Queries:** raw, 1m, 5m, 15m (aggregated from `samples_1m`) and 1h, with a point cap.
    Exceeding the cap is an error asking for a coarser granularity, never a silent truncation.
    The bucket containing the start of the range is returned whole.
  - **File:** created with mode 0600; the `-wal` and `-shm` files inherit it.
- **Consequences:** 36.9 MB measured in steady state with 8 metrics (24 h raw, 30 d of
  minutes, 365 d of hours), negligible SSD wear, and dynamic metrics (a variable number of fans)
  without schema changes. A 10-second flush (80 values) takes about 0.1 ms, and the
  incremental per-minute rollup and the prune about 0.2 ms each.

### ADR-009 — Typed D-Bus API

- **Decision:**
  - DTOs with `zvariant::Type` in `ufo-core` (`dbus` feature), shared by the daemon, the CLI and
    the GUI.
  - No received string ever becomes a command; every input is converted into newtypes and
    validated by the policy before reaching the actor.
  - Mutating operations are rate-limited and use a bounded queue.
- **Consequences:** the AWCC class of flaw (command injection as root) does not exist by
  construction.

### ADR-010 — Profiles and safe boot

- **Decision:**
  - Built-in profiles (the firmware profiles) plus user profiles in `/var/lib/ufo/profiles/`.
  - Statuses `Draft → Confirmed → BootValidated`. `Confirmed` requires surviving a confirmed
    experiment; `BootValidated` is an explicit user flag.
  - At startup, only a `BootValidated` profile may be restored, unless the user turned on
    "remember my mode" (ADR-016).
  - Restarting the daemon is not a boot: the hardware still has the settings. The last mode
    carries the `boot_id` in which it was chosen, and within that boot ufod always takes it up
    again, so reconciliation and the watchdog guard it. If it cannot, because the profile was
    edited or is refused, the firmware values come back.
  - Before restoring at boot, the daemon writes a sentinel with the `boot_id` and removes it
    after a few stable minutes. If it finds a sentinel from an earlier boot, it does not
    restore and records the event.
  - Switching settings returns the knobs the previous ones changed, and the new ones leave
    alone, to the firmware baseline (captured before ufo's first write in the boot), best
    effort.
  - Stopping the daemon in order clears the sentinel: restarting the computer soon after a boot
    is not a failure.
  - After a boot that died before the sentinel was cleared, the last mode is forgotten,
    so the next boots do not retry it either.
- **Consequences:** an unstable profile never ends up in a boot loop.

### ADR-011 — Crash-resistant experiments

- **Decision:**
  - The snapshot is written atomically (temporary file + `fsync` + `rename`) before applying,
    together with the `boot_id`.
  - Default timeout of 30 s; without confirmation, roll back.
  - Daemon restarted within the same boot: roll back. New boot: discard the snapshot (the
    firmware is already back to its defaults) and record it.
  - logind `PrepareForSleep(true)` with an active experiment: roll back before suspending,
    while a delay inhibitor keeps the machine awake. After resume, confirmed profiles are
    re-applied. Stopping the daemon also rolls back.
  - Restoring values ufo itself changed (rollback, watchdog, suspend, shutdown, crash recovery)
    is always allowed; observe-only mode only refuses new changes.
  - A rollback that cannot restore every knob keeps the snapshot for recovery, and new
    experiments are refused until `RestoreFirmwareDefaults` succeeds.
- **Consequences:** no experimental value survives a crash, restart or suspend without explicit
  confirmation.

### ADR-012 — Thermal watchdog

- **Decision:**
  - Configurable thresholds: CPU ≥ 95 °C or GPU ≥ 86 °C sustained for 10 s.
  - Acts only while an experiment or a custom profile is applied. With firmware profiles, the
    firmware itself provides protection.
  - On trip: abort the experiment, apply `balanced` with the firmware limits, emit
    `WatchdogTripped`, record it in the log and telemetry, and enter a cooldown.
  - Recovery requires staying below `threshold − hysteresis`.
  - Missing sensors during an experiment count as an abort condition.
- **Consequences:** freedom to experiment, with a testable safety net.

### ADR-013 — G key with in-kernel filtering

- **Decision:**
  - udev maps the G key scancode (104 on the AT keyboard) to `KEY_PERFORMANCE`. systemd 258 and
    later ship that rule for every Dell and Alienware; the packages carry it for older versions.
  - The daemon opens only the internal keyboard, found by its bus and by having that key, and
    applies `EVIOCSMASK` twice: one mask lets key events through and drops scancodes, the other
    lets `KEY_PERFORMANCE` through and drops the other keys. It then empties the queue, so
    nothing typed between opening the device and filtering it is read either. Without the filter
    the device is closed.
  - A press toggles G-Mode without asking polkit: whoever presses it sits at the machine. 300 ms
    debounce, and presses during the switch are dropped.
  - On by default, as in AWCC. `SetGKey` turns it off, and then the keyboard is not even open.
- **Consequences:** parity with AWCC without turning a root daemon into a potential keylogger.
  The unit allows that one keyboard, read-only. The `ioctl` calls in `ufo-hal` and the
  registration of the descriptor in `ufo-daemon` are the only `unsafe` code of the daemon.

### ADR-014 — GUI in Tauri v2

- **Decision:**
  - React/TS (Vite) with uPlot. The app's Rust backend uses `zbus` on the system bus and
    forwards events to the frontend.
  - No `shell`/`fs` plugins; strict CSP; refuses to run as root.
  - At the start of `main`, if NVIDIA + Wayland are detected and the user has not set the
    variable, set `WEBKIT_DISABLE_DMABUF_RENDERER=1` (works around the WebKitGTK white screen).
  - The AppImage contains only the GUI and, without an installed daemon, shows diagnostics and
    an installation assistant through PackageKit (D-Bus/polkit, no subprocess): the user picks
    the downloaded ufo `.rpm`/`.deb` in a file dialog (`dialog:allow-open`) and
    PackageKit installs it after polkit authentication.
  - The Rust side only bridges: one bus connection, daemon availability through
    `NameOwnerChanged`, signals forwarded as Tauri events, and errors returned with the daemon's
    error kind. The D-Bus proxies are shared with the CLI (`ufo-core`, `dbus-client` feature).
  - TypeScript types are generated from the Rust types with `ts-rs` (`ufo-core` `ts` feature);
    a test fails when `apps/gui/src/bindings.ts` is stale.
  - Release builds enable the `custom-protocol` feature to embed the frontend; without a built
    frontend, `build.rs` provides a placeholder page so the cargo quality gate needs no npm.
  - Outside Tauri, a clearly labeled demo backend serves synthetic data for frontend work.
- **Consequences:** rich UI and charts, at the cost of more RAM and a WebKitGTK dependency.

### ADR-015 — Live control and the factory envelope

- **Context:** AWCC changes fan speed on the spot, and users expect the same for fans and power
  limits without saving a profile. Invariant 4 asks for a confirmation timer on experimental
  changes.
- **Decision:**
  - `SetManual(spec)` replaces the manual settings with the complete set of knobs the caller
    wants. An empty spec hands every knob back to the firmware.
  - A spec *within the factory envelope* applies at once, like a confirmed profile. The
    envelope holds what the firmware itself programs: the learned CPU ceiling (or the boot
    baseline), the driver's default GPU power limit and the boot turbo state. Within it means
    PL1/PL2 and GPU watts at or below those values, turbo off or as found; fan boost (added to the
    EC curve) and locked clocks (a cap) always qualify. A knob whose factory value is unknown
    never does.
  - Anything beyond the envelope (only possible when an administrator sets
    `allow_above_factory = true`, or for a GPU limit above its default) runs as an experiment
    with the usual timer and needs the `experiment` polkit action as well.
  - A new request replaces a running ad-hoc experiment by rolling it back first, so a snapshot
    never mixes two requests. Trying a saved profile blocks manual changes until it ends.
  - Manual settings arm the thermal watchdog like any custom setting, are reconciled like a
    profile and are restored at boot only with "remember my mode" (ADR-016).
- **Consequences:** sliders in the GUI and `ufoctl set` work without a password and without a
  countdown in the common case, while changes that could heat the machine beyond its factory
  behaviour keep the dead-man's switch.

### ADR-016 — Remember my mode

- **Context:** users expect the mode they chose to survive a restart. Marking each profile for
  boot was easy to miss and did not cover live control. Restoring alone is not enough either:
  tuned applies its profile about a second after ufod starts, and KDE applies the power mode of
  its settings at login, both of which the `follow` policy (ADR-007) used to accept.
- **Decision:**
  - One switch, off by default, changed with `SetRememberMode` under `manage-profiles`. Turning
    it on is the explicit mark that invariant 4 asks for, given once for everything the user
    keeps.
  - ufod records the last mode on every choice of the user: a profile by name, or the manual
    settings themselves. Changes made by other programs, the desktop slider included, are
    followed as before but not recorded.
  - With the switch on, confirmed profiles and manual settings are restored like boot-validated
    profiles: revalidated, applied in a transaction, guarded by the sentinel and the thermal
    watchdog. Drafts and unconfirmed experiments never are. A watchdog trip, a failed boot and
    returning to the firmware values erase the record.
  - For 60 s after the restore, and again after each desktop login (logind `SessionNew`, class
    `user`, type `wayland` or `x11`), a platform profile changed by another program is put back
    instead of followed, with the usual backoff and contention limit. Choosing anything in ufo
    ends the hold.
  - The switch has its own methods instead of a field in `State`, whose wire format is
    positional, so an older interface keeps working with a newer daemon.
- **Consequences:** the mode survives restarts and package upgrades. Moving the desktop slider
  within a minute of logging in has no lasting effect while a restored mode is held. If the
  NVIDIA driver is not loaded when ufod starts, a mode with GPU settings is refused for that boot
  and kept for the next one.

### ADR-017 — Fan speed estimates are measured

- **Context:** a boost in percent says little about the resulting speed. The formula in the kernel
  documentation is linear up to 255, but the G15 5530 reaches full speed at 100.
- **Decision:**
  - ufod records the speed at which each fan settles per boost, only in the `custom` profile and
    after 30 s without a change, smoothed over time and saved when it moves by 100 RPM.
  - Points measured beforehand for a model fill the gaps until ufod has its own. They are data,
    looked up by the machine name, and any measurement nearby replaces them.
  - `GetFanEstimates` returns one speed per 5 % of boost, interpolated and never decreasing;
    `None` below the lowest boost known. The estimates inform the user and never drive control.
- **Consequences:** the sliders show a minimum, a maximum and the expected speed, and say when
  more boost changes nothing. On an unmeasured model they appear after the first minutes of use.
  On automatic the fan follows its curve (ADR-019), so no single speed is estimated.

### ADR-018 — Tray icon and closing the window

- **Context:** users want the app at hand without a window. GNOME shows no tray icons without an
  extension, and an app hidden with no icon could not be reached again.
- **Decision:**
  - The icon speaks StatusNotifierItem over D-Bus (Tauri's `linux-ksni` backend), so packages need
    no libappindicator.
  - Closing the window destroys it instead of hiding it, which frees the web view's memory; the
    icon or a second launch builds it again. `tauri-plugin-single-instance` keeps one process.
  - ufo checks for a tray host at that moment. Without one, or with the preference off, closing
    the window quits.
  - The menu applies profiles with the same `ApplyProfile` call as the window, under the same
    polkit rules. The web view sends the translated texts.
  - While there is no window, watchdog trips and failed switches become desktop notifications.
- **Consequences:** ufod never depends on the app, so quitting it changes nothing on the hardware.
  After a package upgrade, a copy waiting in the tray stays on the old version until it quits.

### ADR-019 — Fan curves in software

- **Context:** a fan can only be boosted in the `custom` profile, and there the G15 5530 keeps a
  fan without boost at about 2300 RPM whatever the temperature, at least between 39 and 54 °C
  (E2). "Automatic" was therefore automatic only in the firmware profiles.
- **Decision:**
  - While ufo holds `custom`, every fan without a boost of its own follows a curve: boost by
    temperature of the CPU, the GPU or the hotter of both. This belongs to the fan, not to a
    profile, so the settings of profiles and the D-Bus types stay as they were.
  - A curve has 2 to 8 points with rising temperatures and a boost that never falls. Every fan has
    a default one, chosen by what its label says it cools.
  - Once per sample: the reading is smoothed, a higher boost is applied after at most 2 s, and a
    lower one 3 °C later, 10 points every 10 s. Steps of 5 % keep writes to the firmware rare.
  - Guardrails above the curve: full boost within 5 °C of a watchdog threshold, on either chip,
    and when the sensor is lost. The watchdog stays armed, since `custom` is a custom setting.
  - A curve can only add to the speed the fan would have without it, so changing one needs the
    `tune` action, like live control within the factory values.
  - If ufod ends, nobody follows the curve. While it holds `custom` it keeps `fan-hold.json`, and
    `ExecStopPost` runs `ufod --release-fans`, which returns to the firmware profile of the boot
    unless another program has changed the profile since. A restarted ufod takes the mode up
    again (ADR-010).
- **Consequences:** the fans react to heat in every mode ufo offers, also after a crash of the
  daemon. The default curves come from the measurements of one model; on others they are a careful
  guess the user can redraw.

### ADR-020 — A boost in percent is of what the fan can do

- **Context:** the kernel interface takes a boost from 0 to 255, and ufo showed it as 0 to 100 %.
  The G15 5530 already runs at full speed from about 100, so the upper 60 % of every slider and
  curve changed nothing, and the useful part was coarse.
- **Decision:**
  - Each fan has a scale: 0 % is no boost, 100 % the lowest raw boost from which the fan runs
    within 2 % of its fastest known speed, rounded up to a multiple of 5 so that it does not move
    with every measurement. It comes from the measurements and reference points of ADR-017; a
    fan nothing is known about keeps 255.
  - Settings, profiles and `SetManual` keep raw boosts, so a profile means the same after an
    update. A raw boost above 100 % reads as 100 %.
  - Fan curves are in percent of the scale. The 0.6.0 file, in percent of 255, is converted once
    and rounded up, so no fan gets slower; `cooling-curves.json` now carries `version: 2`.
  - The guardrails of the curves (near a watchdog threshold, a lost sensor) still write 255: a
    wrong scale must not weaken them.
  - `GetFanScales` gives the scale and the speed at every 5 % of it. `GetFanEstimates` stays, on
    the old 0 to 255, for interfaces from before 0.7.0.
  - Below 0 % the firmware only offers stopping the fan (the `pwm` 0 of `dell_smm`), which ufo
    does not write.
- **Consequences:** sliders move in steps of 1 %, about 27 RPM on the G15 5530, across the whole
  range that matters. The scale may still move by a step while ufod learns a new machine.

## 3. D-Bus contract (draft v1)

- **Name:** `io.github.lucastelso.Ufo1`
- **Object:** `/io/github/lucastelso/Ufo1`

### `io.github.lucastelso.Ufo1.Manager`

| Member | Kind | Authorization |
|---|---|---|
| `GetState() → State` | method | open |
| `GetCapabilities() → Capabilities` | method | open |
| `GetLimits() → Limits` | method | open |
| `GetFanEstimates() → a(y, aau)` | method | open; on 0–255, for clients before 0.7.0 |
| `GetFanScales() → a(yyaau)` | method | open: fan, raw boost at 100 %, RPM at each 5 % |
| `GetFanCurves() → a(ysa(yy)b)` | method | open: fan, sensor, points (°C, %), default |
| `SetFanCurve(fan: y, sensor: s, points: a(yy))` | method | `…ufo.tune`; no points restores the default |
| `ListProfiles() → a(Profile)` | method | open |
| `ApplyProfile(name: s)` | method | `…ufo.apply-profile` |
| `ToggleGMode()` | method | `…ufo.apply-profile` |
| `RestoreFirmwareDefaults()` | method | `…ufo.apply-profile` |
| `SetManual(spec: ProfileSpec, timeout_s: u) → (mode: s, id: s)` | method | `…ufo.tune`, plus `…ufo.experiment` beyond the factory values |
| `StartExperiment(spec: ProfileSpec, timeout_s: u) → id: s` | method | `…ufo.experiment` |
| `TryProfile(name: s, timeout_s: u) → id: s` | method | `…ufo.experiment` |
| `ConfirmExperiment(id: s)` | method | whoever started the experiment, or `…ufo.experiment` |
| `RevertExperiment(id: s)` | method | open (reverting is always safe) |
| `SaveProfile(name: s, spec: ProfileSpec)` / `DeleteProfile(name: s)` | method | `…ufo.manage-profiles` |
| `SetBootValidated(name: s, value: b)` | method | `…ufo.manage-profiles` |
| `GetRememberMode() → b` | method | open |
| `SetRememberMode(value: b)` | method | `…ufo.manage-profiles` |
| `GetGKey() → (bbs)` | method | open: enabled, available, problem |
| `SetGKey(value: b)` | method | `…ufo.manage-profiles` |
| `StateChanged(State)` | signal | — |
| `ExperimentStarted(id: s, deadline_ms: x)` / `ExperimentEnded(id: s, outcome: s, reason: s)` | signal | — |
| `WatchdogTripped(sensor: s, temp_mc: i, sustained_s: u)` | signal | — |
| `ExternalOverride(knob: s, expected: s, observed: s, agent: s)` | signal | — |

- `timeout_s = 0` uses the policy default. `ExperimentEnded.outcome` is `confirmed` or
  `rolled_back`, with the reason (`timeout`, `user_revert`, `watchdog`, `suspend`,
  `shutdown`, …). `WatchdogTripped.temp_mc` is -1 when a sensor stopped reporting.
- A draft profile cannot be applied: `TryProfile` runs it as an experiment, and confirming it
  marks the profile `Confirmed`. Built-in firmware profiles always apply directly.
- `Limits` carries the effective ranges (CPU PL1 range and PL2 maximum, GPU power range, clock
  floor and maximum, minimum fan boost, experiment timeouts) or why CPU limits are unavailable.
- Authorization is checked before the control lock is taken, because polkit may wait for a
  password while the watchdog keeps running.

### `io.github.lucastelso.Ufo1.Telemetry`

| Member | Kind |
|---|---|
| `Sample(ts_ms: x, values: a(sd), profile: s, power_source: s)` | signal at 1 Hz |
| `Recent(seconds: u) → a(Sample)` | method (ring buffer) |
| `Query(metrics: as, from: x, to: x, granularity: s) → a(Series)` | method |
| `Events(since: x, limit: u) → a(Event)` | method |
| `ListMetrics() → a(Metric)` | method |

Metric keys: `cpu.temp`, `gpu.temp`, `cpu.power`, `gpu.power`, `fan.<id>.rpm` and
`fan.<id>.pct`. Granularities: `raw`, `1m`, `5m`, `15m` and `1h`.

### Errors

`io.github.lucastelso.Ufo1.Error.`{`NotAuthorized`, `SafetyViolation`, `Unsupported`,
`ObserveOnly`, `Busy`, `NotFound`, `Hardware`, `Contended`, `InvalidArgs`, `Internal`}.
`SafetyViolation` carries the effective allowed range. `InvalidArgs` covers malformed input
(unknown granularity, invalid metric key, inverted range, too many points); `Internal` covers
daemon-side failures such as the telemetry database.

### Wire encoding

The DTOs live in `ufo-core` (`dbus` feature, module `ufo_core::dbus`). Physical values travel as
plain numbers in fixed units (W, °C, MHz, RPM, %), timestamps as Unix milliseconds (`x`) and
`Option<T>` as an array of zero or one element (`a…`). `State` holds slow-changing state only
(profile, power source, turbo, RAPL limits per interface and effective, fan boosts, GPU limits,
observe-only reasons and conflicting services); fast readings travel in `Sample`. `StateChanged`
is emitted only when `State` differs from the last one published.

### Polkit

| Action | `allow_any` | `allow_inactive` | `allow_active` |
|---|---|---|---|
| `io.github.lucastelso.ufo.apply-profile` | `auth_admin` | `auth_admin` | `yes` |
| `io.github.lucastelso.ufo.tune` | `auth_admin` | `auth_admin` | `yes` |
| `io.github.lucastelso.ufo.experiment` | `auth_admin` | `auth_admin` | `auth_admin_keep` |
| `io.github.lucastelso.ufo.manage-profiles` | `auth_admin` | `auth_admin` | `auth_admin_keep` |

`allow_active=yes` on `apply-profile` allows switching between already confirmed profiles
without a password, which enables the gamemode integration; `allow_active=yes` on `tune` does
the same for live settings within the factory values (ADR-015). Local administrators can adjust
this through `/etc/polkit-1/rules.d`.

## 4. `safety.toml` (draft)

Final values and validation are defined in Phases 2 and 8. The ceilings below are generic outer
bounds: with `allow_above_factory = false`, the learned firmware ceiling prevails.

```toml
[cpu]
pl1_min_w = 15.0            # below this the system may hang from extreme throttling
pl1_max_w = 120.0
pl2_max_w = 160.0
allow_above_factory = false

[gpu]
power_min_w = 35.0          # NVML reports a 1 W floor, which is not usable in practice
power_max_w = 120.0
clock_floor_mhz = 600       # lowest locked-clock maximum accepted

[watchdog]
cpu_critical_c = 95
gpu_critical_c = 86
sustain_s = 10
hysteresis_c = 3
cooldown_s = 60

[experiment]
default_timeout_s = 30
max_timeout_s = 300

[reconcile]
interval_s = 5
max_reverts = 3
window_s = 300
platform_profile = "follow" # follow | reassert
```

If the file exists but is invalid, the daemon **fails closed**: it stays observe-only and
reports the error.

## 5. Threat model

**Assets:** thermal integrity of the hardware; system stability; user privacy (keyboard input);
integrity of the root process; telemetry data (low sensitivity).

**Actors:** a malicious process in the user session; other local users; hostile content in the
GUI webview; corrupted profile or state files. There is no network surface: the daemon only
listens on the system bus.

**Trust boundaries:** the D-Bus bus (user → root); sysfs and drivers (kernel); `libnvidia-ml`
(closed-source FFI running as root); `/etc/ufo` and `/var/lib/ufo`, both root-only.

| # | Threat | Mitigation |
|---|---|---|
| T1 | Command injection as root (the AWCC class) | no shell or subprocess; typed API; newtypes |
| T2 | Out-of-range values damage the hardware or hang the system | intersection of hardware ∩ `safety.toml` ∩ firmware; explicit rejection; watchdog; experiments with rollback; safe boot |
| T3 | Unauthorized control (other users, background apps) | polkit per action; password-free only for confirmed profiles in the active session |
| T4 | Denial of service through request flooding | rate limit, single-flight actor, bounded queues, point cap on queries |
| T5 | Keylogging through the G key feature | `EVIOCSMASK` in the kernel; feature can be disabled; no input is logged |
| T6 | Tampered profile or state files | state directory 0700 root; validated parsing; fail closed |
| T7 | XSS or webview compromise | unprivileged GUI, no `shell`/`fs` plugins, strict CSP; the daemon re-validates everything |
| T8 | Supply chain | `Cargo.lock` and `package-lock.json` under version control; minimal dependencies; license auditing |
| T9 | Blast radius of a compromised daemon (including through NVML FFI) | `ProtectSystem=strict`, minimal `ReadWritePaths`, `PrivateNetwork`, `DevicePolicy=closed`, minimal `CapabilityBoundingSet` and `SystemCallFilter`, `NoNewPrivileges` |
| T10 | Oscillation from fights with firmware or other agents | backoff and the `Contended` state (ADR-007) |
| T11 | Path traversal through sysfs names | paths built only from entries discovered under `sysfs_root`; names validated |
| T12 | An experiment surviving reboot or suspend | `boot_id` in the snapshot and rollback on `PrepareForSleep` (ADR-011) |

**Residual risks:** polkit rules loosened by the administrator; firmware or EC bugs; the NVML
library is closed-source code running as root (mitigated by the sandbox).

## 6. Observability

`tracing` with `tracing-journald` when stderr is the journal (the `JOURNAL_STREAM` device and
inode match stderr; the variable alone is inherited by child processes) and
`tracing-subscriber` (fmt) otherwise. Messages carry their details inline, because `journalctl`
shows only the message by default. The level comes from `UFOD_LOG` (`EnvFilter` syntax). The
systemd watchdog is fed only while samples keep arriving, so a stuck hardware thread gets the
daemon restarted. Relevant events (profiles, experiments,
watchdog, external overrides, power source) also go to the telemetry `events` table, which the
CLI and the GUI can query.
