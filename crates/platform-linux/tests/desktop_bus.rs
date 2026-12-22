// SPDX-License-Identifier: AGPL-3.0-or-later
//! The tray item, the notifications and the keyring's secret on a real bus.
//!
//! The bus is a `dbus-daemon` of the test's own, with no service
//! directory: nothing of the desktop the test runs on is reached, and
//! nothing appears on anybody's panel. On it the test plays the two
//! parties the production code talks to, a StatusNotifier host and the
//! portals, and checks what they are told.
//!
//! What a real panel makes of it (acceptance P02 and B03) is a check in
//! a real session, and stays one.

use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bakkit_agent::agent::SecretSource;
use bakkit_platform_linux::{
    APP_ID, Notice, Notifier, PortalSecret, Tray, TrayEntry, TrayIcon, TrayLook,
};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const INSIDE: &str = "BAKKIT_TEST_ON_PRIVATE_BUS";

#[test]
fn the_tray_item_and_the_notifications_work_on_a_bus() {
    if let Some(directory) = std::env::var_os(INSIDE) {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime")
            .block_on(on_the_bus(Path::new(&directory)));
    } else {
        within_a_private_bus("the_tray_item_and_the_notifications_work_on_a_bus");
    }
}

/// Setting a device up asks more than once, and so does an agent that is
/// started again.
#[test]
fn the_secret_is_given_as_often_as_it_is_asked_for() {
    if std::env::var_os(INSIDE).is_none() {
        return within_a_private_bus("the_secret_is_given_as_often_as_it_is_asked_for");
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime");
    runtime.block_on(async {
        let _portal = zbus::connection::Builder::session()
            .expect("the bus's address")
            .name("org.freedesktop.portal.Desktop")
            .expect("a name")
            .serve_at("/org/freedesktop/portal/desktop", SecretPortal)
            .expect("a path")
            .build()
            .await
            .expect("a connection to the test's bus");
        for _ in 0..3 {
            let asked = tokio::task::spawn_blocking(|| PortalSecret.secret());
            let secret = tokio::time::timeout(Duration::from_secs(10), asked)
                .await
                .unwrap_or_else(|_| {
                    eprintln!("the portal's answer did not arrive");
                    // The request would hold the runtime for a minute.
                    std::process::exit(1)
                })
                .expect("no panic")
                .expect("a secret");
            assert_eq!(secret.as_slice(), b"the application's secret");
        }
    });
}

/// The session bus is found through the environment, which a running
/// test cannot change for itself: the test starts the bus and then
/// itself again, as a process that was born with the bus's address.
fn within_a_private_bus(test: &str) {
    let directory = std::env::temp_dir().join(format!("bakkit-bus-{}-{test}", std::process::id()));
    std::fs::create_dir_all(&directory).expect("a scratch directory");
    let socket = directory.join("bus");
    let config = directory.join("bus.conf");
    std::fs::write(
        &config,
        format!(
            r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:path={}</listen>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"#,
            socket.display()
        ),
    )
    .expect("the bus configuration");
    let mut bus = Command::new("dbus-daemon")
        .arg(format!("--config-file={}", config.display()))
        .arg("--nofork")
        .stdin(Stdio::null())
        .spawn()
        .expect("dbus-daemon is installed");
    for _ in 0..100 {
        if socket.exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let passed = Command::new(std::env::current_exe().expect("this test's program"))
        .args(["--exact", test, "--nocapture"])
        .env(
            "DBUS_SESSION_BUS_ADDRESS",
            format!("unix:path={}", socket.display()),
        )
        .env("XDG_RUNTIME_DIR", &directory)
        .env(INSIDE, &directory)
        .status();
    let _ = bus.kill();
    let _ = bus.wait();
    let _ = std::fs::remove_dir_all(&directory);
    assert!(passed.expect("the test ran again").success());
}

/// The part of `org.kde.StatusNotifierWatcher` an item uses.
struct Watcher {
    registered: Arc<Mutex<Vec<String>>>,
}

#[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
impl Watcher {
    fn register_status_notifier_item(&self, service: &str) {
        self.registered.lock().unwrap().push(service.to_owned());
    }

    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn protocol_version(&self) -> i32 {
        0
    }
}

/// `org.freedesktop.portal.Notification`, writing down what it is told.
struct Portal {
    told: Arc<Mutex<Vec<String>>>,
}

/// `org.freedesktop.portal.Secret` of a keyring that is unlocked.
struct SecretPortal;

#[zbus::interface(name = "org.freedesktop.portal.Secret")]
impl SecretPortal {
    async fn retrieve_secret(
        &self,
        #[zbus(header)] header: zbus::message::Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
        fd: zbus::zvariant::OwnedFd,
        options: HashMap<String, OwnedValue>,
    ) -> OwnedObjectPath {
        let sender = header.sender().expect("a sender").to_string();
        let request = OwnedObjectPath::try_from(format!(
            "/org/freedesktop/portal/desktop/request/{}/{}",
            sender.trim_start_matches(':').replace('.', "_"),
            words(&options["handle_token"]),
        ))
        .expect("a path");
        std::fs::File::from(std::os::fd::OwnedFd::from(fd))
            .write_all(b"the application's secret")
            .expect("the secret is taken");
        connection
            .emit_signal(
                Some(sender.as_str()),
                &request,
                "org.freedesktop.portal.Request",
                "Response",
                &(0u32, HashMap::<String, OwnedValue>::new()),
            )
            .await
            .expect("the answer is sent");
        request
    }

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        1
    }
}

fn plain<'v>(value: &'v Value<'v>) -> &'v Value<'v> {
    match value {
        Value::Value(inner) => plain(inner),
        other => other,
    }
}

fn words(value: &Value<'_>) -> String {
    match plain(value) {
        Value::Str(words) => words.to_string(),
        other => format!("{other:?}"),
    }
}

#[zbus::interface(name = "org.freedesktop.portal.Notification")]
impl Portal {
    fn add_notification(&self, id: &str, notification: HashMap<String, OwnedValue>) {
        let field = |name: &str| notification.get(name).map(|value| words(value));
        self.told.lock().unwrap().push(format!(
            "add {id}: {} / {} / {}",
            field("title").unwrap_or_default(),
            field("body").unwrap_or_default(),
            field("priority").unwrap_or_default(),
        ));
    }

    fn remove_notification(&self, id: &str) {
        self.told.lock().unwrap().push(format!("remove {id}"));
    }

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        1
    }
}

async fn until(what: &str, mut holds: impl FnMut() -> bool) {
    for _ in 0..250 {
        if holds() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("waited in vain for {what}");
}

/// What a host reads of an item, without a cache between: the item says
/// that something changed with signals of its own.
async fn property(host: &zbus::Connection, service: &str, name: &str) -> Value<'static> {
    let value: OwnedValue = zbus::Proxy::new(
        host,
        service,
        "/StatusNotifierItem",
        "org.freedesktop.DBus.Properties",
    )
    .await
    .expect("a proxy")
    .call("Get", &("org.kde.StatusNotifierItem", name))
    .await
    .unwrap_or_else(|error| panic!("{name}: {error}"));
    value.into()
}

#[derive(Debug, PartialEq)]
struct Line {
    id: i32,
    label: String,
    enabled: bool,
    separator: bool,
}

type Layout = (u32, (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>));

async fn menu(host: &zbus::Connection, service: &str, path: &str) -> Vec<Line> {
    let (_, (_, _, children)): Layout =
        zbus::Proxy::new(host, service, path, "com.canonical.dbusmenu")
            .await
            .expect("a proxy")
            .call("GetLayout", &(0i32, -1i32, Vec::<String>::new()))
            .await
            .expect("the menu's layout");
    children
        .iter()
        .map(|child| {
            let Value::Structure(entry) = plain(child) else {
                panic!("not a menu entry: {child:?}");
            };
            let [Value::I32(id), Value::Dict(properties), _] = entry.fields() else {
                panic!("not a menu entry: {entry:?}");
            };
            let mut line = Line {
                id: *id,
                label: String::new(),
                enabled: true,
                separator: false,
            };
            for (key, value) in properties.iter() {
                match (words(key).as_str(), plain(value)) {
                    ("label", Value::Str(label)) => line.label = label.to_string(),
                    ("enabled", Value::Bool(enabled)) => line.enabled = *enabled,
                    ("type", Value::Str(kind)) => line.separator = kind.as_str() == "separator",
                    _ => {}
                }
            }
            line
        })
        .collect()
}

fn look(icon: TrayIcon, status: &str, commands: &[(&str, &'static str)]) -> TrayLook<&'static str> {
    let mut entries = vec![TrayEntry::Separator];
    entries.extend(commands.iter().map(|(label, command)| TrayEntry::Command {
        label: (*label).to_owned(),
        command: *command,
    }));
    TrayLook {
        icon,
        status: status.to_owned(),
        entries,
        on_click: "open",
    }
}

async fn on_the_bus(directory: &Path) {
    let registered = Arc::new(Mutex::new(Vec::new()));
    let told = Arc::new(Mutex::new(Vec::new()));
    let host = zbus::connection::Builder::session()
        .expect("the bus's address")
        .name("org.kde.StatusNotifierWatcher")
        .expect("a name")
        .name("org.freedesktop.portal.Desktop")
        .expect("a name")
        .serve_at(
            "/StatusNotifierWatcher",
            Watcher {
                registered: Arc::clone(&registered),
            },
        )
        .expect("a path")
        .serve_at(
            "/org/freedesktop/portal/desktop",
            Portal {
                told: Arc::clone(&told),
            },
        )
        .expect("a path")
        .build()
        .await
        .expect("a connection to the test's bus");

    let picked = Arc::new(Mutex::new(Vec::new()));
    let mut tray = Tray::start(
        directory,
        look(
            TrayIcon::Protected,
            "Your files are backed up",
            &[
                ("Open Bakkit", "open"),
                ("Back up now", "back-up"),
                ("Quit Bakkit", "quit"),
            ],
        ),
        {
            let picked = Arc::clone(&picked);
            move |command| picked.lock().unwrap().push(command)
        },
    )
    .await
    .expect("the item starts");

    until("the item to register with the host", || {
        !registered.lock().unwrap().is_empty()
    })
    .await;
    let service = registered.lock().unwrap()[0].clone();

    // What a panel reads.
    assert_eq!(words(&property(&host, &service, "Id").await), APP_ID);
    assert_eq!(words(&property(&host, &service, "Title").await), "Bakkit");
    assert_eq!(words(&property(&host, &service, "Status").await), "Active");
    let icon = words(&property(&host, &service, "IconName").await);
    assert_eq!(icon, "com.hawwwran.bakkit-protected-symbolic");
    let theme_path = words(&property(&host, &service, "IconThemePath").await);
    assert!(theme_path.ends_with("/icons"), "{theme_path}");
    for place in ["", "hicolor/symbolic/apps"] {
        let file = Path::new(&theme_path)
            .join(place)
            .join(format!("{icon}.svg"));
        assert!(file.is_file(), "{} is where a host looks", file.display());
    }
    let tool_tip = format!("{:?}", property(&host, &service, "ToolTip").await);
    assert!(tool_tip.contains("Your files are backed up"), "{tool_tip}");
    let menu_path = match plain(&property(&host, &service, "Menu").await) {
        Value::ObjectPath(path) => path.to_string(),
        other => panic!("the menu's path: {other:?}"),
    };

    let lines = menu(&host, &service, &menu_path).await;
    let shown: Vec<(&str, bool, bool)> = lines
        .iter()
        .map(|line| (line.label.as_str(), line.enabled, line.separator))
        .collect();
    assert_eq!(
        shown,
        [
            // The status is read, not pressed.
            ("Your files are backed up", false, false),
            ("", true, true),
            ("Open Bakkit", true, false),
            ("Back up now", true, false),
            ("Quit Bakkit", true, false),
        ]
    );

    // A pick in the menu, and a click on the icon.
    let dbusmenu = zbus::Proxy::new(
        &host,
        service.as_str(),
        menu_path.as_str(),
        "com.canonical.dbusmenu",
    )
    .await
    .expect("a proxy");
    let back_up = lines
        .iter()
        .find(|line| line.label == "Back up now")
        .unwrap();
    dbusmenu
        .call::<_, _, ()>("Event", &(back_up.id, "clicked", Value::from(0i32), 0u32))
        .await
        .expect("the pick is taken");
    until("the pick to arrive", || picked.lock().unwrap().len() == 1).await;
    zbus::Proxy::new(
        &host,
        service.as_str(),
        "/StatusNotifierItem",
        "org.kde.StatusNotifierItem",
    )
    .await
    .expect("a proxy")
    .call::<_, _, ()>("Activate", &(0i32, 0i32))
    .await
    .expect("the click is taken");
    until("the click to arrive", || picked.lock().unwrap().len() == 2).await;
    assert_eq!(*picked.lock().unwrap(), ["back-up", "open"]);

    // Another state: another icon, other words, another menu.
    assert!(
        tray.show(look(
            TrayIcon::Paused,
            "Backups are paused",
            &[("Open Bakkit", "open"), ("Resume my_backups", "resume")],
        ))
        .await
    );
    assert_eq!(
        words(&property(&host, &service, "IconName").await),
        "com.hawwwran.bakkit-paused-symbolic"
    );
    let lines = menu(&host, &service, &menu_path).await;
    let labels: Vec<&str> = lines.iter().map(|line| line.label.as_str()).collect();
    assert_eq!(
        labels,
        // The underscore is doubled on the wire, so that the host shows
        // one and takes none for an access key.
        [
            "Backups are paused",
            "",
            "Open Bakkit",
            "Resume my__backups"
        ]
    );
    let resume = lines.last().unwrap();
    dbusmenu
        .call::<_, _, ()>("Event", &(resume.id, "clicked", Value::from(0i32), 0u32))
        .await
        .expect("the pick is taken");
    until("the second pick to arrive", || {
        picked.lock().unwrap().len() == 3
    })
    .await;
    assert_eq!(picked.lock().unwrap()[2], "resume");

    // Notifications: shown with their priority, replaced by ID, taken back.
    let notifier = Notifier::connect().await.expect("the portal is there");
    notifier
        .show(&Notice {
            id: "closure".to_owned(),
            title: "Account closure is pending".to_owned(),
            body: "Backups have stopped.".to_owned(),
            important: true,
        })
        .await
        .expect("shown");
    notifier
        .show(&Notice {
            id: "locked".to_owned(),
            title: "Bakkit is locked".to_owned(),
            body: String::new(),
            important: false,
        })
        .await
        .expect("shown");
    notifier.withdraw("closure").await.expect("taken back");
    assert_eq!(
        *told.lock().unwrap(),
        [
            "add closure: Account closure is pending / Backups have stopped. / high",
            "add locked: Bakkit is locked /  / normal",
            "remove closure",
        ]
    );

    // Quit: the item leaves the bus.
    tray.stop().await;
    let bus = zbus::fdo::DBusProxy::new(&host).await.expect("the bus");
    let name = zbus::names::BusName::try_from(service.as_str()).expect("a bus name");
    for _ in 0..250 {
        if !bus.name_has_owner(name.clone()).await.expect("an answer") {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the item is still on the bus after it was stopped");
}
