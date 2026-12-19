<img src="../packaging/icons/ufo.svg" width="64" height="64" alt="ufo icon" align="right">

# Installing ufo and validating it on the hardware

**English** | [Português (Brasil)](INSTALL.pt-BR.md)

ufo ships as an `.rpm` and a `.deb` that carry the daemon, the CLI and the desktop interface, and
as an AppImage that carries only the interface. Every step below is reversible; section 5
explains how to go back to AWCC.

## 1. Install the packages

| Package | Distributions |
|---|---|
| `ufo-<version>-1.x86_64.rpm` | Fedora 40 or newer |
| `ufo_<version>-1_amd64.deb` | Debian 13 or newer, Ubuntu 24.04 or newer |
| `ufo_<version>_amd64.AppImage` | the interface alone, on any recent distribution |

```sh
sudo dnf install ./ufo-0.7.0-1.x86_64.rpm      # Fedora
sudo apt install ./ufo_0.7.0-1_amd64.deb       # Debian, Ubuntu
```

The package enables and starts `ufod`. While AWCC's `awccd` runs, ufod stays observe-only:
migrate first (section 3). `/etc/ufo/safety.toml` is a configuration file, so upgrades keep your
edits.

The AppImage needs the daemon from the `.rpm` or `.deb`. Without it, the interface opens
Diagnostics, where **Install package…** installs a downloaded ufo package through PackageKit
after asking for your password.

The interface follows the system language (Portuguese for `pt*` locales, English otherwise);
the language selector at the bottom of the sidebar overrides it. The theme selector next to it
switches between light, dark and the system theme.

### Tray icon

Closing the window keeps ufo in the tray. Its menu switches between the firmware profiles and
your confirmed ones, and **Quit** closes the app. Turn this off with **Keep in the tray when
closed**, in the sidebar. Either way ufod keeps your settings applied: it does not need the app.

| Desktop | What it needs |
|---|---|
| KDE Plasma, Xfce, Cinnamon, MATE | nothing |
| Ubuntu's GNOME | nothing; the extension comes enabled |
| GNOME on Fedora, Debian and others | the **AppIndicator and KStatusNotifierItem Support** extension |

GNOME itself shows no tray icons. Install the extension, log out and back in, then enable it:

```sh
sudo dnf install gnome-shell-extension-appindicator     # Fedora
sudo apt install gnome-shell-extension-appindicator     # Debian
gnome-extensions enable appindicatorsupport@rgcjonas.gmail.com
```

Without a tray, closing the window quits ufo, and the sidebar says so. After upgrading the
package, quit ufo from the tray and open it again: a copy that was already running stays on the
old version.

### G key

Pressing the G key switches G-Mode on; pressing it again brings back the settings from before. Turn
this off in **Profiles** or with `ufoctl gmode key off`.

ufod reads the internal keyboard for this, but the kernel hides every other key from it, so it
never sees what you type. `ufoctl gmode key` says whether it works. On Debian 13 and Ubuntu 24.04
the key gets its code from a rule in the ufo package. Programs that take over the keyboard, such
as keyd, also take the G key.

### Fan curves

As soon as ufo controls the fans, each one either has the boost you set or follows its curve. Draw
the curves under **Live control → Fan curves**, or with `ufoctl curve set 1 60=0% 75=50% 85=100%`.
To use them on every fan, turn on **Use ufo's fan curves** (`ufoctl set --thermal custom`). Near the
watchdog threshold the fans run at full boost whatever the curve says, and when ufod stops, the
firmware takes over again.

### Building the packages

To build the packages yourself, run `packaging/build.sh`; they land in `target/packages/`.

## 2. Install by hand (development)

```sh
cargo build --release -p ufo-daemon -p ufo-cli
```

Binaries go to `/usr/local/bin`; a drop-in points the unit at them. polkit reads actions only
from `/usr/share/polkit-1/actions`.

```sh
sudo install -Dm755 target/release/ufod   /usr/local/bin/ufod
sudo install -Dm755 target/release/ufoctl /usr/local/bin/ufoctl
sudo install -Dm644 packaging/systemd/ufod.service /etc/systemd/system/ufod.service
sudo mkdir -p /etc/systemd/system/ufod.service.d
printf '[Service]\nExecStart=\nExecStart=/usr/local/bin/ufod\nExecStopPost=\nExecStopPost=-/usr/local/bin/ufod --release-fans\n' \
  | sudo tee /etc/systemd/system/ufod.service.d/local.conf
sudo install -Dm644 packaging/polkit/io.github.lucastelso.Ufo1.conf \
  /etc/dbus-1/system.d/io.github.lucastelso.Ufo1.conf
sudo install -Dm644 packaging/polkit/io.github.lucastelso.ufo.policy \
  /usr/share/polkit-1/actions/io.github.lucastelso.ufo.policy
sudo install -Dm644 packaging/config/safety.toml /etc/ufo/safety.toml
sudo restorecon -R /usr/local/bin/ufod /usr/local/bin/ufoctl /etc/systemd/system/ufod.service* \
  /etc/dbus-1/system.d/io.github.lucastelso.Ufo1.conf /etc/ufo \
  /usr/share/polkit-1/actions/io.github.lucastelso.ufo.policy
sudo systemctl daemon-reload
sudo systemctl reload dbus
```

`/etc/ufo/safety.toml` holds the hard limits; it is read only at startup, so restart ufod after
editing it. An invalid file keeps ufod observe-only.

## 3. Migrate from AWCC

ufod refuses to write while `awccd` runs, because AWCC writes to the same hardware through
`acpi_call`. ufo needs neither.

```sh
sudo systemctl disable --now awccd
sudo modprobe -r acpi_call
sudo mv /etc/modules-load.d/acpi_call.conf /etc/modules-load.d/acpi_call.conf.disabled
```

Optional: the `throughput-performance` tuned profile (selected by the desktop's "performance"
power mode) keeps `min_perf_pct=100`, so the CPU never slows down. `ufoctl doctor` warns about
it; a balanced power mode lowers idle temperatures.

**power-profiles-daemon and tuned-ppd.** ufo needs neither: it writes the platform profile
itself. Fedora 41 and later ship `tuned-ppd`, which replaces `power-profiles-daemon` (the two
packages conflict) and serves the same desktop power slider; Debian and Ubuntu ship
`power-profiles-daemon`. Whichever is present, leave it as it is. ufod follows the slider's
profile changes and keeps its own CPU, fan and GPU settings.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/diagnostics-en-dark.png">
  <img alt="The Diagnostics page lists the services that touch the same hardware, what each one does and whether it matters to ufo" src="images/diagnostics-en-light.png" width="700">
</picture>

## 4. Start

The packages do this on installation. After a manual install:

```sh
sudo systemctl enable --now ufod
ufoctl doctor
ufoctl status
journalctl -u ufod -b
```

`ufoctl status` should say `control allowed`. Otherwise it lists why ufod stays observe-only.

## 5. Going back to AWCC

Remove the package (`sudo dnf remove ufo`, or `sudo apt purge ufo`, which also deletes the
telemetry and saved profiles), or for a manual install:

```sh
sudo systemctl disable --now ufod
sudo mv /etc/modules-load.d/acpi_call.conf.disabled /etc/modules-load.d/acpi_call.conf
sudo modprobe acpi_call
sudo systemctl enable --now awccd
```

Stopping ufod rolls back a running experiment first. Reboot to be sure the firmware values are
back.

## 6. Validation on the hardware

Run these steps in order and keep the outputs; they complete the hardware inventory. If the CPU
goes above 90 °C or the GPU above 85 °C outside step 6.3, stop with
`ufoctl restore-defaults`.

### 6.1 Inventory and readings

```sh
ufoctl doctor
ufoctl caps
ufoctl telemetry tail --count 10
sensors; nvidia-smi --query-gpu=power.draw,temperature.gpu,clocks.gr --format=csv
```

Expected: the capabilities match `HARDWARE_DISCOVERY.md`, readings agree with `sensors` and
`nvidia-smi`, and `cpu.power` now appears (root can read the RAPL energy counter).

### 6.2 CPU limits roll back without confirmation

```sh
ufoctl experiment start --pl1 35 --pl2 45 --timeout 30 --no-wait
cat /sys/class/powercap/intel-rapl:0/constraint_{0,1}_power_limit_uw   # 35000000, 45000000
sleep 35
cat /sys/class/powercap/intel-rapl:0/constraint_{0,1}_power_limit_uw   # previous values
ufoctl events --since 5m
```

Expected: the values change, return after 30 s, and the events show `rolled back: timeout`. If
the firmware rewrites the limits during the 30 s, the events show `external_override`.

### 6.3 Thermal watchdog

Lower the CPU threshold temporarily, then load the CPU under custom settings
(`sudo dnf install stress-ng` if needed):

```sh
sudo sed -i 's/^cpu_critical_c = .*/cpu_critical_c = 70.0/' /etc/ufo/safety.toml
sudo systemctl restart ufod
ufoctl experiment start --pl1 45 --pl2 60 --timeout 120 --no-wait
stress-ng --cpu 0 --timeout 60s
ufoctl events --since 5m
sudo install -m644 packaging/config/safety.toml /etc/ufo/safety.toml
sudo systemctl restart ufod
```

Expected: after 10 s at 70 °C or more, `watchdog_tripped`, the experiment rolled back
(`watchdog`) and the profile back to `balanced`; `ufoctl status` shows the cooldown.

### 6.4 Reconciliation on AC changes

```sh
ufoctl experiment start --pl1 40 --pl2 60          # answer y to keep it
# unplug the charger, wait 15 s, plug it back, wait 15 s
ufoctl events --since 5m
ufoctl status
```

Expected: `external_override` events followed by re-applied limits, or `contended` if the
firmware keeps reverting them. Undo with `ufoctl restore-defaults`.

### 6.5 GPU under load

```sh
ufoctl experiment start --gpu-power 60 --gpu-clocks 300-1200 --timeout 120 --no-wait
# start a GPU load (a game or benchmark on the NVIDIA GPU), then watch:
nvidia-smi --query-gpu=power.draw,enforced.power.limit,clocks.gr --format=csv -l 1
ufoctl events --since 5m
```

Expected: the clock stays at or below 1200 MHz. If the power limit is not accepted, the daemon
logs that locked clocks enforce the target (`journalctl -u ufod -b`).

### 6.6 Suspend

```sh
ufoctl experiment start --pl1 35 --pl2 45 --timeout 120 --no-wait
systemctl suspend
# after resuming:
ufoctl events --since 5m          # rolled back: suspend
```

### 6.7 Reboot

```sh
ufoctl profile save cool --pl1 40 --pl2 60
ufoctl profile try cool           # answer y
sudo reboot                       # confirmed only: not restored
ufoctl events --since 10m
ufoctl profile boot-validate cool
sudo reboot                       # boot-validated: restored
ufoctl status

ufoctl profile boot-validate cool --off
ufoctl remember on
ufoctl set --fan 1=50% --fan 2=50%
sudo reboot                       # remembered: restored; check again a minute after logging in
ufoctl status
ufoctl events --since 10m
```

The desktop applies its own power mode at login. With a restored mode, ufod puts yours back and
records an `external_override` event; afterwards the desktop slider works as usual.

### 6.8 G key

```sh
ufoctl set --fan 1=50%
ufoctl gmode key                  # on: the G key toggles G-Mode
# press G, wait 2 s, press it again
ufoctl status
ufoctl events --since 5m
```

Expected: `performance` after the first press, and the manual settings back after the second.

### 6.9 Fan curves

```sh
ufoctl set --thermal custom
ufoctl curve show
stress-ng --cpu 0 --timeout 120s &            # the fans speed up with the temperature
ufoctl telemetry tail --count 180
sudo systemctl kill -s KILL ufod; sleep 1.5; cat /sys/class/platform-profile/*/profile
sleep 5; ufoctl status
journalctl -u ufod --since -1min
ufoctl set --auto
```

Expected: boost and RPM rise with the CPU temperature and come down slowly afterwards; at 100 % the
raw boost in `ufoctl status` is about 100 on the G15 5530, not 255. In Live control, each fan
slider moves in steps of 1 % from about 2300 to about 5000 RPM. After the kill the journal says that the firmware controls the fans again, and the restarted ufod takes the
mode up once more.

### 6.10 System

```sh
systemd-analyze security ufod.service
sudo ausearch -m avc -ts boot | grep -i ufo
ps -o rss,pcpu,cmd -C ufod
```

Expected: an exposure level around 1.3 (it is 1.3 when analyzed offline), no SELinux denials,
RSS under about 20 MB and CPU under 0.5 %.
