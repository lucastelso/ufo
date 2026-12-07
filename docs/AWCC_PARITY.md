# Functional parity with AWCC 1.15.0

**English** | [Português (Brasil)](AWCC_PARITY.pt-BR.md)

Reference: [tr1xem/AWCC](https://github.com/tr1xem/AWCC), tag `v1.15.0` (commit `e2393eb`),
the same version installed on the development machine (`/usr/bin/awcc` + `awccd.service`).

**Clean-room:** this document records only facts (interfaces, codes and observable behavior).
No AWCC code is copied or adapted. The local clone lives in `AWCC/`, outside version control.

## 1. How AWCC 1.15.0 works

- **Model identification:** reads `/sys/class/dmi/id/product_name` and looks the entry up in
  `/etc/awcc/database.json`, which holds three bitmaps (`featureSet`, `thermalModes` and
  `lightingModes`). G15 5530 entry: `featureSet=1111111`, `thermalModes=11001111`,
  `lightingModes=111111`.
- **Thermal control:** always through the ACPI method `\_SB.<prefix>.WMAX` via the `acpi_call`
  module. The prefix is `AMWW` on Intel, `AMW3` on AMD and `AMW1` on some models. The call
  becomes the shell string `pkexec sh -c 'echo "…" > /proc/acpi/call && cat /proc/acpi/call'`.
- **WMAX operations used:**
  - `0x14` (Thermal_Information): `0x0B` reads the current mode; `0x0C` reads a fan's boost
    (`0x32` = CPU, `0x33` = GPU).
  - `0x15` (Thermal_Control): `0x01` sets the mode code; `0x02` sets the boost.
  - `0x25` (Game_Shift_Status): flag sent before entering or leaving G-Mode.
- **Turbo Boost:** `echo [01] | sudo tee /sys/devices/system/cpu/intel_pstate/no_turbo` (or
  `cpufreq/boost` on AMD), forwarded to the daemon.
- **`awccd` daemon:** runs as root and listens on a Unix socket owned by UID 1000 (hard-coded).
  It runs through `popen` the received strings that pass a regex allowlist. It also reads the
  internal keyboard through evdev: `MSC_SCAN` 104 toggles G-Mode and 105 cycles the RGB
  brightness.
- **Lighting:** libusb control transfers (33-byte reports) to the USB devices `187c:0550`/`0551`
  (AW-ELC protocol).
- **`test-modes`:** writes every code from 0xA0 to 0xAB to the EC to discover supported modes.
- **GUI:** Dear ImGui (GLFW/OpenGL).

## 2. Feature-by-feature mapping

| AWCC feature | Command | AWCC mechanism | ufo equivalent | Phase |
|---|---|---|---|---|
| Query mode | `qm` | WMAX 0x14/0x0B | read the `alienware-wmi` profile; `ufoctl status` / `GetState` | 3, 6, 7 |
| Quiet | `q` | 0x15/0x01, 0xA3 | `quiet` profile | 3, 6, 7 |
| Balanced | `b` | 0xA0 | `balanced` profile | 3, 6, 7 |
| Performance | `p` | 0xA1 | `balanced-performance` profile | 3, 6, 7 |
| Battery Saver | `bs` | 0xA5 | `low-power` profile | 3, 6, 7 |
| Cool | `c` | 0xA2 | `cool` profile (not on the G15 5530) | 3, 6, 7 |
| Full Speed | `fs` | 0xA4 | `performance` profile on models without G-Mode | 3, 6, 7 |
| Manual | `m` | 0x00 | `custom` profile | 3, 6, 7 |
| G-Mode | `g` | 0x25 + 0x15/0x01, 0xAB | `performance` profile (the driver enables G-Mode) | 3, 6, 7 |
| Toggle G-Mode | `gt` | query + set | `ToggleGMode`: switches between `performance` and the previous profile; `ufoctl gmode toggle` | 6, 7 |
| Read boost | `cb`, `gb` | 0x14/0x0C | read `fanN_boost` on the `alienware_wmi` hwmon | 3, 7 |
| Set boost | `scb N`, `sgb N` | 0x15/0x02 | write `fanN_boost` (raw 0–255) inside a profile or experiment | 3, 6, 7 |
| Turbo Boost | `st`, `getturbo` | `sudo tee no_turbo` | direct write by the daemon, as a profile knob (`--turbo`) | 2, 3, 6, 7 |
| G key | (daemon) | evdev, `MSC_SCAN` 104 | evdev filtered in the kernel (hwdb + `EVIOCSMASK`) | 11a |
| Light key / brightness | (daemon) | evdev 105 + libusb | **out of scope** | — |
| RGB effects (`static`, `breathe`, `wave`, `bkf`, `spectrum`, `rainbow`, `defaultblue`, `lb*`) | several | libusb AW-ELC | **out of scope** | — |
| Device information | `device-info` | `database.json` | capabilities discovered at runtime; `ufoctl caps` | 7 |
| Mode test | `test-modes` | sweeps codes on the EC | replaced by reading the kernel `choices`, without writes | 3 |
| Zone test | `test-zones` | libusb | **out of scope** | — |
| Daemon without sudo | `-d` | socket + `popen` | `ufod`: typed D-Bus API + polkit + hardened systemd | 6, 8 |
| GUI | `-g` | ImGui | Tauri v2 + React/TS + uPlot | 9 |
| gamemode integration | `awcc g` / `awcc b` in `gamemode.ini` | CLI | `ufoctl profile apply performance` / `balanced` without a password (polkit `allow_active`) | 7, 8 |

Note on boost: AWCC labels the value as "%" (0–100), but the kernel ABI takes raw 0–255. The E2
experiment (`HARDWARE_DISCOVERY.md`) confirms how the EC interprets values above 100.

## 3. What ufo adds to the baseline

- CPU power limits (Intel RAPL PL1/PL2), with read-after-write, reconciliation and detection of
  interfaces locked by the firmware.
- GPU power limit through NVML, with a locked-clock fallback.
- `safety.toml`: the allowed range is the intersection of hardware and policy limits.
- Experiment mode with a dead-man's switch (automatic rollback after 30 s).
- Thermal watchdog, safe boot (only boot-validated profiles) and a boot sentinel.
- Time-series telemetry (1 Hz, per-minute and per-hour rollups, retention).
- Detection of competing agents (`thermald`, `tuned-ppd`, `nvidia-powerd`, `awccd`).
- Software fan curve (Phase 11b, subject to the E2 experiment).

## 4. Out of scope for v1

| Item | Reason |
|---|---|
| Lighting (RGB AW-ELC and backlight) | Decision of 2026-12-06. The test G15 5530 has no RGB controller, and KDE already controls the backlight through UPower. |
| Sweeping modes on the EC (`test-modes`) | Writes arbitrary codes to the EC; the kernel already reports the supported profiles. |
| Per-model `database.json` and ACPI prefixes | Replaced by discovery through the kernel drivers. |
| `acpi_call` | Removed by design (ADR-001 in `ARCHITECTURE.md`). |

## 5. Security model difference

In AWCC 1.15.0 the root daemon runs shell strings received over the socket. The allowlist uses
a regex with `.*` in the ACPI prefix part, which lets any UID 1000 process inject arbitrary
commands executed as root. ufo removes this class of flaw by construction:

- no string ever becomes a command;
- the D-Bus API is typed and every input is validated by newtypes in `ufo-core`;
- authorization goes through polkit;
- the daemon runs in a systemd sandbox.

Details in the threat model, in `ARCHITECTURE.md`.

## 6. Note on the local clone

The clone in `AWCC/` is at HEAD (`v1.19.0`+17). Between `v1.15.0` and HEAD the history mostly
adds new models to `database.json`, fixes ACPI prefixes and fixes the daemon (permissions,
double free, socket cleanup), with no new thermal features. The parity reference remains
`v1.15.0`.
