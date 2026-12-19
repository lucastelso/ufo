//! Commands that talk to the daemon. Each writes to `out` so tests can capture it.

use std::io::Write;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Context;
use futures_util::StreamExt;
use serde_json::json;
use tokio::sync::oneshot;
use ufo_core::cooling::CurveSensor;
use ufo_core::dbus::{MetricValueDto, ProfileSpecDto, SampleDto};
use zbus::Connection;

use crate::args::{
    Command, CurveAction, ExperimentAction, GmodeAction, ProfileAction, TelemetryAction, Toggle,
};
use crate::format;
use crate::proxy::{ExperimentEndedStream, ManagerProxy, TelemetryProxy};
use crate::scales::Scales;
use crate::spec::merge_manual;

/// Whether `experiment start` and `profile try` may ask for confirmation on the terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interaction {
    Prompt,
    NoWait,
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or_default()
}

fn ms(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

fn print_json(out: &mut dyn Write, value: &impl serde::Serialize) -> anyhow::Result<()> {
    serde_json::to_writer_pretty(&mut *out, value)?;
    writeln!(out)?;
    Ok(())
}

fn done(out: &mut dyn Write, json: bool, message: &str) -> anyhow::Result<bool> {
    if json {
        print_json(out, &json!({ "ok": true }))?;
    } else {
        writeln!(out, "{message}")?;
    }
    Ok(true)
}

/// Runs a daemon command. Returns false when the outcome is a failure the user should see in
/// the exit status (for example an experiment that rolled back).
pub async fn execute(
    command: &Command,
    connection: &Connection,
    json: bool,
    interaction: Interaction,
    out: &mut dyn Write,
) -> anyhow::Result<bool> {
    let manager = ManagerProxy::new(connection).await?;
    match command {
        Command::Status => {
            let state = manager.get_state().await?;
            let telemetry = TelemetryProxy::new(connection).await?;
            let sample = telemetry.recent(5).await.ok().and_then(|mut s| s.pop());
            if json {
                print_json(out, &json!({ "state": state, "sample": sample }))?;
            } else {
                write!(out, "{}", format::state(&state, sample.as_ref(), now_ms()))?;
            }
            Ok(true)
        }
        Command::Caps => {
            let caps = manager.get_capabilities().await?;
            let limits = manager.get_limits().await?;
            if json {
                print_json(out, &json!({ "capabilities": caps, "limits": limits }))?;
            } else {
                write!(out, "{}", format::capabilities(&caps, &limits))?;
            }
            Ok(true)
        }
        Command::Gmode {
            action: GmodeAction::Toggle,
        } => {
            manager.toggle_gmode().await?;
            let profile = manager.get_state().await?.thermal_profile;
            let message = match profile.as_deref() {
                Some("performance") => "G-Mode on".to_owned(),
                Some(other) => format!("G-Mode off ({other})"),
                None => "G-Mode toggled".to_owned(),
            };
            done(out, json, &message)
        }
        Command::Gmode {
            action: GmodeAction::Key { value: None },
        } => {
            let key = manager.get_g_key().await?;
            if json {
                print_json(out, &key)?;
            } else {
                writeln!(out, "{}", format::g_key(&key))?;
            }
            Ok(true)
        }
        Command::Gmode {
            action: GmodeAction::Key { value: Some(value) },
        } => {
            let on = *value == Toggle::On;
            manager.set_g_key(on).await?;
            let message = if on {
                "the G key will toggle G-Mode"
            } else {
                "the G key will not toggle G-Mode"
            };
            done(out, json, message)
        }
        Command::Events { since, limit } => {
            let telemetry = TelemetryProxy::new(connection).await?;
            let events = telemetry.events(now_ms() - ms(*since), *limit).await?;
            if json {
                print_json(out, &events)?;
            } else {
                write!(out, "{}", format::events(&events))?;
            }
            Ok(true)
        }
        Command::Remember { value: None } => {
            let remember = manager.get_remember_mode().await?;
            if json {
                print_json(out, &json!({ "remember_mode": remember }))?;
            } else if remember {
                writeln!(out, "on: your last mode comes back after a restart")?;
            } else {
                writeln!(
                    out,
                    "off: only firmware and boot-validated profiles come back after a restart"
                )?;
            }
            Ok(true)
        }
        Command::Remember { value: Some(value) } => {
            let on = *value == Toggle::On;
            manager.set_remember_mode(on).await?;
            let message = if on {
                "your last mode will come back after a restart"
            } else {
                "your last mode will not come back after a restart"
            };
            done(out, json, message)
        }
        Command::RestoreDefaults => {
            manager.restore_firmware_defaults().await?;
            done(out, json, "firmware values restored")
        }
        Command::Curve { action } => curve(action, &manager, json, out).await,
        Command::Profile { action } => profile(action, &manager, json, interaction, out).await,
        Command::Experiment { action } => {
            experiment(action, &manager, json, interaction, out).await
        }
        Command::Set {
            spec,
            fans,
            auto,
            timeout,
            no_wait,
        } => {
            let scales = Scales::fetch(&manager).await;
            let dto = if *auto {
                ProfileSpecDto::default()
            } else {
                if spec.is_empty() && fans.is_empty() {
                    anyhow::bail!(
                        "give at least one setting, for example --fan 1=50% or --pl1 35 --pl2 \
                         45; --auto returns everything to the firmware"
                    );
                }
                let current = manager
                    .get_state()
                    .await?
                    .active_profile
                    .map(|a| a.spec)
                    .unwrap_or_default();
                let fans: Vec<_> = fans.iter().map(|level| level.resolve(&scales)).collect();
                merge_manual(&current, &spec.to_dto(), &fans)
            };
            // Subscribed before the call, so an immediate rollback is not missed.
            let ended = manager.receive_experiment_ended().await?;
            let (mode, id) = manager.set_manual(&dto, timeout.unwrap_or(0)).await?;
            match mode.as_str() {
                "experiment" => {
                    if !json {
                        writeln!(
                            out,
                            "applied beyond the factory values: {}",
                            format::describe_spec(&dto, &scales)
                        )?;
                    }
                    let interaction = if *no_wait {
                        Interaction::NoWait
                    } else {
                        interaction
                    };
                    follow_experiment(&manager, ended, &id, json, interaction, out).await
                }
                "released" => done(
                    out,
                    json,
                    "manual settings released; the firmware is in charge",
                ),
                _ => done(
                    out,
                    json,
                    &format!("applied: {}", format::describe_spec(&dto, &scales)),
                ),
            }
        }
        Command::Telemetry { action } => telemetry(action, connection, json, out).await,
        Command::Doctor => anyhow::bail!("doctor runs without a daemon connection"),
    }
}

async fn curve(
    action: &CurveAction,
    manager: &ManagerProxy<'_>,
    json: bool,
    out: &mut dyn Write,
) -> anyhow::Result<bool> {
    match action {
        CurveAction::Show => {
            let curves = manager.get_fan_curves().await?;
            if json {
                print_json(out, &curves)?;
            } else {
                write!(out, "{}", format::fan_curves(&curves))?;
            }
            Ok(true)
        }
        CurveAction::Set {
            fan,
            points,
            sensor,
        } => {
            let sensor = match sensor {
                Some(sensor) => CurveSensor::from(*sensor).as_str().to_owned(),
                None => manager
                    .get_fan_curves()
                    .await?
                    .into_iter()
                    .find(|c| c.fan == *fan)
                    .map(|c| c.sensor)
                    .with_context(|| format!("no fan {fan} with a curve"))?,
            };
            manager.set_fan_curve(*fan, &sensor, points).await?;
            done(out, json, &format!("fan {fan} has a new curve"))
        }
        CurveAction::Reset { fan } => {
            manager.set_fan_curve(*fan, "", &[]).await?;
            done(
                out,
                json,
                &format!("fan {fan} is back at the default curve"),
            )
        }
    }
}

async fn profile(
    action: &ProfileAction,
    manager: &ManagerProxy<'_>,
    json: bool,
    interaction: Interaction,
    out: &mut dyn Write,
) -> anyhow::Result<bool> {
    match action {
        ProfileAction::List => {
            let profiles = manager.list_profiles().await?;
            if json {
                print_json(out, &profiles)?;
            } else {
                write!(
                    out,
                    "{}",
                    format::profiles(&profiles, &Scales::fetch(manager).await)
                )?;
            }
            Ok(true)
        }
        ProfileAction::Show { name } => {
            let profile = manager
                .list_profiles()
                .await?
                .into_iter()
                .find(|p| &p.name == name)
                .with_context(|| format!("no profile named {name}"))?;
            if json {
                print_json(out, &profile)?;
            } else {
                let scales = Scales::fetch(manager).await;
                write!(
                    out,
                    "{}",
                    format::profiles(std::slice::from_ref(&profile), &scales)
                )?;
            }
            Ok(true)
        }
        ProfileAction::Apply { name } => {
            manager.apply_profile(name).await?;
            done(out, json, &format!("{name} applied"))
        }
        ProfileAction::Save { name, spec } => {
            if spec.is_empty() {
                anyhow::bail!("give at least one setting, for example --pl1 35 --pl2 45");
            }
            manager.save_profile(name, &spec.to_dto()).await?;
            done(
                out,
                json,
                &format!("{name} saved as a draft; try it with `ufoctl profile try {name}`"),
            )
        }
        ProfileAction::Try {
            name,
            timeout,
            no_wait,
        } => {
            let ended = manager.receive_experiment_ended().await?;
            let id = manager.try_profile(name, timeout.unwrap_or(0)).await?;
            let interaction = if *no_wait {
                Interaction::NoWait
            } else {
                interaction
            };
            follow_experiment(manager, ended, &id, json, interaction, out).await
        }
        ProfileAction::Delete { name } => {
            manager.delete_profile(name).await?;
            done(out, json, &format!("{name} deleted"))
        }
        ProfileAction::BootValidate { name, off } => {
            manager.set_boot_validated(name, !off).await?;
            let message = if *off {
                format!("{name} will not be restored at boot")
            } else {
                format!("{name} will be restored at boot")
            };
            done(out, json, &message)
        }
    }
}

async fn experiment(
    action: &ExperimentAction,
    manager: &ManagerProxy<'_>,
    json: bool,
    interaction: Interaction,
    out: &mut dyn Write,
) -> anyhow::Result<bool> {
    match action {
        ExperimentAction::Start {
            spec,
            timeout,
            no_wait,
        } => {
            if spec.is_empty() {
                anyhow::bail!("give at least one setting, for example --pl1 35 --pl2 45");
            }
            // Subscribed before starting, so an immediate rollback is not missed.
            let ended = manager.receive_experiment_ended().await?;
            let dto = spec.to_dto();
            let id = manager.start_experiment(&dto, timeout.unwrap_or(0)).await?;
            if !json {
                let scales = Scales::fetch(manager).await;
                writeln!(out, "applied: {}", format::describe_spec(&dto, &scales))?;
            }
            let interaction = if *no_wait {
                Interaction::NoWait
            } else {
                interaction
            };
            follow_experiment(manager, ended, &id, json, interaction, out).await
        }
        ExperimentAction::Confirm { id } => {
            manager.confirm_experiment(id).await?;
            done(
                out,
                json,
                &format!("experiment {id} confirmed; the settings stay"),
            )
        }
        ExperimentAction::Revert { id } => {
            manager.revert_experiment(id).await?;
            done(out, json, &format!("experiment {id} rolled back"))
        }
    }
}

fn is_yes(answer: &str) -> bool {
    matches!(
        answer.trim().to_ascii_lowercase().as_str(),
        "y" | "yes" | "s" | "sim"
    )
}

/// Reads one line on a plain thread: a blocking read must not keep the runtime from exiting.
fn read_answer() -> oneshot::Receiver<Option<String>> {
    let (sender, receiver) = oneshot::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let answer = std::io::stdin().read_line(&mut line).ok().map(|_| line);
        let _ = sender.send(answer);
    });
    receiver
}

async fn ended_with(stream: &mut ExperimentEndedStream, id: &str) -> Option<(String, String)> {
    while let Some(signal) = stream.next().await {
        if let Ok(args) = signal.args()
            && args.id == id
        {
            return Some((args.outcome.clone(), args.reason.clone()));
        }
    }
    None
}

async fn follow_experiment(
    manager: &ManagerProxy<'_>,
    mut ended: ExperimentEndedStream,
    id: &str,
    json: bool,
    interaction: Interaction,
    out: &mut dyn Write,
) -> anyhow::Result<bool> {
    let deadline_ms = manager
        .get_state()
        .await?
        .experiment
        .filter(|e| e.id == id)
        .map(|e| e.deadline_ms);
    if json {
        print_json(out, &json!({ "id": id, "deadline_ms": deadline_ms }))?;
        return Ok(true);
    }
    let Some(deadline_ms) = deadline_ms else {
        writeln!(out, "experiment {id} already ended")?;
        return Ok(false);
    };
    writeln!(
        out,
        "experiment {id} rolls back at {} unless confirmed",
        format::local_time(deadline_ms, "%H:%M:%S")
    )?;
    if interaction == Interaction::NoWait {
        writeln!(
            out,
            "keep it with `ufoctl experiment confirm {id}`, undo it with `ufoctl experiment revert {id}`"
        )?;
        return Ok(true);
    }
    write!(out, "keep these settings? [y/N] ")?;
    out.flush()?;
    let remaining = Duration::from_millis(u64::try_from(deadline_ms - now_ms()).unwrap_or(0));
    tokio::select! {
        answer = read_answer() => {
            if answer.ok().flatten().is_some_and(|a| is_yes(&a)) {
                manager.confirm_experiment(id).await?;
                writeln!(out, "kept")?;
                Ok(true)
            } else {
                manager.revert_experiment(id).await?;
                writeln!(out, "rolled back")?;
                Ok(true)
            }
        }
        result = ended_with(&mut ended, id) => {
            let reason = result.map(|(_, reason)| reason).unwrap_or_default();
            writeln!(out, "\nufod rolled the settings back ({reason})")?;
            Ok(false)
        }
        () = tokio::time::sleep(remaining + Duration::from_secs(2)) => {
            writeln!(out, "\nnot confirmed in time; ufod rolled the settings back")?;
            Ok(false)
        }
    }
}

async fn telemetry(
    action: &TelemetryAction,
    connection: &Connection,
    json: bool,
    out: &mut dyn Write,
) -> anyhow::Result<bool> {
    let telemetry = TelemetryProxy::new(connection).await?;
    match action {
        TelemetryAction::Tail { count } => {
            let mut samples = telemetry.receive_sample().await?;
            let mut seen = 0;
            loop {
                let signal = tokio::select! {
                    signal = samples.next() => signal,
                    _ = tokio::signal::ctrl_c() => None,
                };
                let Some(signal) = signal else {
                    break;
                };
                let args = signal.args()?;
                let sample = SampleDto {
                    ts_ms: args.ts_ms,
                    values: args
                        .values
                        .iter()
                        .map(|v| MetricValueDto {
                            key: v.key.clone(),
                            value: v.value,
                        })
                        .collect(),
                    profile: args.profile.clone(),
                    power_source: args.power_source.clone(),
                };
                if json {
                    serde_json::to_writer(&mut *out, &sample)?;
                    writeln!(out)?;
                } else {
                    writeln!(
                        out,
                        "{}  {}  [{} {}]",
                        format::local_time(sample.ts_ms, "%H:%M:%S"),
                        format::sample_line(&sample),
                        sample.profile,
                        sample.power_source
                    )?;
                }
                out.flush()?;
                seen += 1;
                if count.is_some_and(|c| seen >= c) {
                    break;
                }
            }
            Ok(true)
        }
        TelemetryAction::Query {
            metrics,
            since,
            granularity,
        } => {
            let keys: Vec<&str> = metrics.iter().map(String::as_str).collect();
            let now = now_ms();
            let series = telemetry
                .query(&keys, now - ms(*since), now + 1, granularity)
                .await?;
            if json {
                print_json(out, &series)?;
            } else {
                write!(out, "{}", format::series(&series))?;
            }
            Ok(true)
        }
        TelemetryAction::Metrics => {
            let metrics = telemetry.list_metrics().await?;
            if json {
                print_json(out, &metrics)?;
            } else {
                for metric in metrics {
                    writeln!(out, "{:<16}{}", metric.key, metric.unit)?;
                }
            }
            Ok(true)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmation_answers() {
        for yes in ["y", "Y\n", " yes ", "s", "sim"] {
            assert!(is_yes(yes), "{yes:?}");
        }
        for no in ["", "n", "no", "nope", "\n"] {
            assert!(!is_yes(no), "{no:?}");
        }
    }
}
