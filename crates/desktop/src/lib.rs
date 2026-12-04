// SPDX-License-Identifier: AGPL-3.0-or-later
//! The Bakkit window (ADR 0012). Iced draws its own widgets: there is no
//! webview and no GTK here. Retention rules and cryptography live in the
//! agent and the core; this crate presents their state and passes on what
//! the user asks for.

pub mod app;
pub mod backend;
pub mod control;
pub mod effects;
pub mod facts;
pub mod icons;
pub mod model;
pub mod presence;
pub mod text;
pub mod theme;
pub mod update;
pub mod view;
