<p align="center">
  <img src="packaging/icons/ufo.svg" width="128" height="128" alt="ufo icon">
</p>

<h1 align="center">ufo</h1>

<p align="center">
  <strong>Thermal, fan and power control for Dell G-Series and Alienware laptops on Linux.</strong><br>
  A safe daemon, a command-line tool and a desktop app, written in Rust.
</p>

<p align="center">
  <img alt="Platform: Linux" src="https://img.shields.io/badge/platform-Linux-2b6cb0">
  <img alt="Rust 1.100, edition 2024" src="https://img.shields.io/badge/rust-1.100%20%C2%B7%202024-b7410e">
  <img alt="Packages: rpm, deb, AppImage" src="https://img.shields.io/badge/packages-rpm%20%C2%B7%20deb%20%C2%B7%20AppImage-4a5568">
  <img alt="License: GPL-3.0-or-later" src="https://img.shields.io/badge/license-GPL--3.0--or--later-2f855a">
  <img alt="Status: pre-alpha" src="https://img.shields.io/badge/status-pre--alpha-c05621">
</p>

<p align="center"><strong>English</strong> | <a href="README.pt-BR.md">Português (Brasil)</a></p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/dashboard-en-dark.png">
  <img alt="The ufo dashboard: temperature, power and fan tiles, the live control card with fan, CPU and GPU sliders, and the temperature chart with the thermal watchdog limits" src="docs/images/dashboard-en-light.png">
</picture>

<p align="center"><sub>The dashboard, with demo data.</sub></p>

> **Status: pre-alpha.** The packages build and install on Fedora, Debian and Ubuntu, and
> profiles, fan boost, CPU limits and restoring a mode at boot are in use on a real Dell G15 5530.
> The G key and the fan curves have only run against simulated hardware so far; the validation
> steps for the real one are in [docs/INSTALL.md](docs/INSTALL.md), section 6.

## What it does

- **Live control, as in AWCC.** Sliders for each fan's boost, the CPU's sustained (PL1) and
  peak (PL2) power, the NVIDIA GPU's power limit and clock cap, and Turbo Boost. More fan or
  fewer watts can only cool the machine down, so those changes apply the moment you release
  the slider. Each fan slider shows the speed to expect, measured on your own machine.
- **Fan curves.** Drag the points of each fan's curve, by CPU or GPU temperature. Fans you have not
  boosted follow it while ufo is in control, and the firmware takes over if ufod ever stops.
- **Profiles.** The firmware's own modes (quiet, balanced, performance…) plus your own
  combinations. A profile of yours is tried with a countdown before it can be applied.
- **Remembers your mode.** Turn on **Remember my mode after a restart** and the last profile or
  manual settings you kept come back with the computer, even when the desktop applies its own
  power mode at login.
- **Guardrails.** Every request is checked against the hardware, the firmware's own values and
  an administrator's policy (`/etc/ufo/safety.toml`). Changes beyond the factory values roll
  back by themselves unless you keep them, and a thermal watchdog drops custom settings if
  the CPU or GPU stays at its limit.
- **Telemetry.** Temperatures, power and fan speeds every second, kept for a year in rolled-up
  form, with charts from the last five minutes to the last week.
- **Plays well with the desktop.** The power-mode slider of KDE and GNOME keeps working; ufo
  notices other programs that change the same settings (thermald, tuned, the firmware itself)
  and says so instead of fighting them.
- **Stays in the tray.** Closing the window leaves an icon that switches modes. GNOME needs the
  AppIndicator extension for that; see [INSTALL](docs/INSTALL.md#tray-icon).
- **Explains itself.** Every concept in the app has a **?** with a plain explanation, and the
  interface speaks English and Brazilian Portuguese.

| Profiles | Services and diagnostics |
|---|---|
| <picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/profiles-en-dark.png"><img alt="Profiles page: firmware profiles, the try-then-keep flow and the form for a new profile" src="docs/images/profiles-en-light.png"></picture> | <picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/diagnostics-en-dark.png"><img alt="Diagnostics page: daemon state and the services that touch the same hardware, with what each one does" src="docs/images/diagnostics-en-light.png"></picture> |

## Install

Download the package for your system from the
[releases page](https://github.com/lucastelso/ufo/releases):

| System | Package | Contents |
|---|---|---|
| Fedora 40 and later | `ufo-<version>-1.x86_64.rpm` | daemon, `ufoctl`, desktop app |
| Debian 13, Ubuntu 24.04 and later | `ufo_<version>-1_amd64.deb` | daemon, `ufoctl`, desktop app |
| Any recent distribution | `ufo_<version>_amd64.AppImage` | desktop app only; it needs the daemon from a package |

```sh
sudo dnf install ./ufo-*.x86_64.rpm      # Fedora
sudo apt install ./ufo_*_amd64.deb       # Debian, Ubuntu
```

The daemon starts on its own, and **ufo** appears among your applications. If you use AWCC,
turn it off first; [docs/INSTALL.md](docs/INSTALL.md) walks through that, through going back,
and through checking that everything works.

## Supported hardware

ufo is developed and tested on a **Dell G15 5530** (Intel Core i7-13650HX, NVIDIA GeForce RTX
3050 Laptop) with Fedora 45. It discovers what a machine offers at run time instead of assuming
one model, so other Dell G-Series and Alienware laptops whose firmware is exposed by the kernel's
`alienware-wmi` driver should work; CPU limits need Intel RAPL and GPU control needs the NVIDIA
driver. `ufoctl caps` and `ufoctl doctor` tell you what your machine supports.

## How it works

```mermaid
flowchart LR
    gui["Desktop app<br>(your user)"] -- D-Bus --> ufod
    cli["ufoctl<br>(your user)"] -- D-Bus --> ufod
    ufod["ufod<br>system service"] -- polkit --> auth["Is this allowed?"]
    ufod -- sysfs --> fw["Firmware profiles and fans<br>Intel RAPL limits"]
    ufod -- NVML --> gpu["NVIDIA GPU"]
    ufod --> db[("SQLite<br>telemetry")]
```

- **Only the daemon touches the hardware.** The app and `ufoctl` run as your user and ask
  `ufod` over D-Bus; polkit decides who may change what.
- **No shell, no helper programs.** ufo reads and writes kernel interfaces directly and talks
  to the NVIDIA driver through its library; it never runs `acpi_call`, `nvidia-smi` or `sh -c`.
- **Nothing experimental at boot.** Your settings come back when the computer starts only if you
  ask for it, and never after a boot that did not finish. Drafts, settings you did not confirm
  and modes that overheated stay out.

The design, its decisions and the D-Bus contract are in
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Command line

`ufoctl` runs as your user; ufod asks polkit when a change needs authorization.

```sh
ufoctl status                        # settings, readings, why changes may be refused
ufoctl caps                          # hardware and the ranges a request must fit
ufoctl doctor                        # common problems: AWCC, tuned, missing modules…
ufoctl gmode toggle                  # or press the G key
ufoctl set --fan 1=50% --fan 2=50%   # live, like AWCC: applies at once
ufoctl set --pl1 35 --pl2 45         # adds CPU limits to the fans
ufoctl curve set 1 60=0% 75=50% 85=100%  # what fan 1 does on automatic; 100 % is full speed
ufoctl set --auto                    # everything back to the firmware
ufoctl experiment start --pl1 35 --pl2 45 --timeout 60   # rolls back unless you keep it
ufoctl profile save chill --pl1 35 --pl2 45
ufoctl profile try chill             # confirming it marks the profile confirmed
ufoctl profile boot-validate chill   # restore it at boot
ufoctl remember on                   # or: always bring the last mode back
ufoctl telemetry tail
ufoctl telemetry query cpu.temp gpu.temp --since 6h --granularity 15m
ufoctl events --since 2h
```

Every command accepts `--json`.

## Documentation

| Document | What it covers |
|---|---|
| [INSTALL](docs/INSTALL.md) | Installing, migrating from AWCC, going back, validating on the hardware |
| [ARCHITECTURE](docs/ARCHITECTURE.md) | Design decisions (ADRs), D-Bus contract, safety policy, threat model |
| [HARDWARE_DISCOVERY](docs/HARDWARE_DISCOVERY.md) | What the Dell G15 5530 exposes to Linux, and the experiment protocol |
| [AWCC_PARITY](docs/AWCC_PARITY.md) | How each AWCC feature maps to ufo |
| [CHANGELOG](CHANGELOG.md) | Changes in each version |

## Development

| Path | Contents |
|---|---|
| `crates/core` | Pure domain: validated units, safety policy, hardware ports, state machines |
| `crates/hal` | Hardware adapters: sysfs, NVML and a simulated machine for tests |
| `crates/telemetry` | Ring buffer, SQLite storage, rollups and retention |
| `crates/daemon` | `ufod`: privileged service (D-Bus, watchdog, reconciliation) |
| `crates/cli` | `ufoctl`: command-line client |
| `apps/gui` | `ufo-gui`: desktop app (Tauri v2, React/TypeScript, uPlot) |
| `packaging/` | systemd unit, polkit and D-Bus policy, default safety policy, icons, build script |
| `docs/` | Installation, architecture, hardware discovery and AWCC parity |

Run the daemon without root, read-only, on the session bus:

```sh
cargo run -p ufo-daemon -- --bus session --observe-only --state-dir /tmp/ufo-state
cargo run -p ufo-cli -- --session status
```

The desktop app against that daemon, with live reload:

```sh
cd apps/gui && npm ci
UFO_GUI_SESSION=1 npm run tauri dev
```

`npm run dev` alone serves the interface in a browser with labeled demo data.

Build the `.rpm`, the `.deb` and the AppImage into `target/packages/` (needs `cargo-deb` and
`cargo-generate-rpm`):

```sh
packaging/build.sh
```

Mandatory quality gate before every commit:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Documentation is written in English, with a Portuguese (pt-BR) version kept alongside each
file under the `.pt-BR.md` suffix.

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).

This project is not affiliated with, endorsed or sponsored by Dell.
[tr1xem/AWCC](https://github.com/tr1xem/AWCC) is used only as a functional parity
reference; all code here is original.
