// SPDX-License-Identifier: AGPL-3.0-or-later
//! Desktop notifications through the Notification portal
//! (`org.freedesktop.portal.Notification`).
//!
//! A notification is a hint and nothing rests on it: the desktop may drop
//! it, and what it says stays on the window's screens until it is no
//! longer true. So a failure here is reported to the caller and that is
//! all.

use ashpd::desktop::notification::{Notification, NotificationProxy, Priority};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// Stable for one subject: a later notice with the same ID replaces
    /// the earlier one instead of standing beside it.
    pub id: String,
    pub title: String,
    pub body: String,
    /// For what stops backups or removes them: shown with high priority.
    pub important: bool,
}

pub struct Notifier {
    portal: NotificationProxy,
}

impl Notifier {
    /// Fails without a session bus.
    pub async fn connect() -> Result<Self, String> {
        NotificationProxy::new()
            .await
            .map(|portal| Self { portal })
            .map_err(|error| error.to_string())
    }

    pub async fn show(&self, notice: &Notice) -> Result<(), String> {
        let notification = Notification::new(&notice.title)
            .body(notice.body.as_str())
            .priority(if notice.important {
                Priority::High
            } else {
                Priority::Normal
            });
        self.portal
            .add_notification(&notice.id, notification)
            .await
            .map_err(|error| error.to_string())
    }

    /// Takes back a notice whose subject is no longer true.
    pub async fn withdraw(&self, id: &str) -> Result<(), String> {
        self.portal
            .remove_notification(id)
            .await
            .map_err(|error| error.to_string())
    }
}
