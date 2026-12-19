use std::time::Duration;

use eframe::egui::{self, Align, Color32, Frame, Key, Layout, Margin, Modifiers, RichText, Stroke, Ui, Vec2};

use super::{Chat, Task};
use crate::action::Action;
use crate::state::AppState;
use crate::textures::TextureStore;
use crate::{icons, theme, widgets};

const SURFACE: Color32 = Color32::from_rgb(32, 33, 36);
const INPUT: Color32 = Color32::from_rgb(46, 47, 51);
const BORDER: Color32 = Color32::from_rgb(62, 64, 69);
const QUIET: Color32 = Color32::from_rgb(172, 175, 182);
const INK: Color32 = Color32::from_rgb(242, 243, 245);

fn round_button(ui: &mut Ui, enabled: bool, glyph: &str, hint: &str, primary: bool) -> bool {
    let (fg, bg) = if primary && enabled { (SURFACE, INK) } else { (QUIET, INPUT) };
    let button = egui::Button::new(RichText::new(glyph).size(18.).color(fg))
        .fill(bg)
        .stroke(Stroke::NONE)
        .corner_radius(18)
        .min_size(Vec2::splat(32.));
    ui.add_enabled(enabled, button).on_hover_text(hint).clicked()
}

fn assistant_text(text: &str) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    for (line_number, line) in text.lines().enumerate() {
        let heading = line.starts_with("# ");
        let normal = egui::TextFormat {
            font_id: if heading { theme::bold(17.) } else { egui::FontId::proportional(15.) },
            color: INK,
            ..Default::default()
        };
        if line_number > 0 {
            job.append("\n", 0., normal.clone());
        }
        let mut remaining = line.strip_prefix("# ").unwrap_or(line);
        if let Some(bullet) = remaining.strip_prefix("- ") {
            job.append("•  ", 0., normal.clone());
            remaining = bullet;
        }
        // Style the emphasis and inline code used in gameplay discussions as chunks arrive.
        while let Some((index, marker)) = [("**", remaining.find("**")), ("`", remaining.find('`'))]
            .into_iter()
            .filter_map(|(m, i)| i.map(|i| (i, m)))
            .min_by_key(|(i, _)| *i)
        {
            job.append(&remaining[..index], 0., normal.clone());
            let tail = &remaining[index + marker.len()..];
            let (span, rest) = tail.split_once(marker).unwrap_or((tail, ""));
            let mut style = normal.clone();
            style.font_id = if marker == "**" { theme::bold(15.) } else { egui::FontId::monospace(14.) };
            job.append(span, 0., style);
            remaining = rest;
        }
        job.append(remaining, 0., normal);
    }
    job
}

fn message(ui: &mut Ui, role: &str, text: &str) {
    match role {
        "user" => {
            let width = ui.available_width() * 0.78;
            ui.with_layout(Layout::top_down(Align::Max), |ui| {
                Frame::new().fill(INPUT).corner_radius(16).inner_margin(Margin::symmetric(15, 10)).show(ui, |ui| {
                    ui.set_max_width(width);
                    ui.add(egui::Label::new(RichText::new(text).size(15.).color(INK)).halign(Align::Min).wrap());
                });
            });
        }
        "assistant" => {
            ui.add(egui::Label::new(assistant_text(text)).wrap());
        }
        "error" => {
            ui.label(RichText::new(text).color(theme::color::DANGER));
        }
        _ => {
            ui.label(RichText::new(text).small().color(QUIET));
        }
    }
    ui.add_space(10.);
}

fn run_progress(ui: &mut Ui, report: &super::task_run::RunReport) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(&report.status).strong());
        if report.revision > 0 {
            ui.label(RichText::new(format!("Revision {}", report.revision)).small().color(QUIET));
        }
    });
    let working = matches!(report.status.as_str(), "Starting" | "Working");
    egui::CollapsingHeader::new("Task progress").id_salt("agent-steps").default_open(working).show(ui, |ui| {
        ui.label(&report.goal);
        for (i, step) in report.steps.iter().enumerate() {
            ui.label(format!("{}. {}", i + 1, step));
        }
        if !report.events.is_empty() {
            ui.collapsing("Activity", |ui| {
                for event in &report.events {
                    ui.label(event);
                }
            });
        }
    });
    if !report.checks.is_empty() {
        let passed = report.checks.iter().filter(|c| c.passed).count();
        egui::CollapsingHeader::new(format!("Verification · {passed}/{} checks passed", report.checks.len()))
            .id_salt("task-checks")
            .default_open(passed != report.checks.len())
            .show(ui, |ui| {
                for check in &report.checks {
                    let label = if check.passed { "Pass" } else { "Fail" };
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(label).strong().color(if check.passed {
                            theme::color::SUCCESS
                        } else {
                            theme::color::DANGER
                        }));
                        ui.label(&check.path);
                    });
                    let actual = check.actual.as_ref().map_or_else(|| "missing".into(), ToString::to_string);
                    if check.passed {
                        ui.label(RichText::new(actual).small().color(QUIET));
                    } else {
                        ui.label(format!("Expected {} · observed {actual}", check.expected));
                    }
                }
            });
    }
}

impl Chat {
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        state: &AppState,
        textures: &mut TextureStore,
        actions: &mut Vec<Action>,
    ) {
        self.poll(ctx);
        if self.job.is_some() {
            ctx.request_repaint_after(Duration::from_millis(40));
        }
        if !self.open {
            return;
        }
        let screen = ctx.content_rect();
        let width = (screen.width() * 0.64).clamp(380., 740.);
        let height = (screen.height() * 0.83).clamp(450., 780.);
        let frame = Frame::window(&ctx.global_style())
            .fill(SURFACE)
            .corner_radius(19)
            .stroke(Stroke::new(1., BORDER))
            .inner_margin(Margin::symmetric(22, 16));
        egui::Window::new("Summon assistant")
            .id(egui::Id::new("summon-chat-desktop"))
            .default_pos(screen.center() - egui::vec2(width, height) * 0.5)
            .fade_in(false)
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .frame(frame)
            .show(ctx, |ui| {
                ui.set_width(width);
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                ui.spacing_mut().item_spacing.y = 6.;
                let target = state.session.chain().and_then(|c| c.stage(state.active_stage));
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icons::ASSISTANT).size(22.).color(INK));
                    ui.label(RichText::new("Summon assistant").font(theme::bold(18.)).color(INK));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if round_button(ui, true, icons::CLOSE, "Close chat", false) {
                            self.open = false;
                        }
                        ui.menu_button(egui_phosphor::regular::DOTS_THREE, |ui| {
                            let enabled = !self.busy() && target.is_some();
                            if ui.add_enabled(enabled, egui::Button::new("Resume last task")).clicked() {
                                ui.close();
                                actions.push(Action::ResumeAssistant);
                            }
                            if ui
                                .add_enabled(
                                    !self.busy() && state.connection.is_ready(),
                                    egui::Button::new("Import draft…"),
                                )
                                .clicked()
                            {
                                ui.close();
                                if let Some(path) =
                                    rfd::FileDialog::new().add_filter("YSM draft", &["json"]).pick_file()
                                {
                                    actions.push(Action::ImportAssistant(path));
                                }
                            }
                        });
                        if round_button(ui, !self.busy() && !self.messages.is_empty(), icons::EDIT, "New chat", false) {
                            *self = Self { open: true, ..Default::default() };
                        }
                    });
                });
                let subtitle = target.map_or_else(
                    || "Select a summon in the editor".into(),
                    |s| format!("{}  ·  Form {}  ·  Tree {}", s.summon_name, state.active_stage, state.active_slot),
                );
                ui.label(RichText::new(subtitle).small().color(QUIET));
                ui.add_space(3.);
                ui.painter().hline(ui.min_rect().x_range(), ui.cursor().top(), Stroke::new(1., BORDER));

                let view_height = height - 196.;
                egui::ScrollArea::vertical()
                    .id_salt("chat-thread")
                    .stick_to_bottom(true)
                    .max_height(view_height)
                    .min_scrolled_height(view_height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add_space(16.);
                        if self.messages.is_empty() {
                            ui.add_space((view_height * 0.30).max(12.));
                            ui.vertical_centered(|ui| {
                                ui.label(RichText::new(icons::ASSISTANT).size(34.).color(INK));
                                ui.add_space(4.);
                                ui.label(
                                    RichText::new("What would you like to change?").font(theme::bold(23.)).color(INK),
                                );
                                ui.label(RichText::new("Design skills, tune stats, or create a summon.").color(QUIET));
                            });
                        }
                        for (index, m) in self.messages.iter().enumerate() {
                            message(ui, m.role, &m.text);
                            if let Some(report) = &m.run {
                                ui.push_id(("run", index), |ui| run_progress(ui, report));
                            }
                            if let Some(a) = &m.attachment {
                                ui.push_id(("design", index), |ui| {
                                    ui.label(RichText::new(&a.design.title).strong());
                                    a.preview.show(ui, textures);
                                });
                            }
                        }
                        if !self.streaming.is_empty() {
                            message(ui, "assistant", &self.streaming);
                        }
                        if let Some(a) = &self.live_design {
                            ui.push_id(("design", self.messages.len()), |ui| {
                                ui.label(RichText::new(&a.design.title).strong());
                                a.preview.show(ui, textures);
                            });
                        }
                        if self.busy() {
                            ui.horizontal(|ui| {
                                ui.add(egui::Spinner::new().size(14.).color(QUIET));
                                let status = if self.pending_context.is_some() {
                                    "Reading game data…"
                                } else if let Some(tool) = self.current_tool.as_deref() {
                                    match tool {
                                        "find_summons" => "Finding comparable summons…",
                                        "inspect_selection" => "Reading staged game data…",
                                        "inspect_summon" => "Comparing stats and skill trees…",
                                        "search_skills" => "Searching for skill templates…",
                                        "inspect_skills" => "Reading skill mechanics…",
                                        _ => "Building inline preview…",
                                    }
                                } else if matches!(&self.job, Some((Task::Prepare, _))) {
                                    "Preparing changes…"
                                } else {
                                    "Replying…"
                                };
                                ui.label(RichText::new(status).small().color(QUIET));
                            });
                        }
                        if let Some(report) = &self.run_report {
                            run_progress(ui, report);
                        }
                        if self.proposal.is_some() {
                            self.review(ui, actions);
                        }
                        ui.add_space(4.);
                    });
                ui.add_space(7.);
                Frame::new().fill(INPUT).corner_radius(19).inner_margin(Margin::symmetric(13, 9)).show(ui, |ui| {
                    let input_id = ui.make_persistent_id("assistant-message");
                    let enter = ui.memory(|m| m.has_focus(input_id))
                        && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
                    egui::ScrollArea::vertical().id_salt("compose-scroll").max_height(66.).show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut self.draft)
                                .id(input_id)
                                .desired_width(f32::INFINITY)
                                .return_key(egui::KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter))
                                .desired_rows(1)
                                .frame(Frame::NONE)
                                .hint_text("Message the summon assistant"),
                        );
                    });
                    let ready = target.is_some() && !state.chain_loading && state.connection.is_ready();
                    ui.horizontal(|ui| {
                        ui.add_enabled_ui(!self.busy(), |ui| {
                            ui.selectable_value(&mut self.agent_mode, false, "Discuss")
                                .on_hover_text("Explore ideas and preview designs");
                            ui.selectable_value(&mut self.agent_mode, true, "Agent")
                                .on_hover_text("Plan, edit a private draft and check the result");
                        });
                        ui.label(RichText::new("GPT-6.2 Sol").small().color(QUIET));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let send = ready && !self.busy() && !self.draft.trim().is_empty();
                            if self.busy()
                                && widgets::button_enabled(
                                    ui,
                                    !self.cancel.load(std::sync::atomic::Ordering::Acquire),
                                    icons::CLOSE,
                                    "Stop",
                                )
                                .clicked()
                            {
                                self.stop();
                            }
                            let submit = if self.agent_mode {
                                !self.busy()
                                    && widgets::primary_button_enabled(
                                        ui,
                                        send,
                                        icons::ARROW_RIGHT,
                                        if self
                                            .previous_task(state)
                                            .is_some_and(|r| r.status == "Awaiting your decision")
                                        {
                                            "Continue task"
                                        } else {
                                            "Run task"
                                        },
                                    )
                                    .clicked()
                            } else {
                                !self.busy()
                                    && round_button(ui, send, egui_phosphor::regular::ARROW_UP, "Send · Enter", true)
                            };
                            if submit || (enter && send) {
                                actions.push(Action::AskAssistant);
                                ui.memory_mut(|m| m.request_focus(input_id));
                            }
                            if self.can_prepare()
                                && widgets::button_enabled(ui, ready, icons::CHANGES, "Prepare changes").clicked()
                            {
                                actions.push(Action::PrepareAssistant);
                            }
                        });
                    });
                });
                ui.add_space(2.);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("ChatGPT can read game records to answer your messages.").small().color(QUIET),
                    );
                });
            });
    }

    fn review(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let Some(p) = &self.proposal else {
            return;
        };
        let mut dismiss = false;
        Frame::new().stroke(Stroke::new(1., BORDER)).corner_radius(14).inner_margin(12).show(ui, |ui| {
            ui.set_min_width((ui.available_width() - 1.).max(100.));
            ui.label(RichText::new("Review changes").font(theme::bold(16.)).color(INK));
            egui::ScrollArea::vertical().id_salt("proposal-diff").max_height(142.).show(ui, |ui| {
                for row in &p.review {
                    ui.label(RichText::new(format!("{} · {}", row.target, row.field)).strong());
                    if row.before.is_empty() {
                        ui.label(&row.after);
                    } else {
                        ui.label(format!("{} → {}", row.before, row.after));
                    }
                }
                ui.collapsing("Operation details", |ui| {
                    for op in &p.design.operations {
                        ui.monospace(op.to_string());
                    }
                });
            });
            ui.horizontal(|ui| {
                if widgets::primary_button(ui, icons::CHECK, "Stage proposal").clicked() {
                    actions.push(Action::ApplyAssistant);
                }
                if widgets::button(ui, icons::SQL_FILE, "Export draft").clicked()
                    && let Some(path) = rfd::FileDialog::new()
                        .add_filter("YSM draft", &["json"])
                        .set_file_name("summon.ysm.json")
                        .save_file()
                {
                    actions.push(Action::ExportAssistant(path));
                }
                dismiss = widgets::button(ui, icons::CLOSE, "Dismiss").clicked();
            });
        });
        if dismiss {
            self.proposal = None;
            self.note("editor", "Proposal dismissed without staging.".into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{By, Queryable};

    #[test]
    fn long_messages_fit_the_conversation_column() {
        let user = "This is a deliberately long game-design message. ".repeat(16);
        let mut chat = Chat { open: true, ..Default::default() };
        chat.note("user", user.clone());
        chat.note("assistant", "Reply fits inside the conversation.".into());
        let state = AppState::new(Default::default(), true);
        let mut textures = None;
        let mut harness = Harness::builder().with_size([1280., 820.]).build_ui_state(
            move |ui, chat: &mut Chat| {
                let Some(textures) = &mut textures else {
                    crate::theme::apply(ui.ctx());
                    textures = Some(TextureStore::new(ui.ctx()));
                    return;
                };
                chat.show(ui.ctx(), &state, textures, &mut Vec::new());
            },
            chat,
        );
        harness.run_steps(5);
        let bounds = |value: &str| harness.get(By::new().role(egui::accesskit::Role::Label).value(value)).rect();
        let title = bounds("Summon assistant");
        let ask = bounds(&user);
        let reply = bounds("Reply fits inside the conversation.");
        assert!(ask.width() < 650. && ask.left() >= title.left() - 35., "{ask:?} {title:?}");
        assert!((reply.left() - title.left()).abs() < 40., "{reply:?} {title:?}");
    }
}
