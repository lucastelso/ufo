# ufo

**English** | [Português (Brasil)](README.pt-BR.md)

A Rust suite for thermal control, fan management, power limiting (CPU through Intel RAPL and
GPU through NVIDIA NVML) and time-series telemetry for Dell G-Series / Alienware laptops on
Linux.

> **Status:** pre-alpha. The packages build and install, but hardware control has only been
> exercised against a simulated machine; validation on the real hardware is pending
> ([docs/INSTALL.md](docs/INSTALL.md), section 6).

## Principles

- **Privilege separation:** only the `ufod` daemon (systemd) writes to the hardware. The CLI
  (`ufoctl`) and the GUI run as a regular user and talk to the daemon over the system D-Bus,
  with authorization through polkit.
- **No shell and no control subprocesses:** direct reads and writes to `sysfs` and NVML FFI.
  No `acpi_call`, `nvidia-smi` or `sh -c`.
- **Guardrails:** validated limits (`safety.toml` ∩ hardware limits), experiments with
  automatic rollback, a thermal watchdog and safe boot (only validated profiles are restored).
- **Live control:** fan and power sliders, as in AWCC, that apply at once while they stay
  within the factory values; going beyond them asks you to keep the change (ADR-015).
- **Low overhead:** 1 Hz sampling, SQLite in WAL mode with automatic rollups and retention.

## Layout

| Path | Contents |
|---|---|
| `crates/core` | Pure domain: validated newtypes, safety policy, HAL ports, state machines |
| `crates/hal` | Hardware adapters: sysfs, NVML and a simulated HAL for tests |
| `crates/telemetry` | Ring buffer, SQLite storage, rollups and retention |
| `crates/daemon` | `ufod`: privileged service (D-Bus, watchdog, reconciliation) |
| `crates/cli` | `ufoctl`: command-line client |
| `apps/gui` | `ufo-gui`: desktop interface (Tauri v2, React/TypeScript, uPlot) |
| `packaging/` | systemd unit, polkit and D-Bus policy, default safety policy, icons |
| `docs/` | Hardware discovery, AWCC parity and architecture |

## Usage

Installation, migration from AWCC and validation on the hardware: [docs/INSTALL.md](docs/INSTALL.md).

`ufoctl` runs as your user; ufod asks polkit when a change needs authorization.

```sh
ufoctl status                      # settings, readings, why changes may be refused
ufoctl caps                        # hardware and the ranges a request must fit
ufoctl doctor                      # common problems: AWCC, tuned, missing modules…
ufoctl gmode toggle
ufoctl set --fan 1=50% --fan 2=50%   # live, like AWCC: applies at once
ufoctl set --pl1 35 --pl2 45         # adds CPU limits to the fans
ufoctl set --auto                    # everything back to the firmware
ufoctl experiment start --pl1 35 --pl2 45 --timeout 60   # rolls back unless you keep it
ufoctl profile save chill --pl1 35 --pl2 45
ufoctl profile try chill            # confirming it marks the profile confirmed
ufoctl profile boot-validate chill  # restore it at boot
ufoctl telemetry tail
ufoctl telemetry query cpu.temp gpu.temp --since 6h --granularity 15m
ufoctl events --since 2h
```

Every command accepts `--json`.

## Development

Run the daemon without root, read-only, on the session bus:

```sh
cargo run -p ufo-daemon -- --bus session --observe-only --state-dir /tmp/ufo-state
cargo run -p ufo-cli -- --session status
```

The desktop interface against that daemon, with live reload:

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
