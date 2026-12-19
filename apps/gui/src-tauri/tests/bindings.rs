//! The TypeScript declarations in `apps/gui/src/bindings.ts` must match the Rust types the
//! web view receives. Regenerate with `UFO_UPDATE_BINDINGS=1 cargo test -p ufo-gui`.
#![cfg(test)]

use std::fs;
use std::path::PathBuf;

use ts_rs::{Config, TS};
use ufo_core::dbus::{
    ActiveProfileDto, AgentDto, CapabilitiesDto, ClockRangeDto, CpuLimitsDto,
    CpuPowerCapabilitiesDto, CurvePointDto, EventDto, ExperimentDto, FanBoostDto, FanCurveDto,
    FanEstimateDto, FanInfoDto, FanScaleDto, GKeyDto, GpuCapabilitiesDto, GpuStateDto, LimitsDto,
    MetricDto, MetricValueDto, PointDto, ProfileDto, ProfileSpecDto, RaplLimitsDto, SampleDto,
    SeriesDto, StateDto, WatchdogDto, WattRangeDto,
};
use ufo_gui::bridge::{
    DaemonStatus, ExperimentEndedPayload, ManualOutcome, OverridePayload, UiError, WatchdogPayload,
};
use ufo_gui::system::{PackageFormat, SystemInfo};
use ufo_gui::tray::TrayLabels;

fn generate() -> String {
    // Timestamps and counts are JSON numbers, not bigints.
    let cfg = Config::new().with_large_int("number");
    let declarations = [
        RaplLimitsDto::decl(&cfg),
        WattRangeDto::decl(&cfg),
        FanBoostDto::decl(&cfg),
        GpuStateDto::decl(&cfg),
        AgentDto::decl(&cfg),
        ActiveProfileDto::decl(&cfg),
        ExperimentDto::decl(&cfg),
        WatchdogDto::decl(&cfg),
        StateDto::decl(&cfg),
        FanInfoDto::decl(&cfg),
        FanEstimateDto::decl(&cfg),
        FanScaleDto::decl(&cfg),
        CurvePointDto::decl(&cfg),
        FanCurveDto::decl(&cfg),
        GKeyDto::decl(&cfg),
        CpuPowerCapabilitiesDto::decl(&cfg),
        GpuCapabilitiesDto::decl(&cfg),
        CapabilitiesDto::decl(&cfg),
        CpuLimitsDto::decl(&cfg),
        ClockRangeDto::decl(&cfg),
        ProfileSpecDto::decl(&cfg),
        ProfileDto::decl(&cfg),
        LimitsDto::decl(&cfg),
        MetricValueDto::decl(&cfg),
        SampleDto::decl(&cfg),
        MetricDto::decl(&cfg),
        PointDto::decl(&cfg),
        SeriesDto::decl(&cfg),
        EventDto::decl(&cfg),
        UiError::decl(&cfg),
        DaemonStatus::decl(&cfg),
        ManualOutcome::decl(&cfg),
        ExperimentEndedPayload::decl(&cfg),
        WatchdogPayload::decl(&cfg),
        OverridePayload::decl(&cfg),
        PackageFormat::decl(&cfg),
        SystemInfo::decl(&cfg),
        TrayLabels::decl(&cfg),
    ];
    let mut out = String::from(
        "// Generated from the Rust types by `UFO_UPDATE_BINDINGS=1 cargo test -p ufo-gui`.\n\
         // Do not edit.\n\n",
    );
    for declaration in declarations {
        out.push_str("export ");
        out.push_str(&declaration);
        out.push_str("\n\n");
    }
    out.truncate(out.trim_end().len());
    out.push('\n');
    out
}

#[test]
fn typescript_bindings_are_up_to_date() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../src/bindings.ts");
    let generated = generate();
    if std::env::var_os("UFO_UPDATE_BINDINGS").is_some() {
        fs::write(&path, generated).unwrap();
        return;
    }
    let committed = fs::read_to_string(&path).unwrap_or_default();
    assert!(
        committed == generated,
        "apps/gui/src/bindings.ts is stale; run UFO_UPDATE_BINDINGS=1 cargo test -p ufo-gui"
    );
}
