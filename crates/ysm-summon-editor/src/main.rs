//! YSM Summon Editor — desktop editor for Rappelz summon data.
//!
//! The UI is a thin layer: views emit [`action::Action`]s, the application
//! reduces them against [`state::AppState`] and sends [`worker::Command`]s to
//! a background thread that owns the database connection.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod action;
mod app;
mod assistant;
mod dialogs;
mod icons;
mod state;
mod textures;
mod theme;
mod views;
mod widgets;
mod worker;

use eframe::egui;
use std::ffi::OsString;
use std::path::PathBuf;

const APP_TITLE: &str = "YSM Summon Editor";

fn main() -> eframe::Result {
    let (demo, draft) = startup_options(std::env::args_os().skip(1));

    let mut viewport = egui::ViewportBuilder::default()
        .with_title(APP_TITLE)
        .with_inner_size([1560.0, 980.0])
        .with_min_inner_size([1100.0, 700.0]);
    if let Some(icon) = theme::window_icon() {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native(
        APP_TITLE,
        options,
        Box::new(move |cc| {
            let mut app = app::EditorApp::new(cc, demo);
            app.startup_draft(draft);
            Ok(Box::new(app))
        }),
    )
}

fn startup_options(args: impl IntoIterator<Item = OsString>) -> (bool, Result<Option<PathBuf>, String>) {
    let mut args = args.into_iter().peekable();
    let mut demo = false;
    let mut path = None;
    let mut error = None;
    while let Some(arg) = args.next() {
        if arg == "--demo" {
            demo = true;
        }
        if arg == "--draft" {
            if args.peek().is_none_or(|v| v.is_empty() || v == "--draft" || v == "--demo") {
                error = Some("Supply a draft JSON file after --draft.".to_owned());
            } else if path.replace(PathBuf::from(args.next().unwrap_or_default())).is_some() {
                error = Some("Specify one draft JSON file per editor window.".to_owned());
            }
        }
    }
    (demo, error.map_or(Ok(path), Err))
}
