//! Authorization of mutating D-Bus calls through polkit.

use std::collections::{BTreeSet, HashMap};

use zbus::Connection;
use zbus::message::Header;
use zbus_polkit::policykit1::{AuthorityProxy, CheckAuthorizationFlags, Subject};

use crate::dbus::UfoError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Action {
    /// Apply confirmed profiles and toggle G-Mode.
    ApplyProfile,
    /// Change settings live within the factory values.
    Tune,
    /// Start experiments with arbitrary settings.
    Experiment,
    /// Save, delete and boot-validate profiles.
    ManageProfiles,
}

impl Action {
    pub const fn id(self) -> &'static str {
        match self {
            Action::ApplyProfile => "io.github.lucastelso.ufo.apply-profile",
            Action::Tune => "io.github.lucastelso.ufo.tune",
            Action::Experiment => "io.github.lucastelso.ufo.experiment",
            Action::ManageProfiles => "io.github.lucastelso.ufo.manage-profiles",
        }
    }
}

pub enum Authorizer {
    /// polkit on the system bus.
    Polkit(Connection),
    /// Every peer on a session bus runs as the daemon's own user, so there is nothing to check.
    SessionBus,
    /// Grants exactly these actions, for tests.
    Fixed(BTreeSet<Action>),
}

impl Authorizer {
    /// Asks polkit about the sender of `header`, letting it prompt for a password when the
    /// policy says so. This can take as long as the user takes to answer, so callers must not
    /// hold locks while waiting.
    pub async fn check(&self, header: &Header<'_>, action: Action) -> Result<(), UfoError> {
        let denied = || UfoError::NotAuthorized(format!("{} was not granted", action.id()));
        match self {
            Authorizer::SessionBus => Ok(()),
            Authorizer::Fixed(granted) => {
                if granted.contains(&action) {
                    Ok(())
                } else {
                    Err(denied())
                }
            }
            Authorizer::Polkit(connection) => {
                let subject = Subject::new_for_message_header(header)
                    .map_err(|e| UfoError::NotAuthorized(format!("unknown caller: {e}")))?;
                let authority = AuthorityProxy::new(connection)
                    .await
                    .map_err(|e| UfoError::NotAuthorized(format!("polkit unavailable: {e}")))?;
                let result = authority
                    .check_authorization(
                        &subject,
                        action.id(),
                        &HashMap::new(),
                        CheckAuthorizationFlags::ALLOW_USER_INTERACTION,
                        "",
                    )
                    .await
                    .map_err(|e| UfoError::NotAuthorized(format!("polkit check failed: {e}")))?;
                if result.is_authorized {
                    Ok(())
                } else {
                    Err(denied())
                }
            }
        }
    }
}
