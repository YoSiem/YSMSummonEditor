use super::{Change, Preview, SkillCard};
use crate::textures::TextureStore;
use crate::theme::color;
use crate::widgets::{self, game_tooltip};
use eframe::egui::{self, Frame, RichText, Stroke, Ui};

impl Preview {
    pub(in crate::assistant) fn show(&self, ui: &mut Ui, textures: &mut TextureStore) {
        if let Some((name, texture)) = &self.generated
            && !self.skills.iter().any(|s| s.after.icon.as_deref() == Some(name))
        {
            ui.horizontal(|ui| {
                widgets::game_icon(ui, texture.id(), 48.);
                ui.label(name);
            });
        }
        if let Some((name, texture)) = &self.generated
            && !self.skills.iter().any(|s| s.after.icon.as_deref() == Some(name))
        {
            ui.horizontal(|ui| {
                ui.image((texture.id(), egui::Vec2::splat(44.)));
                ui.label(name);
            });
        }
        for skill in &self.skills {
            ui.push_id(("draft-skill", skill.id), |ui| {
                let state_id = ui.make_persistent_id("rank");
                let max = skill.after.ranks.len();
                let mut rank = ui.data_mut(|d| d.get_temp::<usize>(state_id)).unwrap_or(max).clamp(1, max);
                Frame::new()
                    .fill(color::PANEL_BG)
                    .corner_radius(8)
                    .stroke(Stroke::new(1., color::BORDER))
                    .inner_margin(10)
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(if skill.before.is_some() { "Skill edit" } else { "New skill" }).strong(),
                            );
                            ui.label(widgets::caption(format!("#{}", skill.id)));
                            if max > 1 {
                                ui.add(egui::Slider::new(&mut rank, 1..=max).text("Rank").integer());
                            } else {
                                ui.label(widgets::caption("Rank 1"));
                            }
                        });
                        if let Some(before) = &skill.before {
                            ui.columns(2, |cols| {
                                self.skill_button(&mut cols[0], textures, before, rank, "Before");
                                self.skill_button(&mut cols[1], textures, &skill.after, rank, "Proposed");
                            });
                        } else {
                            self.skill_button(ui, textures, &skill.after, rank, "Proposed");
                        }
                        if !skill.changes.is_empty() {
                            show_rows(ui, &skill.changes);
                        }
                    });
                ui.data_mut(|d| d.insert_temp(state_id, rank));
            });
        }
        for (index, section) in self.sections.iter().enumerate() {
            ui.push_id(("comparison", index), |ui| {
                ui.label(RichText::new(&section.title).strong());
                show_rows(ui, &section.rows);
            });
        }
    }

    fn skill_button(&self, ui: &mut Ui, textures: &mut TextureStore, card: &SkillCard, rank: usize, label: &str) {
        let texture = self
            .generated
            .as_ref()
            .filter(|(name, _)| card.icon.as_deref() == Some(name))
            .map(|(_, handle)| handle.id())
            .unwrap_or_else(|| textures.icon(card.icon.as_deref()));
        let resp = ui
            .horizontal(|ui| {
                let icon = widgets::game_icon(ui, texture, 32.);
                let name = ui.vertical(|ui| {
                    let label = ui.label(widgets::caption(label));
                    label.union(ui.label(RichText::new(game_tooltip::plain_skill_name(&card.name)).strong()))
                });
                icon.union(name.inner)
            })
            .inner;
        resp.on_hover_cursor(egui::CursorIcon::Help).on_hover_ui(|ui| {
            let width = ui.ctx().content_rect().width().min(420.) - 30.;
            ui.set_max_width(width);
            if let Some(markup) = card.ranks.get(rank - 1) {
                game_tooltip::render(ui, markup, width, textures);
            }
            if !card.parameters.is_empty() {
                ui.separator();
                for (param, value) in &card.parameters {
                    ui.label(widgets::caption(format!("{param}  {value}")));
                }
            }
            ui.separator();
            ui.label(widgets::caption(format!("Rank {rank} · 1,000 P. Atk / M. Atk / MP · +0 card")));
        });
    }
}

fn show_rows(ui: &mut Ui, rows: &[Change]) {
    if rows.iter().all(|r| r.before.is_some()) && !rows.is_empty() {
        egui::Grid::new(ui.id().with("before-after"))
            .num_columns(3)
            .max_col_width(((ui.available_width() - 36.) / 3.).max(40.))
            .spacing([18., 4.])
            .show(ui, |ui| {
                ui.label("");
                ui.label(widgets::caption("Before"));
                ui.label(widgets::caption("Proposed"));
                ui.end_row();
                for row in rows {
                    ui.label(&row.label);
                    ui.label(RichText::new(row.before.as_deref().unwrap_or_default()).color(color::TEXT_MUTED));
                    ui.label(RichText::new(&row.after).strong().color(color::ACCENT_BRIGHT));
                    ui.end_row();
                }
            });
        return;
    }
    for row in rows {
        ui.horizontal_wrapped(|ui| {
            ui.label(widgets::caption(&row.label));
            if let Some(before) = &row.before {
                ui.label(RichText::new(before).small().color(color::TEXT_MUTED));
                ui.label(widgets::caption("→"));
            }
            ui.label(RichText::new(&row.after).small().color(color::TEXT));
        });
    }
}
