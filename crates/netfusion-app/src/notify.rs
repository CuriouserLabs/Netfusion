//! Desktop notifications over the session bus (org.freedesktop.Notifications). Best effort.

use std::collections::HashMap;

#[zbus::proxy(interface = "org.freedesktop.Notifications", default_service = "org.freedesktop.Notifications", default_path = "/org/freedesktop/Notifications")]
trait Notifications {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: &str,
        replaces_id: u32,
        app_icon: &str,
        summary: &str,
        body: &str,
        actions: Vec<&str>,
        hints: HashMap<&str, zbus::Variant<'_>>,
        expire_timeout: i32,
    ) -> zbus::Result<u32>;
}

pub struct Notifier {
    conn: Option<zbus::Connection>,
}

impl Notifier {
    pub async fn connect() -> Self {
        Self { conn: zbus::Connection::session().await.ok() }
    }

    /// Returns `false` when no notification daemon could be reached.
    pub async fn send(&self, summary: &str, body: &str) -> bool {
        let Some(conn) = &self.conn else { return false };
        let Ok(proxy) = NotificationsProxy::new(conn).await else { return false };
        proxy.notify("NetFusion", 0, "netfusion", summary, body, vec![], HashMap::new(), 8000).await.is_ok()
    }
}
