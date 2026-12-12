//! Desktop notifications, for what happens while the window is closed.

use std::collections::HashMap;

use zbus::{Connection, Variant};

pub async fn send(title: &str, body: &str, urgent: bool) {
    if let Err(error) = notify(title, body, urgent).await {
        eprintln!("ufo-gui: notification not shown: {error}");
    }
}

async fn notify(title: &str, body: &str, urgent: bool) -> zbus::Result<()> {
    let hints = HashMap::from([
        ("desktop-entry", Variant::from("io.github.lucastelso.ufo")),
        ("urgency", Variant::from(if urgent { 2u8 } else { 1u8 })),
    ]);
    let actions: &[&str] = &[];
    Connection::session()
        .await?
        .call_method(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            Some("org.freedesktop.Notifications"),
            "Notify",
            &(
                "ufo",
                0u32,
                "io.github.lucastelso.ufo",
                title,
                body,
                actions,
                hints,
                -1i32,
            ),
        )
        .await?;
    Ok(())
}
