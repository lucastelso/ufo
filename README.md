# ufo

**English** | [Português (Brasil)](README.pt-BR.md)

A Rust suite for thermal control, fan management, power limiting (CPU through Intel RAPL and
GPU through NVIDIA NVML) and time-series telemetry for Dell G-Series / Alienware laptops on
Linux.

> **Status:** pre-alpha, under development. Nothing is ready for use yet.

## Principles

- **Privilege separation:** only the `ufod` daemon (systemd) writes to the hardware. The CLI
  (`ufoctl`) and the GUI run as a regular user and talk to the daemon over the system D-Bus,
  with authorization through polkit.
- **No shell and no control subprocesses:** direct reads and writes to `sysfs` and NVML FFI.
  No `acpi_call`, `nvidia-smi` or `sh -c`.
- **Guardrails:** validated limits (`safety.toml` ∩ hardware limits), experiments with
  automatic rollback, a thermal watchdog and safe boot (only validated profiles are restored).
- **Low overhead:** 1 Hz sampling, SQLite in WAL mode with automatic rollups and retention.

## Layout

| Path | Contents |
|---|---|
| `crates/core` | Pure domain: validated newtypes, safety policy, HAL ports, state machines |
| `crates/hal` | Hardware adapters: sysfs, NVML and a simulated HAL for tests |
| `crates/telemetry` | Ring buffer, SQLite storage, rollups and retention |
| `crates/daemon` | `ufod`: privileged service (D-Bus, watchdog, reconciliation) |
| `crates/cli` | `ufoctl`: command-line client |
| `docs/` | Hardware discovery, AWCC parity and architecture |

## Development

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
