//! Database connection and dump folder settings.
//!
//! A two-column form: labels in a fixed column, every control starting on
//! one shared line, help text under the control it belongs to.

use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{self, RichText, Ui};
use ysm_data::assistant_usage::{self, TokenUsage};
use ysm_data::{AppSettings, DatabaseEngine};

use super::DialogContext;
use crate::action::Action;
use crate::assistant;
use crate::icons;
use crate::theme::{self, color, space};
use crate::widgets::{self, modal};
use crate::worker::{Command, Event};

/// Width of ordinary fields; the port field is a short numeric.
const FIELD_WIDTH: f32 = 280.0;
const PORT_WIDTH: f32 = 80.0;
const USAGE_REFRESH: Duration = Duration::from_secs(4);

#[derive(Clone, Copy, Default, PartialEq)]
enum Tab {
    #[default]
    General,
    ChatGpt,
}

#[derive(Default)]
struct Background<T> {
    value: Option<Result<T, String>>,
    pending: Option<Receiver<Result<T, String>>>,
}

impl<T: Send + 'static> Background<T> {
    fn start(&mut self, ctx: &egui::Context, task: impl FnOnce() -> Result<T, String> + Send + 'static) {
        if self.pending.is_some() {
            return;
        }
        let (send, receive) = mpsc::channel();
        let ctx = ctx.clone();
        match thread::Builder::new().name("ysm-chatgpt-settings".into()).spawn(move || {
            let _ = send.send(task());
            ctx.request_repaint();
        }) {
            Ok(_) => self.pending = Some(receive),
            Err(error) => self.value = Some(Err(error.to_string())),
        }
    }

    fn poll(&mut self) {
        let Some(rx) = &self.pending else { return };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("Settings worker stopped.".into()),
        };
        self.pending = None;
        self.value = Some(result);
    }
}

enum TestState {
    Idle,
    Running,
    Passed(String),
    Failed(String),
}

pub struct SettingsDialog {
    tab: Tab,
    account: Background<bool>,
    signing_in: bool,
    usage: Background<TokenUsage>,
    refresh_usage: Instant,
    original: AppSettings,
    working: AppSettings,
    original_port: String,
    port_text: String,
    show_password: bool,
    test: TestState,
    validation: Option<String>,
    /// The connection cannot be tested in demo mode; say so instead of failing oddly.
    demo: bool,
}

impl SettingsDialog {
    pub fn new(current: &AppSettings, demo: bool) -> Self {
        let port = current.database.port.to_string();
        Self {
            tab: Tab::General,
            account: Background::default(),
            signing_in: false,
            usage: Background::default(),
            refresh_usage: Instant::now(),
            original: current.clone(),
            working: current.clone(),
            original_port: port.clone(),
            port_text: port,
            show_password: false,
            test: TestState::Idle,
            validation: None,
            demo,
        }
    }

    pub fn on_event(&mut self, event: &Event) {
        if let Event::ConnectionTested(result) = event {
            self.test = match result {
                Ok(server) => TestState::Passed(server.clone()),
                Err(error) => TestState::Failed(error.message.clone()),
            };
        }
    }

    fn is_dirty(&self) -> bool {
        self.working != self.original || self.port_text.trim() != self.original_port
    }

    /// Copies the port text into the settings; returns a message when the form is invalid.
    fn validate(&mut self) -> Option<String> {
        let database = &mut self.working.database;
        match self.port_text.trim().parse::<u16>() {
            Ok(port) if port > 0 => database.port = i32::from(port),
            _ => return Some("Port must be a number between 1 and 65535.".to_owned()),
        }
        database.server = database.server.trim().to_owned();
        database.database = database.database.trim().to_owned();
        database.user_id = database.user_id.trim().to_owned();
        self.working.dump_folder_path = self.working.dump_folder_path.trim().to_owned();
        if !database.is_configured() {
            return Some("Server, Database and User ID are required.".to_owned());
        }
        None
    }

    pub fn show(&mut self, ctx: &egui::Context, id: egui::Id, env: &mut DialogContext<'_>) -> bool {
        let mut save = false;
        let mut cancelled = false;

        let outcome = modal::show(ctx, id, icons::SETTINGS, color::ACCENT_BRIGHT, "Settings", 560.0, |ui| {
            ui.spacing_mut().item_spacing.y = space::MD;
            let tabs = [
                widgets::Segment {
                    icon: icons::SETTINGS,
                    label: "General",
                    tooltip: "Database connection and client assets",
                },
                widgets::Segment {
                    icon: icons::ASSISTANT,
                    label: "ChatGPT",
                    tooltip: "ChatGPT account and editor token usage",
                },
            ];
            let selected = usize::from(self.tab == Tab::ChatGpt);
            if let Some(index) = widgets::segmented(ui, &tabs, selected, 124.0) {
                self.tab = if index == 0 { Tab::General } else { Tab::ChatGpt };
                if self.tab == Tab::ChatGpt {
                    self.refresh_usage = Instant::now();
                    if !self.signing_in {
                        self.account.start(ctx, assistant::login_status);
                    }
                }
            }
            if self.tab == Tab::ChatGpt {
                self.chatgpt_tab(ui);
            } else {
                self.general_tab(ui, env);
            }

            let dirty = self.is_dirty();
            modal::footer(ui, |ui| {
                let close = self.tab == Tab::ChatGpt && !dirty;
                if widgets::button(ui, icons::CLOSE, if close { "Close" } else { "Cancel" }).clicked() {
                    cancelled = true;
                }
                if !close {
                    let clicked = widgets::primary_button_enabled(ui, dirty, icons::SAVE, "Save").clicked();
                    if clicked || (self.tab == Tab::General && dirty && modal::enter_pressed(ui)) {
                        self.validation = self.validate();
                        save = self.validation.is_none();
                        if !save {
                            self.tab = Tab::General;
                        }
                    }
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if dirty {
                        ui.label(widgets::caption("Unsaved changes"));
                    }
                });
            });
        });

        if save {
            env.actions.push(Action::ApplySettings(Box::new(self.working.clone())));
            return false;
        }
        // Escape and a click outside only close a dialog with nothing to lose.
        !(cancelled || (outcome.dismissed && !self.is_dirty()))
    }

    fn general_tab(&mut self, ui: &mut Ui, env: &mut DialogContext<'_>) {
        widgets::section_title(ui, "Database");
        self.database_form(ui, env);

        ui.add_space(space::XS);
        widgets::divider(ui);
        ui.add_space(space::XS);

        widgets::section_title(ui, "Client dump folder");
        widgets::form_row(ui, "Folder", |ui| {
            ui.add(widgets::sized_text_field(&mut self.working.dump_folder_path, FIELD_WIDTH));
            if widgets::button(ui, icons::FOLDER, "Browse").clicked()
                && let Some(folder) = rfd::FileDialog::new().set_title("Select dump folder").pick_folder()
            {
                self.working.dump_folder_path = folder.to_string_lossy().into_owned();
            }
        });
        help(ui, "Scanned recursively for summon and skill images (png, jpg, bmp, webp, tga, dds).");

        if let Some(message) = &self.validation {
            widgets::form_note(ui, |ui| modal::note(ui, icons::WARNING, message, color::DANGER));
        }
    }

    fn chatgpt_tab(&mut self, ui: &mut Ui) {
        self.account.poll();
        self.usage.poll();
        if self.account.pending.is_none() {
            self.signing_in = false;
        }
        let now = Instant::now();
        if now >= self.refresh_usage && self.usage.pending.is_none() {
            self.usage.start(ui.ctx(), || assistant_usage::totals().map_err(|e| e.to_string()));
            self.refresh_usage = now + USAGE_REFRESH;
        }
        ui.ctx()
            .request_repaint_after(self.refresh_usage.saturating_duration_since(now).max(Duration::from_millis(250)));
        widgets::section_title(ui, "Account");
        widgets::form_row(ui, "Status", |ui| {
            if self.account.pending.is_some() {
                ui.spinner();
                ui.label(if self.signing_in { "Waiting for browser sign-in…" } else { "Checking sign-in…" });
            } else if matches!(self.account.value, Some(Ok(true))) {
                ui.label(RichText::new(format!("{}  Signed in with ChatGPT", icons::SUCCESS)).color(color::SUCCESS));
            } else {
                ui.label(if matches!(self.account.value, Some(Err(_))) { "Unavailable" } else { "Signed out" });
                if widgets::button(ui, icons::CONNECTION, "Sign in with ChatGPT").clicked() {
                    self.signing_in = true;
                    self.account.start(ui.ctx(), || assistant::login().map(|()| true));
                }
            }
            if widgets::icon_button_enabled(
                ui,
                self.account.pending.is_none(),
                icons::REFRESH,
                "Refresh account status",
            )
            .clicked()
            {
                self.account.start(ui.ctx(), assistant::login_status);
                self.refresh_usage = now;
            }
        });
        if let Some(Err(error)) = &self.account.value
            && self.account.pending.is_none()
        {
            widgets::form_note(ui, |ui| {
                ui.colored_label(color::DANGER, error);
            });
        }
        widgets::form_row(ui, "Model", |ui| {
            ui.monospace(assistant::MODEL);
        });
        widgets::divider(ui);
        widgets::section_title(ui, "Token usage");
        ui.label(widgets::caption("Cumulative usage by this editor on your user profile."));
        match self.usage.value.as_ref() {
            Some(Ok(usage)) => {
                let total = u128::from(usage.input) + u128::from(usage.output);
                for (label, value) in [
                    ("Total tokens", total),
                    ("Input", u128::from(usage.input)),
                    ("Cached input", u128::from(usage.cached_input)),
                    ("Output", u128::from(usage.output)),
                ] {
                    widgets::form_row(ui, label, |ui| {
                        ui.monospace(grouped_count(value));
                    });
                }
                ui.label(widgets::caption("Input includes cached tokens."));
            }
            Some(Err(error)) => {
                ui.colored_label(color::DANGER, format!("Could not read token usage: {error}"));
            }
            None => {
                ui.spinner();
            }
        }
    }

    fn database_form(&mut self, ui: &mut Ui, env: &mut DialogContext<'_>) {
        let database = &mut self.working.database;
        let mut edited = false;

        widgets::form_row(ui, "Engine", |ui| {
            let previous = database.engine;
            egui::ComboBox::from_id_salt("database_engine").selected_text(previous.label()).show_ui(ui, |ui| {
                for engine in [DatabaseEngine::SqlServer, DatabaseEngine::MariaDb] {
                    ui.selectable_value(&mut database.engine, engine, engine.label());
                }
            });
            if database.engine != previous {
                if self.port_text.trim() == previous.default_port().to_string() {
                    self.port_text = database.engine.default_port().to_string();
                }
                edited = true;
            }
        });
        widgets::form_row(ui, "Server", |ui| {
            let field =
                widgets::sized_text_field(&mut database.server, FIELD_WIDTH).hint_text("Host name or IP address");
            edited |= ui.add(field).changed();
        });
        widgets::form_row(ui, "Port", |ui| {
            edited |= ui.add(widgets::sized_text_field(&mut self.port_text, PORT_WIDTH)).changed();
        });
        widgets::form_row(ui, "Database", |ui| {
            edited |= ui.add(widgets::sized_text_field(&mut database.database, FIELD_WIDTH)).changed();
        });
        widgets::form_row(ui, "User ID", |ui| {
            edited |= ui.add(widgets::sized_text_field(&mut database.user_id, FIELD_WIDTH)).changed();
        });
        widgets::form_row(ui, "Password", |ui| {
            // Narrower by the reveal button, so the row ends where the other fields end.
            let width = FIELD_WIDTH - theme::CONTROL_HEIGHT - space::SM;
            let field = widgets::sized_text_field(&mut database.password, width).password(!self.show_password);
            edited |= ui.add(field).changed();
            let (icon, hint) =
                if self.show_password { (icons::HIDE, "Hide password") } else { (icons::SHOW, "Show password") };
            if widgets::icon_button(ui, icon, hint).clicked() {
                self.show_password = !self.show_password;
            }
        });
        help(ui, "Stored in plain text in settings.json under %LOCALAPPDATA%\\YSMSummonEditor.");

        widgets::form_row(ui, "Trust server certificate", |ui| {
            edited |= widgets::toggle(ui, &mut database.trust_server_certificate, "Trust server certificate")
                .on_hover_text("Accept the server's certificate without validating it; usual for a local server.")
                .changed();
        });

        if edited {
            self.test = TestState::Idle;
            self.validation = None;
        }

        widgets::form_row(ui, "", |ui| {
            let running = matches!(self.test, TestState::Running);
            let label = if running { "Testing…" } else { "Test connection" };
            let test = widgets::button_enabled(ui, !running && !self.demo, icons::CONNECTION, label)
                .on_disabled_hover_text(if self.demo { "Not available in demo mode" } else { "Test in progress" });
            if test.clicked() {
                self.validation = self.validate();
                if self.validation.is_none() {
                    self.test = TestState::Running;
                    env.actions.push(Action::Command(Command::TestConnection(self.working.database.clone())));
                }
            }
            match &self.test {
                TestState::Idle => {}
                TestState::Running => {
                    ui.spinner();
                }
                TestState::Passed(server) => {
                    ui.label(RichText::new(format!("{}  Connected", icons::SUCCESS)).color(color::SUCCESS))
                        .on_hover_text(server.as_str());
                }
                TestState::Failed(error) => {
                    ui.label(RichText::new(format!("{}  Failed", icons::ERROR)).color(color::DANGER))
                        .on_hover_text(error.as_str());
                }
            }
        });
        if let TestState::Failed(error) = &self.test {
            // The first line says what went wrong; the tooltip above holds the rest.
            let first_line = error.lines().next().unwrap_or_default();
            widgets::form_note(ui, |ui| {
                ui.add(egui::Label::new(widgets::caption(first_line).color(color::DANGER)).wrap());
            });
        }
    }
}

fn grouped_count(count: u128) -> String {
    let digits = count.to_string();
    let mut number = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            number.push(',');
        }
        number.push(digit);
    }
    number
}

/// Help text under the control of the row above it.
fn help(ui: &mut Ui, text: &str) {
    ui.add_space(-space::SM);
    widgets::form_note(ui, |ui| {
        ui.add(egui::Label::new(widgets::caption(text)).wrap());
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::textures::TextureStore;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{By, Queryable};

    #[test]
    fn chatgpt_shows_reported_totals_and_preserves_connection_edits() {
        let mut dialog = SettingsDialog::new(&AppSettings::default(), true);
        dialog.tab = Tab::ChatGpt;
        dialog.working.database.server = "edited host".into();
        dialog.account.value = Some(Ok(true));
        dialog.usage.value = Some(Ok(TokenUsage { input: 20_000, cached_input: 5_000, output: 300 }));
        dialog.refresh_usage = Instant::now() + Duration::from_secs(3600);
        let mut textures = None;
        let session = Default::default();
        let hover = Default::default();
        let mut harness = Harness::builder().with_size([1024.0, 700.0]).build_ui_state(
            move |ui, dialog: &mut SettingsDialog| {
                let ctx = ui.ctx();
                let Some(textures) = &mut textures else {
                    crate::theme::apply(ctx);
                    textures = Some(TextureStore::new(ctx));
                    return;
                };
                let mut env =
                    DialogContext { session: &session, hover_tooltips: &hover, textures, actions: &mut Vec::new() };
                dialog.show(ctx, egui::Id::new("settings-test"), &mut env);
            },
            dialog,
        );
        harness.run_steps(4);
        for label in [assistant::MODEL, "20,300", "20,000", "5,000", "300", "Input includes cached tokens."] {
            let rect = harness.get(By::new().role(egui::accesskit::Role::Label).value(label)).rect();
            assert!(rect.left() >= 0.0 && rect.right() <= 1024.0 && rect.top() >= 0.0 && rect.bottom() <= 700.0);
        }
        harness.get_by_label("General").click_accesskit();
        harness.run_steps(3);
        assert!(harness.state().tab == Tab::General);
        assert_eq!(harness.state().working.database.server, "edited host");
        assert!(harness.state().is_dirty());
    }
}
