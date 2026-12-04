use super::{Interface, Portal};
use std::time::Duration;
use zbus::{connection::Builder, names::OwnedUniqueName, zvariant::OwnedValue, Connection};

const DESTINATION: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const TIMEOUT: Duration = Duration::from_secs(1);

pub(super) fn probe() -> Portal {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return Portal::default();
    };
    let Ok(builder) = Builder::session() else {
        return Portal::default();
    };
    runtime.block_on(async {
        tokio::time::timeout(TIMEOUT, query(builder))
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default()
    })
}

async fn query(builder: Builder<'_>) -> zbus::Result<Portal> {
    let bus = builder.method_timeout(TIMEOUT).build().await?;
    // 只读已经在线的服务，用唯一总线名防止查询时顺带激活 Portal。
    let name = bus
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "GetNameOwner",
            &(DESTINATION,),
        )
        .await?;
    let owner = name.body().deserialize::<OwnedUniqueName>()?;
    let (screenshot, screen_cast, global_shortcuts, remote_desktop, clipboard) = tokio::join!(
        version(&bus, owner.as_str(), "org.freedesktop.portal.Screenshot"),
        version(&bus, owner.as_str(), "org.freedesktop.portal.ScreenCast"),
        version(
            &bus,
            owner.as_str(),
            "org.freedesktop.portal.GlobalShortcuts"
        ),
        version(&bus, owner.as_str(), "org.freedesktop.portal.RemoteDesktop"),
        version(&bus, owner.as_str(), "org.freedesktop.portal.Clipboard"),
    );
    Ok(Portal {
        screenshot,
        screen_cast,
        global_shortcuts,
        remote_desktop,
        clipboard,
    })
}

async fn version(bus: &Connection, owner: &str, interface: &str) -> Interface {
    match bus
        .call_method(
            Some(owner),
            PATH,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(interface, "version"),
        )
        .await
    {
        Ok(reply) => reply
            .body()
            .deserialize::<OwnedValue>()
            .ok()
            .and_then(|value| u32::try_from(value).ok())
            .map_or(Interface::Unverified, Interface::Version),
        Err(zbus::Error::MethodError(error, _, _))
            if matches!(
                error.as_str(),
                "org.freedesktop.DBus.Error.UnknownInterface"
                    | "org.freedesktop.DBus.Error.UnknownProperty"
                    | "org.freedesktop.DBus.Error.UnknownMethod"
            ) =>
        {
            Interface::Missing
        }
        Err(_) => Interface::Unverified,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::tray_watcher::spawn_isolated_bus;

    struct ScreenCast;

    #[zbus::interface(name = "org.freedesktop.portal.ScreenCast")]
    impl ScreenCast {
        #[zbus(property, name = "version")]
        fn version(&self) -> u32 {
            4
        }
    }

    #[test]
    fn reads_versions_from_running_portal_without_requesting_authorization() {
        let (_directory, _daemon, address) = spawn_isolated_bus("capabilities");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            assert!(query(Builder::address(address.as_str()).unwrap())
                .await
                .is_err());
            let _service = Builder::address(address.as_str())
                .unwrap()
                .name(DESTINATION)
                .unwrap()
                .serve_at(PATH, ScreenCast)
                .unwrap()
                .build()
                .await
                .unwrap();
            let info = query(Builder::address(address.as_str()).unwrap())
                .await
                .unwrap();
            assert_eq!(info.screen_cast, Interface::Version(4));
            assert_eq!(info.global_shortcuts, Interface::Missing);
        });
    }
}
