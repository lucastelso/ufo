//! Simulated sysfs trees in temporary directories, mirroring the layout of real machines.
//!
//! Class entries (`class/hwmon/hwmonN`, `class/powercap/…`) are relative symlinks into
//! `devices/`, as in the kernel, so code under test follows the same paths it follows on real
//! hardware. Values for the Dell G15 5530 come from `docs/HARDWARE_DISCOVERY.md`.

use std::fs::{self, OpenOptions};
use std::io;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use tempfile::TempDir;

use crate::sysfs::SysfsRoot;

const ALIENWARE_WMI_DEVICE: &str =
    "platform/PNP0C14:0b/wmi_bus/wmi_bus-PNP0C14:0b/A70591CE-A997-11DA-B012-B622A1EF5492-34";
const DELL_DDV_DEVICE: &str =
    "platform/PNP0C14:08/wmi_bus/wmi_bus-PNP0C14:08/8A42EA14-4F2A-FD45-6422-0087F7A7E608-27";
const DELL_SMM_DEVICE: &str =
    "platform/PNP0C14:07/wmi_bus/wmi_bus-PNP0C14:07/F1DDEE52-063C-4784-A11E-8A06684B9B01-25";
const CORETEMP_DEVICE: &str = "platform/coretemp.0";
const AC_DEVICE: &str = "platform/ACPI0003:00";
const BATTERY_DEVICE: &str = "LNXSYSTM:00/LNXSYBUS:00/PNP0C0A:00";

/// hwmon indices of the G15 5530 devices; they change between boots on real machines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct G15HwmonIndices {
    pub ac: u32,
    pub bat: u32,
    pub alienware_wmi: u32,
    pub dell_ddv: u32,
    pub dell_smm: u32,
    pub coretemp: u32,
}

impl Default for G15HwmonIndices {
    /// Indices observed during the Phase 0 inventory.
    fn default() -> Self {
        Self {
            ac: 0,
            bat: 1,
            alienware_wmi: 5,
            dell_ddv: 6,
            dell_smm: 7,
            coretemp: 11,
        }
    }
}

#[derive(Debug)]
pub struct SysfsFixture {
    dir: TempDir,
}

impl SysfsFixture {
    pub fn empty() -> io::Result<Self> {
        Ok(Self {
            dir: tempfile::tempdir()?,
        })
    }

    pub fn g15_5530() -> io::Result<Self> {
        Self::g15_5530_with_hwmon_indices(G15HwmonIndices::default())
    }

    pub fn g15_5530_with_hwmon_indices(indices: G15HwmonIndices) -> io::Result<Self> {
        let fixture = Self::empty()?;
        fixture.populate_g15_5530(indices)?;
        Ok(fixture)
    }

    pub fn root(&self) -> SysfsRoot {
        SysfsRoot::new(self.dir.path())
    }

    pub fn path(&self, relative: &str) -> PathBuf {
        self.dir.path().join(relative)
    }

    /// Creates or replaces an attribute, with the trailing newline sysfs adds.
    pub fn write(&self, relative: &str, value: &str) -> io::Result<()> {
        let path = self.path(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, format!("{value}\n"))
    }

    pub fn read(&self, relative: &str) -> io::Result<String> {
        Ok(fs::read_to_string(self.path(relative))?.trim().to_owned())
    }

    pub fn symlink(&self, target: &str, link: &str) -> io::Result<()> {
        let link = self.path(link);
        if let Some(parent) = link.parent() {
            fs::create_dir_all(parent)?;
        }
        symlink(target, link)
    }

    /// Makes an attribute impossible to read as a file, like `dell_smm` fan labels that return
    /// `EINVAL`.
    pub fn add_unreadable(&self, relative: &str) -> io::Result<()> {
        fs::create_dir_all(self.path(relative))
    }

    pub fn make_read_only(&self, path: &Path) -> io::Result<()> {
        let mut permissions = fs::metadata(path)?.permissions();
        permissions.set_mode(0o444);
        fs::set_permissions(path, permissions)
    }

    fn write_all(&self, dir: &str, attributes: &[(&str, &str)]) -> io::Result<()> {
        fs::create_dir_all(self.path(dir))?;
        for (name, value) in attributes {
            self.write(&format!("{dir}/{name}"), value)?;
        }
        Ok(())
    }

    /// hwmon device whose directory is `dir` (relative to the root, under `devices/`).
    pub fn add_hwmon_at(
        &self,
        index: u32,
        dir: &str,
        attributes: &[(&str, &str)],
    ) -> io::Result<()> {
        self.write_all(dir, attributes)?;
        self.symlink(
            &format!("../../{dir}"),
            &format!("class/hwmon/hwmon{index}"),
        )
    }

    /// hwmon device registered under `devices/{device}/hwmon/hwmon{index}`.
    pub fn add_hwmon(
        &self,
        index: u32,
        device: &str,
        attributes: &[(&str, &str)],
    ) -> io::Result<()> {
        self.add_hwmon_at(
            index,
            &format!("devices/{device}/hwmon/hwmon{index}"),
            attributes,
        )
    }

    /// Removes the class entry of the hwmon device called `name`, as if its driver unloaded.
    pub fn remove_hwmon(&self, name: &str) -> io::Result<()> {
        for entry in fs::read_dir(self.path("class/hwmon"))? {
            let link = entry?.path();
            let matches = fs::read_to_string(link.join("name")).is_ok_and(|n| n.trim() == name);
            if matches {
                fs::remove_file(&link)?;
            }
        }
        Ok(())
    }

    pub fn add_platform_profile(
        &self,
        index: u32,
        device: &str,
        name: &str,
        choices: &str,
        profile: &str,
    ) -> io::Result<()> {
        let dir = format!("devices/{device}/platform-profile/platform-profile-{index}");
        self.write_all(
            &dir,
            &[("name", name), ("choices", choices), ("profile", profile)],
        )?;
        self.symlink(
            &format!("../../{dir}"),
            &format!("class/platform-profile/platform-profile-{index}"),
        )
    }

    /// Powercap zone at `devices/virtual/powercap/{zone_path}`, linked from `class/powercap`
    /// under the last path component.
    pub fn add_powercap_zone(
        &self,
        zone_path: &str,
        attributes: &[(&str, &str)],
    ) -> io::Result<()> {
        let dir = format!("devices/virtual/powercap/{zone_path}");
        self.write_all(&dir, attributes)?;
        let name = zone_path.rsplit('/').next().unwrap_or(zone_path);
        self.symlink(&format!("../../{dir}"), &format!("class/powercap/{name}"))
    }

    pub fn add_power_supply(
        &self,
        device: &str,
        name: &str,
        attributes: &[(&str, &str)],
    ) -> io::Result<()> {
        let dir = format!("devices/{device}/power_supply/{name}");
        self.write_all(&dir, attributes)?;
        self.symlink(
            &format!("../../{dir}"),
            &format!("class/power_supply/{name}"),
        )
    }

    pub fn add_pci_device(&self, address: &str, attributes: &[(&str, &str)]) -> io::Result<()> {
        self.write_all(&format!("bus/pci/devices/{address}"), attributes)
    }

    fn populate_g15_5530(&self, indices: G15HwmonIndices) -> io::Result<()> {
        self.write_all(
            "class/dmi/id",
            &[
                ("sys_vendor", "Dell Inc."),
                ("product_name", "Dell G15 5530"),
                ("bios_version", "1.36.0"),
            ],
        )?;
        self.add_hwmon(
            indices.alienware_wmi,
            ALIENWARE_WMI_DEVICE,
            &[
                ("name", "alienware_wmi"),
                ("fan1_label", "CPU Fan"),
                ("fan1_input", "4991"),
                ("fan1_min", "0"),
                ("fan1_max", "4800"),
                ("fan1_boost", "100"),
                ("fan2_label", "GPU Fan"),
                ("fan2_input", "4991"),
                ("fan2_min", "0"),
                ("fan2_max", "4800"),
                ("fan2_boost", "100"),
                ("pwm1_auto_channels_temp", "1"),
                ("pwm2_auto_channels_temp", "2"),
                ("temp1_label", "CPU"),
                ("temp1_input", "57000"),
                ("temp2_label", "GPU"),
                ("temp2_input", "44000"),
            ],
        )?;
        self.add_hwmon(
            indices.dell_ddv,
            DELL_DDV_DEVICE,
            &[
                ("name", "dell_ddv"),
                ("fan1_label", "CPU Fan"),
                ("fan1_input", "4991"),
                ("fan2_label", "Video Fan"),
                ("fan2_input", "4991"),
                ("temp1_label", "CPU"),
                ("temp1_input", "57000"),
                ("temp2_label", "Unknown"),
                ("temp2_input", "50000"),
                ("temp3_label", "Unknown"),
                ("temp3_input", "34000"),
                ("temp4_label", "Video"),
                ("temp4_input", "44000"),
                ("temp5_label", "SODIMM"),
                ("temp5_input", "50000"),
                ("temp6_label", "SODIMM 2"),
                ("temp6_input", "48000"),
                ("temp7_label", "Charger"),
                ("temp7_input", "48000"),
            ],
        )?;
        self.add_hwmon(
            indices.dell_smm,
            DELL_SMM_DEVICE,
            &[
                ("name", "dell_smm"),
                ("fan1_input", "4991"),
                ("fan1_min", "0"),
                ("fan1_max", "3700"),
                ("fan1_target", "3700"),
                ("fan2_input", "4991"),
                ("fan2_min", "0"),
                ("fan2_max", "4000"),
                ("fan2_target", "4000"),
                ("pwm1", "255"),
                ("pwm1_enable", "1"),
                ("pwm2", "255"),
                ("pwm2_enable", "1"),
                ("temp1_input", "57000"),
                ("temp2_input", "50000"),
                ("temp3_input", "34000"),
                ("temp4_input", "44000"),
                ("temp5_input", "50000"),
                ("temp6_input", "48000"),
                ("temp7_input", "48000"),
            ],
        )?;
        let smm_dir = format!("devices/{DELL_SMM_DEVICE}/hwmon/hwmon{}", indices.dell_smm);
        self.add_unreadable(&format!("{smm_dir}/fan1_label"))?;
        self.add_unreadable(&format!("{smm_dir}/fan2_label"))?;
        self.add_hwmon(
            indices.coretemp,
            CORETEMP_DEVICE,
            &[
                ("name", "coretemp"),
                ("temp1_label", "Package id 0"),
                ("temp1_input", "56000"),
                ("temp1_max", "100000"),
                ("temp1_crit", "100000"),
                ("temp2_label", "Core 0"),
                ("temp2_input", "47000"),
                ("temp6_label", "Core 4"),
                ("temp6_input", "47000"),
                ("temp33_label", "Core 31"),
                ("temp33_input", "56000"),
            ],
        )?;

        self.add_power_supply(AC_DEVICE, "AC", &[("type", "Mains"), ("online", "1")])?;
        self.add_power_supply(
            BATTERY_DEVICE,
            "BAT0",
            &[
                ("type", "Battery"),
                ("status", "Not charging"),
                ("capacity", "80"),
            ],
        )?;
        self.add_power_supply(
            "platform/USBC000:00",
            "ucsi-source-psy-USBC000:001",
            &[("type", "USB"), ("online", "0")],
        )?;
        self.add_hwmon_at(
            indices.ac,
            &format!("devices/{AC_DEVICE}/power_supply/AC/hwmon{}", indices.ac),
            &[("name", "AC")],
        )?;
        self.add_hwmon_at(
            indices.bat,
            &format!(
                "devices/{BATTERY_DEVICE}/power_supply/BAT0/hwmon{}",
                indices.bat
            ),
            &[
                ("name", "BAT0"),
                ("in0_input", "17000"),
                ("curr1_input", "0"),
            ],
        )?;

        self.add_platform_profile(
            0,
            ALIENWARE_WMI_DEVICE,
            "alienware-wmi",
            "low-power quiet balanced balanced-performance performance custom",
            "performance",
        )?;
        self.add_platform_profile(
            1,
            "faux/dell-pc",
            "dell-pc",
            "cool quiet balanced performance",
            "performance",
        )?;
        self.write("firmware/acpi/platform_profile", "performance")?;
        self.write(
            "firmware/acpi/platform_profile_choices",
            "quiet balanced performance",
        )?;

        self.populate_g15_powercap()?;

        self.write_all(
            "devices/system/cpu/intel_pstate",
            &[
                ("status", "active"),
                ("no_turbo", "0"),
                ("min_perf_pct", "100"),
                ("max_perf_pct", "100"),
                ("hwp_dynamic_boost", "0"),
            ],
        )?;

        self.add_pci_device(
            "0000:00:02.0",
            &[
                ("vendor", "0x8086"),
                ("device", "0xa788"),
                ("class", "0x030000"),
                ("power/runtime_status", "active"),
            ],
        )?;
        self.add_pci_device(
            "0000:01:00.0",
            &[
                ("vendor", "0x10de"),
                ("device", "0x25ec"),
                ("class", "0x030000"),
                ("power/control", "auto"),
                ("power/runtime_status", "active"),
            ],
        )?;
        self.add_pci_device(
            "0000:01:00.1",
            &[
                ("vendor", "0x10de"),
                ("device", "0x2291"),
                ("class", "0x040300"),
                ("power/runtime_status", "suspended"),
            ],
        )
    }

    fn populate_g15_powercap(&self) -> io::Result<()> {
        const MAX_ENERGY: &str = "262143328850";
        self.add_powercap_zone("intel-rapl", &[("enabled", "1")])?;
        self.add_powercap_zone(
            "intel-rapl/intel-rapl:0",
            &[
                ("name", "package-0"),
                ("enabled", "1"),
                ("constraint_0_name", "long_term"),
                ("constraint_0_power_limit_uw", "60000000"),
                ("constraint_0_time_window_us", "55967744"),
                ("constraint_0_max_power_uw", "55000000"),
                ("constraint_1_name", "short_term"),
                ("constraint_1_power_limit_uw", "80000000"),
                ("constraint_1_time_window_us", "2440"),
                ("constraint_1_max_power_uw", "0"),
                ("constraint_2_name", "peak_power"),
                ("constraint_2_power_limit_uw", "242000000"),
                ("constraint_2_max_power_uw", "0"),
                ("energy_uj", "98765432100"),
                ("max_energy_range_uj", MAX_ENERGY),
            ],
        )?;
        for (zone, name) in [("intel-rapl:0:0", "core"), ("intel-rapl:0:1", "uncore")] {
            self.add_powercap_zone(
                &format!("intel-rapl/intel-rapl:0/{zone}"),
                &[
                    ("name", name),
                    ("enabled", "0"),
                    ("constraint_0_name", "long_term"),
                    ("constraint_0_power_limit_uw", "0"),
                    ("constraint_0_time_window_us", "976"),
                    ("energy_uj", "1000"),
                    ("max_energy_range_uj", MAX_ENERGY),
                ],
            )?;
        }
        self.add_powercap_zone(
            "intel-rapl/intel-rapl:1",
            &[
                ("name", "psys"),
                ("enabled", "0"),
                ("constraint_0_name", "long_term"),
                ("constraint_0_power_limit_uw", "0"),
                ("constraint_1_name", "short_term"),
                ("constraint_1_power_limit_uw", "338000000"),
                ("energy_uj", "1000"),
                ("max_energy_range_uj", MAX_ENERGY),
            ],
        )?;
        self.add_powercap_zone("intel-rapl-mmio", &[("enabled", "1")])?;
        self.add_powercap_zone(
            "intel-rapl-mmio/intel-rapl-mmio:0",
            &[
                ("name", "package-0"),
                ("enabled", "1"),
                ("constraint_0_name", "long_term"),
                ("constraint_0_power_limit_uw", "116000000"),
                ("constraint_0_time_window_us", "55967744"),
                ("constraint_0_max_power_uw", "55000000"),
                ("constraint_1_name", "short_term"),
                ("constraint_1_power_limit_uw", "116000000"),
                ("constraint_1_time_window_us", "2440"),
                ("constraint_2_name", "peak_power"),
                ("constraint_2_power_limit_uw", "242000000"),
                ("energy_uj", "12345678900"),
                ("max_energy_range_uj", MAX_ENERGY),
            ],
        )
    }
}

/// True when file permissions do not apply to this process (root or `CAP_DAC_OVERRIDE`), in
/// which case permission-denied scenarios cannot be simulated.
pub fn running_as_root() -> bool {
    let probe = || -> io::Result<bool> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("probe");
        fs::write(&file, "x")?;
        let mut permissions = fs::metadata(&file)?.permissions();
        permissions.set_mode(0o444);
        fs::set_permissions(&file, permissions)?;
        Ok(OpenOptions::new().write(true).open(&file).is_ok())
    };
    probe().unwrap_or(false)
}
