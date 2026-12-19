# Hardware Discovery — Dell G15 5530

**English** | [Português (Brasil)](HARDWARE_DISCOVERY.pt-BR.md)

Inventory of the development machine; the basis for the HAL (`ufo-hal`) and for the test
fixtures that simulate `sysfs`.

- **Part A** (sections 1–11): read-only collection, performed on 2026-12-06 without privileges.
- **Part B** (section 12): the Phase 0b protocol, with experiments that write to the hardware.
  The user runs the commands manually with `sudo` and records the results here.

> The shell commands in this document are manual discovery tools. ufo code never invokes a
> shell, `echo > /sys/...` or `nvidia-smi` (CLAUDE.md §4.2).

Unique identifiers (GPU UUID, serial numbers) were deliberately omitted.

---

## Part A — Inventory (read-only)

### 1. Identity and platform

| Item | Value |
|---|---|
| `sys_vendor` / `product_name` | Dell Inc. / Dell G15 5530 |
| `product_family` / `product_sku` | GSeries / 0BF8 |
| `board_name` | 0Y3X18 |
| BIOS | 1.36.0 (2026-08-26) |
| CPU | Intel Core i7-13650HX (Raptor Lake-HX) |
| GPU | NVIDIA GeForce RTX 3050 6GB Laptop (`0000:01:00.0`, device `0x25ec`) + Intel UHD |
| OS | Fedora 45, kernel 7.3.4-300.fc45, KDE Plasma 6.8.3 (Wayland) |
| SELinux | **Enforcing** |

Relevant loaded modules: `alienware_wmi`, `dell_pc`, `dell_laptop`, `dell_wmi`, `dell_smbios`,
`dell_wmi_ddv`, `dell_smm_hwmon`, `dell_wmi_sysman`, `intel_rapl_msr`, `processor_thermal_rapl`,
`int3400_thermal`, `nvidia*` and `acpi_call` (loaded because of AWCC).

### 2. Sensors and fans (hwmon)

**Rule:** `hwmonN` indices change between boots. The HAL locates each device by reading
`/sys/class/hwmon/hwmon*/name`. The indices below are valid for this boot only.

| `name` | Index in this boot | Device (symlink target, relative to `/sys`) |
|---|---|---|
| `alienware_wmi` | hwmon5 | `devices/platform/PNP0C14:0b/wmi_bus/wmi_bus-PNP0C14:0b/A70591CE-A997-11DA-B012-B622A1EF5492-34/hwmon/hwmon5` |
| `dell_ddv` | hwmon6 | `devices/platform/PNP0C14:08/wmi_bus/wmi_bus-PNP0C14:08/8A42EA14-4F2A-FD45-6422-0087F7A7E608-27/hwmon/hwmon6` |
| `dell_smm` | hwmon7 | `devices/platform/PNP0C14:07/wmi_bus/wmi_bus-PNP0C14:07/F1DDEE52-063C-4784-A11E-8A06684B9B01-25/hwmon/hwmon7` |
| `coretemp` | hwmon11 | `devices/platform/coretemp.0/hwmon/hwmon11` |
| `AC` | hwmon0 | `devices/platform/ACPI0003:00/power_supply/AC/hwmon0` |
| `BAT0` | hwmon1 | `devices/LNXSYSTM:00/LNXSYBUS:00/PNP0C0A:00/power_supply/BAT0/hwmon1` |
| `nvme` (×2), `spd5118` (×2), `iwlwifi_1`, `ucsi_source_psy_*`, `hidpp_battery_0` | various | irrelevant to ufo |

#### 2.1 `alienware_wmi` — primary source (driver `alienware-wmi-wmax`)

Values read with the `performance` (G-Mode) profile active:

| Attribute | Permission | Value | Note |
|---|---|---|---|
| `fan1_label` / `fan2_label` | r | `CPU Fan` / `GPU Fan` | |
| `fan1_input` / `fan2_input` | r | 4991 / 4991 RPM | **above** `fan_max` |
| `fan1_min` / `fan2_min` | r | 0 / 0 | |
| `fan1_max` / `fan2_max` | r | 4800 / 4800 | |
| `fan1_boost` / `fan2_boost` | **rw** | 100 / 100 | kernel ABI: integer 0–255 |
| `pwm1_auto_channels_temp` / `pwm2_…` | r | 1 / 2 | fan 1 follows `temp1` and fan 2 follows `temp2` |
| `temp1_label` / `temp1_input` | r | `CPU` / 57000 m°C | temperature reported by the EC |
| `temp2_label` / `temp2_input` | r | `GPU` / 44000 m°C | available even while the dGPU sleeps |

According to the kernel ABI, `fanN_boost` approximates
`pwm = pwm_base + boost/255 × (pwm_max − pwm_base)`, and "on some devices manual fan control
only works reliably with the `custom` profile". Experiments E1 and E2 confirm this behavior.

#### 2.2 `coretemp`

`temp1` = `Package id 0` (56000 m°C), plus one sensor per physical core (`Core 0` …
`Core 31`). `tempN_crit` = `tempN_max` = 100000 m°C. **Preferred source for the CPU
temperature.**

#### 2.3 `dell_ddv` — read-only

Fans `CPU Fan`/`Video Fan` (same RPM as `alienware_wmi`) and 7 temperatures: `CPU`, `Unknown`
(×2), `Video`, `SODIMM`, `SODIMM 2` and `Charger`. `tempN_min/max` read 0 and are meaningless.

#### 2.4 `dell_smm` (through WMI) — **read-only in ufo**

- `pwm1`/`pwm2` = 255 and `pwm1_enable`/`pwm2_enable` = 1, all rw.
- `fanN_target` = `fanN_max`: 3700 (CPU) and 4000 (GPU), values that disagree with the 4800 of
  `alienware_wmi`.
- Reading `fanN_label` returns `EINVAL`. The HAL must treat a failed label read as "no label".
- ufo never writes here: it would be a second firmware path competing with WMAX for the same
  fans.

### 3. Platform profiles

Since the introduction of the `platform-profile` class, this laptop exposes **two handlers**:

| Class | `name` | Device | `choices` | Current value |
|---|---|---|---|---|
| `platform-profile-0` | `alienware-wmi` | `devices/platform/PNP0C14:0b/…/A70591CE-…-34` | `low-power quiet balanced balanced-performance performance custom` | `performance` |
| `platform-profile-1` | `dell-pc` | `devices/faux/dell-pc` | `cool quiet balanced performance` | `performance` |

- The legacy `/sys/firmware/acpi/platform_profile` file shows only the intersection of the
  choices (`quiet balanced performance`) and writes to **all** handlers.
- The `platform-profile-N` index is volatile too: the handler is located by `name`.
- Decision: ufo writes only to the `alienware-wmi` handler, because it is the only one with
  `custom` and with G-Mode.

Mapping between AWCC modes (WMAX codes) and the kernel. The G15 5530 `thermalModes` in the AWCC
`database.json` is `11001111`.

| AWCC mode | WMAX code | `alienware-wmi` profile | Supported on the G15 5530 |
|---|---|---|---|
| Quiet | 0xA3 | `quiet` | yes |
| Balanced | 0xA0 | `balanced` | yes |
| Performance | 0xA1 | `balanced-performance` | yes |
| Battery Saver | 0xA5 | `low-power` | yes |
| G-Mode | 0xAB | `performance` (the driver enables G-Mode) | yes |
| Manual | 0x00 | `custom` | yes |
| Cool | 0xA2 | `cool` | no |
| Full Speed | 0xA4 | `performance` (models without G-Mode) | no |

### 4. CPU power limits (Intel RAPL / powercap)

Two RAPL interfaces are active at the same time:

| Zone (`/sys/class/powercap/…`) | `name` | `enabled` | PL1 (`constraint_0`, long_term) | τ1 | PL2 (`constraint_1`, short_term) | τ2 | PL4 (`constraint_2`, peak_power) |
|---|---|---|---|---|---|---|---|
| `intel-rapl:0` (MSR) | package-0 | 1 | **60 000 000 µW** | 55 967 744 µs | **80 000 000 µW** | 2 440 µs | 242 000 000 µW |
| `intel-rapl-mmio:0` (MMIO) | package-0 | 1 | 116 000 000 µW | 55 967 744 µs | 116 000 000 µW | 2 440 µs | 242 000 000 µW |
| `intel-rapl:0:0` | core | 0 | 0 | 976 µs | — | — | — |
| `intel-rapl:0:1` | uncore | 0 | 0 | 976 µs | — | — | — |
| `intel-rapl:1` | psys | 0 | 0 | 55 967 744 µs | 338 000 000 µW | 976 µs | — |

- The **effective limit is the lower of the two**: PL1 = min(60, 116) = 60 W and
  PL2 = min(80, 116) = 80 W.
- `constraint_0_max_power_uw` = 55 000 000 in both zones. It is the TDP (base power) reported by
  the processor, **lower than the factory PL1 (60 W)**, so it cannot serve as a validation
  ceiling. `constraint_1_max_power_uw` = 0, meaning unavailable.
- `constraint_2_time_window_us` returns `ENODATA`.
- `energy_uj` is `0400 root` (Platypus mitigation): CPU power can only be computed in the
  daemon, from energy deltas. `max_energy_range_uj` = 262 143 328 850, used to handle counter
  wraparound.
- The PL1/PL2 constraints are writable by root only.

### 5. NVIDIA GPU (NVML)

| Item | Value |
|---|---|
| Driver | open kernel module 620.73.04 (`/proc/driver/nvidia/version`) |
| Library | `/lib64/libnvidia-ml.so.1` |
| Device nodes | `/dev/nvidia0`, `/dev/nvidiactl`, `/dev/nvidia-modeset`, `/dev/nvidia-uvm*` (all `0666`) |
| Power limit | default 80 W; enforced 85 W (Dynamic Boost); configured ("requested") limit not reported (`N/A`, NVML `NotSupported`); reported range [1 W, 95 W] |
| Temperatures | target 87 °C; slowdown 97 °C; shutdown 100 °C; maximum operating 105 °C |
| Maximum clocks | graphics/SM 2100 MHz; memory 7001 MHz; video 1950 MHz |
| Application clocks | "Requested functionality has been deprecated" |
| Idle state | P8, ~8.5 W, 210 MHz |
| Runtime PM | `0000:01:00.0` `active` with `control=auto`; the driver reports "Runtime D3 status: Disabled by default" |

Implications:
- the reported 1 W floor has no practical use, so the real floor comes from `safety.toml`;
- application clocks are deprecated, so the control fallback uses locked clocks;
- the configured limit cannot be read back, so a power-limit write is accepted unverified and
  drift of that knob cannot be detected through NVML. Locked clocks remain the deterministic
  mechanism (E4);
- with RTD3 enabled, NVML queries would wake the dGPU. The HAL checks
  `/sys/bus/pci/devices/<gpu>/power/runtime_status` before any call.

### 6. CPU frequency policy (`intel_pstate`)

| Attribute | Value | Note |
|---|---|---|
| `status` | `active` (HWP) | |
| `no_turbo` | 0 | path of the Turbo Boost toggle; inverted: 1 = turbo off |
| `min_perf_pct` / `max_perf_pct` | **100** / 100 | `min_perf_pct=100` comes from tuned (`throughput-performance`): CPU at maximum even when idle |
| `hwp_dynamic_boost` | 0 | |
| EPP (cpu0) / governor | `performance` / `performance` | set by tuned |

### 7. Power source

`/sys/class/power_supply/AC` (`type=Mains`, `online=1`) and `BAT0` (`status=Not charging`). The
HAL looks for the `Mains`-type supply instead of assuming the name `AC`.

### 8. Agents competing for the same hardware

| Service | State | What it does | Impact on ufo |
|---|---|---|---|
| `awccd` (AWCC 1.15.0) | active, enabled | root daemon; writes through `acpi_call` on demand and on the G key | ufod enters observe-only while it is active |
| `thermald` (`--adaptive`) | active | adjusts RAPL according to the DPTF tables | possible silent revert of PL1/PL2 (E3) |
| `tuned` + `tuned-ppd` | active | `throughput-performance` profile: `[acpi] platform_profile=performance`, `min_perf_pct=100`, EPP performance. `ppd.conf` has `sysfs_acpi_monitor=true` and `battery_detection=true`, with its own profile on battery | changes the platform profile (KDE slider, AC/battery) and turbo |
| `nvidia-powerd` | active | Dynamic Boost | `set_power_management_limit` may fail or have no effect (E4) |
| `power-profiles-daemon` | not installed | — | `tuned-ppd` publishes the same API (`net.hadess.PowerProfiles`, currently `performance`) |

### 9. Input — G key

- AWCC reads `EV_MSC/MSC_SCAN` events on the "AT Translated Set 2 keyboard" device
  (`/dev/input/by-path/platform-i8042-serio-0-event-kbd`): scancode 104 (0x68) is the G key and
  105 (0x69) is the light key.
- There is also a "Dell WMI hotkeys" device. If it emits the G key, it would allow listening to
  hotkeys only, without seeing any typing (E6).

### 10. Lighting — out of scope

There is no RGB controller (no USB `187c:0550`/`0551` device). The backlight is single-color, at
`/sys/class/leds/dell::kbd_backlight` (levels 0–2), and KDE already controls it through UPower.
Lighting is out of scope for v1 (see `AWCC_PARITY.md`).

### 11. Design implications

| Finding | Consequence (see `ARCHITECTURE.md`) |
|---|---|
| Volatile hwmon and platform-profile indices | discovery by `name` (ADR-002) |
| Two profile handlers + aggregated legacy file | write only to the `alienware-wmi` handler (ADR-001) |
| MSR + MMIO; `max_power_uw` < factory PL1 | write to MSR, MMIO as an external ceiling, learned firmware ceiling (ADR-005) |
| `energy_uj` readable by root only | CPU power computed in the daemon |
| NVML range [1, 95] W with `nvidia-powerd` active | floor in `safety.toml`, locked-clock fallback (ADR-006) |
| `thermald`, `tuned-ppd`, `awccd` active | conflict detection, observe-only and reconciliation with contention (ADR-007) |
| RPM above `fan_max` | fan % derived and clamped to 100 |
| G key on the internal keyboard | in-kernel filtering with `EVIOCSMASK` (ADR-013) |

#### 11.1 HAL validation on this machine

On 2026-12-06 `ufo-hal` discovery ran read-only against the real `/sys`
(`cargo test -p ufo-hal -- --ignored --nocapture`). It found every port described above with no
warnings: the `alienware-wmi` handler (6 profiles, current `performance`), fans from
`alienware_wmi` (5016/5004 RPM, boost 100), CPU temperature from `coretemp` "Package id 0"
(57 °C), GPU temperature from the EC (43 °C), RAPL MSR 60/80 W and MMIO 116/116 W (effective
60/80 W), `intel_pstate/no_turbo`, the `Mains` supply (AC) and the dGPU (`active`). Reading
`energy_uj` without root returned `PermissionDenied`, as expected.

On 2026-12-08 the NVML adapter ran read-only against the real GPU (same command, with the
default `nvml` feature). The dGPU was `active`, so the session opened during discovery:
`NVML 13.620.73.04 (driver 620.73.04)` on `0000:01:00.0`, "NVIDIA GeForce RTX 3050 6GB Laptop
GPU", power-limit range [1 W, 95 W], default 80 W, maximum graphics clock 2100 MHz and locked
clocks supported (Ampere). Readings at idle: 8.5 W, 49 °C, 210 MHz and enforced limit 85 W. The
configured limit came back empty (`NotSupported`), matching `nvidia-smi -q -d POWER`
("Requested Power Limit: N/A").

On 2026-12-08 the read-only daemon observed the RAPL MSR limits at **PL1 50 W / PL2 100 W** in
`performance`, where phase 0 had recorded 60/80 W in the same profile. The firmware reprograms
RAPL at runtime (probably the EC's Dynamic Boost balancing CPU and GPU). Consequences: the
learned firmware ceiling is the maximum observed per BIOS version and grows as the firmware
reveals values, and custom CPU limits may be reverted by the EC; the reconciler re-applies them
with backoff and reports `Contended` instead of fighting. E3 should record when the EC changes
these values.

---

## Part B — Phase 0b: write experiments

### 12.0 Preparation and safety rules

1. **Do not type passwords while `evtest` is open** (E6): it shows every key.
2. Stop AWCC during the tests and start it again at the end:
   ```sh
   sudo systemctl stop awccd          # restore: sudo systemctl start awccd
   ```
3. Keep `thermald`, `tuned` and `nvidia-powerd` running, except when a step says otherwise.
4. If the CPU goes above 90 °C or the GPU above 85 °C, stop the step and go back to the
   `balanced` profile. Any value changed by these tests returns to the firmware default on
   reboot.
5. Paste these helper functions (read-only) into the shell before starting:

```sh
ufo_aw()  { for h in /sys/class/hwmon/hwmon*; do [ "$(cat "$h/name")" = alienware_wmi ] && echo "$h"; done; }
ufo_awp() { for p in /sys/class/platform-profile/*; do [ "$(cat "$p/name")" = alienware-wmi ] && echo "$p"; done; }
ufo_snap() {
  local aw; aw=$(ufo_aw)
  for p in /sys/class/platform-profile/*; do printf '%s=%s ' "$(cat "$p/name")" "$(cat "$p/profile")"; done
  printf 'legacy=%s\n' "$(cat /sys/firmware/acpi/platform_profile)"
  for z in intel-rapl:0 intel-rapl-mmio:0; do
    printf '%-18s PL1=%s PL2=%s\n' "$z" "$(cat /sys/class/powercap/$z/constraint_0_power_limit_uw)" \
      "$(cat /sys/class/powercap/$z/constraint_1_power_limit_uw)"
  done
  printf 'boost=%s/%s rpm=%s/%s temp(mC)=%s/%s no_turbo=%s ac=%s\n' \
    "$(cat "$aw/fan1_boost")" "$(cat "$aw/fan2_boost")" "$(cat "$aw/fan1_input")" "$(cat "$aw/fan2_input")" \
    "$(cat "$aw/temp1_input")" "$(cat "$aw/temp2_input")" \
    "$(cat /sys/devices/system/cpu/intel_pstate/no_turbo)" "$(cat /sys/class/power_supply/AC/online)"
}
AW=$(ufo_aw); AWP=$(ufo_awp); ufo_snap    # note the initial state to restore at the end
```

### E1 — Profile changes and side effects

**Goal:** find out whether the EC reprograms PL1/PL2 and the boosts on a profile change, whether
`dell-pc` follows the change, and how long the state takes to settle.

```sh
for p in low-power quiet balanced balanced-performance performance custom; do
  echo "== $p"; echo "$p" | sudo tee "$AWP/profile" >/dev/null
  sleep 2; ufo_snap; sleep 28; ufo_snap
done
echo balanced | sudo tee "$AWP/profile"
```

**Restore:** go back to the initial profile you noted. tuned usually re-applies `performance`.

**Result:** _to be filled in_ — table of profile → PL1/PL2 (MSR and MMIO), boosts, RPM after
30 s, `dell-pc` and legacy; did any value change between 2 s and 30 s?

### E2 — Fan boost semantics

**Goal:** confirm the 0–255 range, whether boost requires `custom`, the effect on RPM, and
whether the written value is the value read back.

```sh
for p in balanced custom; do
  echo "$p" | sudo tee "$AWP/profile" >/dev/null; sleep 5
  for b in 0 128 255; do
    echo "$b" | sudo tee "$AW/fan1_boost" "$AW/fan2_boost" >/dev/null
    sleep 15; echo "== $p boost=$b"; ufo_snap
  done
done
echo balanced | sudo tee "$AWP/profile"
```

Also check `echo 256 | sudo tee "$AW/fan1_boost"`, which should return an error, and whether the
boost still applies after going back to `balanced`.

**Partial result (2026-12-09, from the telemetry of real use, GPU fan in `custom`, GPU at 41 to
48 °C):**

| Raw boost | RPM | Held for |
|---|---|---|
| 0 | 2300 | over 2 h |
| 64 (25 %) | about 4060 | 30 s |
| 115 and 153 | 4995 | 1 min and 42 min |
| 100 | 4995 | 5 min |
| 255 (CPU fan) | 5000 | hours |

- Boost 0 in `custom` does not stop the fans: it leaves a base speed.
- Full speed is reached at 100, not at 255. The kernel formula above overestimates the range, so
  ufod learns the curve by watching the fans and starts from these three points on this model.
- Entering `custom` sets both boosts to 0, while G-Mode (`performance`) uses 100.

**Base speed (2026-12-13, from about 17 h of telemetry, GPU fan in `custom` without boost):** about
2308 RPM, and never outside 2290 to 2391, with the GPU from 39 to 54 °C and the CPU from 51 to 69 °C.
In this range the base does not follow the temperature, so "automatic" needs a curve in software
(ADR-019).

**Where full speed starts (2026-12-19, from what ufod had learned on its own):** both fans reach
about 5000 RPM at a raw boost of about 102, in line with the reference point at 100. Every boost
above that is the same speed, so since 0.7.0 100 % means this point and not 255 (ADR-020).

**Below the base speed:** `dell_smm` reports three states per fan, `pwm` 0, 128 and 255. While the
GPU fan turned at about 2300 RPM, its `pwm2` read 128, so the base speed is the firmware's "low"
state. In a week of telemetry the fans stood still (0 RPM) only around suspend and resume. Slower
than the base would therefore mean stopping the fan, which ufo does not attempt: `dell_smm` stays
read-only.

Still open: the base speed above these temperatures, and the effect of boost in other profiles.

### E3 — RAPL through MSR: read-after-write and reverts

**Goal:** measure the rounding unit and find out who reverts PL1 (EC, thermald, AC switch).

```sh
Z=/sys/class/powercap/intel-rapl:0
cat $Z/constraint_0_power_limit_uw $Z/constraint_1_power_limit_uw          # note the originals
echo 45300000 | sudo tee $Z/constraint_0_power_limit_uw; cat $Z/constraint_0_power_limit_uw   # rounding?
echo 45000000 | sudo tee $Z/constraint_0_power_limit_uw
# (a) idle for 5 minutes
for i in $(seq 30); do ufo_snap | grep 'intel-rapl:0 '; sleep 10; done
# (b) under load: package power should settle near 45 W
stress-ng --cpu 0 --timeout 120s & sudo turbostat --quiet --show PkgWatt,PkgTmp --interval 5 --num_iterations 24
# (c) unplug the charger for 30 s, plug it back and run ufo_snap after each change
# (d) with thermald stopped, repeat (b):
sudo systemctl stop thermald;  …;  sudo systemctl start thermald
```

**Restore:** write the original values back (or reboot).

**Result:** _to be filled in_ — value read after writing 45 300 000; was PL1 reverted in (a),
(b), (c) or on a profile change? By whom? Did the write return an error (e.g. EACCES because of
a BIOS lock)?

### E4 — GPU: power limit and locked clocks

**Goal:** find out whether the power limit can be applied with `nvidia-powerd` active and whether
locked clocks work as a fallback. Here `nvidia-smi` is only a manual tool.

```sh
nvidia-smi -q -d POWER | grep -i limit
sudo nvidia-smi -pl 60; nvidia-smi -q -d POWER | grep -i limit
# under GPU load (a game/benchmark with NVIDIA offload), watch:
nvidia-smi --query-gpu=power.draw,enforced.power.limit,clocks.gr,temperature.gpu --format=csv -l 1
sudo nvidia-smi -pl 80                                # restore the default
sudo nvidia-smi -lgc 300,1200                         # locked clocks
#   … repeat the observation under load …
sudo nvidia-smi -rgc                                  # restore
sudo systemctl stop nvidia-powerd; sudo nvidia-smi -pl 60; …; sudo systemctl start nvidia-powerd
```

Already known (read-only, 2026-12-08): the configured limit is not reported ("Requested Power
Limit: N/A"), so check first whether `-pl` is accepted at all.

**Result:** _to be filled in_ — did `-pl` return an error? Did `enforced.power.limit` change?
Did locked clocks cap clock and power? Does any of this change with `nvidia-powerd` stopped?

### E5 — Suspend/resume

**Goal:** find out what the firmware resets when resuming from suspend.

```sh
echo custom | sudo tee "$AWP/profile"; echo 128 | sudo tee "$AW/fan1_boost"
echo 45000000 | sudo tee /sys/class/powercap/intel-rapl:0/constraint_0_power_limit_uw
echo 1 | sudo tee /sys/devices/system/cpu/intel_pstate/no_turbo
ufo_snap; systemctl suspend
# after waking up:
ufo_snap
```

**Restore:** `balanced`, `no_turbo=0` and the original PL values.

**Result:** _to be filled in_ — which values survived the resume?

### E6 — G key

**Goal:** find out the scancode and keycode of the G key and which device emits them. This
enables the `EVIOCSMASK` filter without exposing typing to the daemon.

```sh
sudo dnf install evtest
sudo evtest /dev/input/by-path/platform-i8042-serio-0-event-kbd   # press G and the light key; Ctrl+C
sudo evtest      # pick "Dell WMI hotkeys" and press G again
udevadm info /dev/input/by-path/platform-i8042-serio-0-event-kbd | grep -E 'KEYBOARD_KEY|ID_INPUT_KEY'
```

**Result (2026-12-13, read without root from `udevadm` and `/proc/bus/input/devices`):** there is
already a mapping. `60-keyboard.hwdb` of systemd 258 and later gives scancode 0x68 the code
`KEY_PERFORMANCE` (701) on every Dell, and the key bitmap of "AT Translated Set 2 keyboard" has
bit 701 set, so the kernel accepted it. The G key therefore arrives as an ordinary `EV_KEY`.
Still open: whether "Dell WMI hotkeys" also emits something.

The filter of `ufo-hal` was checked on the same day in a virtual machine with the kernel of this
laptop (7.3.8) and an emulated i8042 keyboard. With the letters `s e n h a`, the key mapped to 701
and `1` typed in that order, an ordinary reader received every key and scancode, and the filtered
descriptor received only the press and release of 701.

### E7 — Turbo Boost versus tuned

```sh
echo 1 | sudo tee /sys/devices/system/cpu/intel_pstate/no_turbo
stress-ng --cpu 0 --timeout 30s & sudo turbostat --quiet --show Bzy_MHz,PkgWatt --interval 5 --num_iterations 6
# change the profile with the KDE power slider and check whether no_turbo was rewritten
cat /sys/devices/system/cpu/intel_pstate/no_turbo
echo 0 | sudo tee /sys/devices/system/cpu/intel_pstate/no_turbo
```

**Result:** _to be filled in_ — clock and power with turbo off; does tuned rewrite `no_turbo`?

### E8 — Class versus legacy writes, and how tuned-ppd reacts

```sh
echo balanced-performance | sudo tee "$AWP/profile"; sleep 3; ufo_snap   # does legacy become "custom"?
busctl --system get-property net.hadess.PowerProfiles /net/hadess/PowerProfiles net.hadess.PowerProfiles ActiveProfile
# change the profile with the KDE slider and run ufo_snap: which handlers changed?
echo balanced | sudo tee /sys/firmware/acpi/platform_profile; sleep 3; ufo_snap   # legacy write
```

**Result:** _to be filled in_ — does legacy become `custom` when the handlers diverge? Does
`tuned-ppd` react to it? Does the KDE slider write to the legacy file (both handlers)?

### 12.9 Wrap-up

```sh
echo balanced | sudo tee "$AWP/profile"      # or the initial profile you noted
sudo systemctl start awccd                   # if you will keep using AWCC
```
