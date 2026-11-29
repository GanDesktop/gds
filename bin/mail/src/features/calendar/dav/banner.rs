//! Desktop surfaces receive a generic title. Event names stay in the account window.
use std::{collections::HashMap, time::Duration};
use zbus::{Connection, Proxy, zvariant::Value};
pub(crate) async fn show(title: String) {
    let publish = async {
        let c = Connection::session().await?;
        let proxy = Proxy::new(
            &c,
            "org.freedesktop.Notifications",
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
        )
        .await?;
        let hints = HashMap::from([
            ("desktop-entry", Value::from("io.github.GanDesktop.Mail")),
            ("category", Value::from("appointment.reminder")),
        ]);
        proxy
            .call::<_, _, u32>(
                "Notify",
                &(
                    "GDS Mail",
                    0u32,
                    "io.github.GanDesktop.Mail",
                    title,
                    "",
                    Vec::<String>::new(),
                    hints,
                    -1i32,
                ),
            )
            .await
    };
    // The inline report remains available when no notification daemon is running.
    let _ = tokio::time::timeout(Duration::from_secs(3), publish).await;
}
