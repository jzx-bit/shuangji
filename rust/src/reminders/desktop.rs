use anyhow::{Result, ensure};

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(not(windows))]
pub fn send(heading: &str, body: &str) -> Result<()> {
    use anyhow::Context;
    use std::{collections::HashMap, sync::Mutex, time::Duration};
    use zbus::{
        blocking::{Connection, connection::Builder},
        zvariant::Value,
    };

    const SERVICE: &str = "org.freedesktop.Notifications";
    const APP_ID: &str = "io.github.jzxbit.plan";
    // GNOME watches the D-Bus owner of a desktop-entry notification. A
    // short-lived notify-send process can disappear before the banner paints.
    // Keep the owner alive even when the thread testing notifications exits.
    static BUS: Mutex<Option<Connection>> = Mutex::new(None);
    let mut bus = BUS.lock().expect("notification connection lock");
    if bus.is_none() {
        *bus = Some(
            Builder::session()?
                .method_timeout(Duration::from_secs(5))
                .build()
                .context("连接桌面通知服务失败")?,
        );
    }
    let hints = HashMap::from([
        ("desktop-entry", Value::from(APP_ID)),
        ("urgency", Value::from(1u8)),
    ]);
    let args = (
        crate::APP_NAME,
        0u32,
        APP_ID,
        heading,
        escape(body),
        Vec::<&str>::new(),
        hints,
        12_000i32,
    );
    let reply = bus.as_ref().unwrap().call_method(
        Some(SERVICE),
        "/org/freedesktop/Notifications",
        Some(SERVICE),
        "Notify",
        &args,
    );
    let reply = match reply {
        Ok(reply) => reply,
        Err(err) => {
            // Recover for the next notification, never retry an ambiguous send.
            *bus = None;
            return Err(err).context("桌面通知服务没有确认接收");
        }
    };
    let id: u32 = reply.body().deserialize()?;
    ensure!(id != 0, "桌面通知服务未返回有效编号");
    Ok(())
}

#[cfg(windows)]
pub fn send(heading: &str, body: &str) -> Result<()> {
    use windows::{
        Data::Xml::Dom::XmlDocument,
        UI::Notifications::{NotificationSetting, ToastNotification, ToastNotificationManager},
        core::HSTRING,
    };
    let xml = XmlDocument::new()?;
    let data = format!(
        r#"<toast><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual></toast>"#,
        escape(heading),
        escape(body)
    );
    xml.LoadXml(&HSTRING::from(data))?;
    let toast = ToastNotification::CreateToastNotification(&xml)?;
    let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(
        "io.github.jzxbit.plan",
    ))?;
    ensure!(
        notifier.Setting()? == NotificationSetting::Enabled,
        "请在 Windows 设置中允许爽记发送通知"
    );
    notifier.Show(&toast)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn titles_are_plain_text() {
        assert_eq!(super::escape("<img src='x'>&"), "&lt;img src='x'&gt;&amp;");
    }
}
