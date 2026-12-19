//! Rich rendering of the game's tooltip markup.

use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};

use eframe::egui::text::{CCursor, CharIndex, LayoutJob, TextFormat};
use eframe::egui::{self, Color32, FontFamily, FontId, RichText, Stroke, Ui};
use ysm_core::model::SkillDisplay;
use ysm_core::random_group::RandomSkillGroup;
use ysm_core::session::{EditSession, GroupState};
use ysm_core::skill_tooltip::SkillTooltipView;
use ysm_core::tooltip;

use crate::action::Action;
use crate::dialogs::next_generation;
use crate::textures::TextureStore;
use crate::theme::{self, color};
use crate::worker::{Outcome, SkillHoverKey};

const TOOLTIP_WIDTH: f32 = 460.0;
const BODY_SIZE: f32 = 13.0;
const HOVER_CACHE_SIZE: usize = 128;
const MAX_PENDING_HOVERS: usize = 4;

#[derive(Default)]
pub struct HoverTooltips {
    pending: HashMap<SkillHoverKey, u64>,
    ready: VecDeque<(SkillHoverKey, Outcome<SkillTooltipView>)>,
}

impl HoverTooltips {
    pub fn clear(&mut self) {
        self.pending.clear();
        self.ready.clear();
    }

    pub fn invalidate_skill(&mut self, skill_id: i32) {
        self.pending.retain(|key, _| key.skill_id != skill_id);
        self.ready.retain(|(key, _)| key.skill_id != skill_id);
    }

    fn get(&self, key: SkillHoverKey) -> Option<&Outcome<SkillTooltipView>> {
        self.ready.iter().find(|(cached, _)| *cached == key).map(|(_, result)| result)
    }

    fn needs_request(&self, key: SkillHoverKey) -> bool {
        self.pending.len() < MAX_PENDING_HOVERS && !self.pending.contains_key(&key) && self.get(key).is_none()
    }

    pub fn begin(&mut self, key: SkillHoverKey) -> Option<u64> {
        if !self.needs_request(key) {
            return None;
        }
        let generation = next_generation();
        self.pending.insert(key, generation);
        Some(generation)
    }

    pub fn complete(&mut self, key: SkillHoverKey, generation: u64, result: Outcome<SkillTooltipView>) {
        if self.pending.get(&key) != Some(&generation) {
            return;
        }
        self.pending.remove(&key);
        if self.ready.len() == HOVER_CACHE_SIZE {
            self.ready.pop_front();
        }
        self.ready.push_back((key, result));
    }
}

/// Removes formatting tags from a skill name while retaining literal annotations.
pub fn plain_skill_name(name: &str) -> Cow<'_, str> {
    if !name.contains('<') {
        return Cow::Borrowed(name);
    }

    let mut plain = String::with_capacity(name.len());
    let mut remaining = name;
    while let Some((prefix, tail)) = remaining.split_once('<') {
        let Some((token, rest)) = tail.split_once('>') else {
            break;
        };
        plain.push_str(prefix);
        let tag = token.trim().to_ascii_lowercase();
        let color_tag = tag.strip_prefix('/').unwrap_or(&tag);
        let is_color = color_tag.starts_with('#') && tooltip::parse_hex_color(color_tag).is_some();
        let is_size = tag
            .strip_prefix("size:")
            .or_else(|| tag.strip_prefix("size="))
            .and_then(|value| value.trim().parse::<f32>().ok())
            .is_some_and(|size| size.is_finite() && size > 0.0);
        if matches!(tag.as_str(), "br" | "br/" | "/br") {
            plain.push(' ');
        } else if !(is_color || is_size || matches!(tag.as_str(), "b" | "/b" | "i" | "/i" | "u" | "/u" | "/size")) {
            plain.push('<');
            plain.push_str(token);
            plain.push('>');
        }
        remaining = rest;
    }
    plain.push_str(remaining);
    Cow::Owned(plain.trim().to_owned())
}

/// Draws rich text with inline element symbols from the client dump.
pub fn render(ui: &mut Ui, markup: &str, wrap_width: f32, textures: &mut TextureStore) {
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap_width;
    let mut length = 0;
    let mut icons = Vec::new();

    for segment in tooltip::parse(markup) {
        let text_color = segment
            .color_hex
            .as_deref()
            .and_then(tooltip::parse_hex_color)
            .map_or(color::TEXT, |[r, g, b, a]| Color32::from_rgba_unmultiplied(r, g, b, a));
        let size = segment.font_size.map_or(BODY_SIZE, |size| (size * 1.2).clamp(4.0, 28.0));
        let family = if segment.bold { theme::bold_family() } else { FontFamily::Proportional };
        let format = TextFormat {
            font_id: FontId::new(size, family),
            color: text_color,
            italics: segment.italic,
            underline: if segment.underline { Stroke::new(1.0, text_color) } else { Stroke::NONE },
            ..Default::default()
        };
        let text = match segment.element_icon {
            Some(element) => {
                if let Some(texture) = textures.tooltip_element(element) {
                    icons.push((length, texture, size));
                    "\u{2003}"
                } else {
                    "◆"
                }
            }
            None => &segment.text,
        };
        length += text.chars().count();
        job.append(text, 0.0, format);
    }
    if icons.is_empty() {
        ui.label(job);
        return;
    }
    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
    let text = ui.add(egui::Label::new(galley.clone()).selectable(false));
    for (index, texture, size) in icons {
        let position = galley.pos_from_cursor(CCursor { index: CharIndex(index), prefer_next_row: true });
        let center = text.rect.min + egui::vec2(position.left() + size / 2.0, position.center().y);
        let rect = egui::Rect::from_center_size(center, egui::Vec2::splat(size));
        let uv = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
        ui.painter().image(texture, rect, uv, Color32::WHITE);
    }
}

/// Tooltip contents for a skill. The worker resolves the game formula on demand.
pub fn skill(
    ui: &mut Ui,
    key: SkillHoverKey,
    display: Option<&SkillDisplay>,
    cache: &HoverTooltips,
    textures: &mut TextureStore,
    actions: &mut Vec<Action>,
) {
    ui.set_max_width(TOOLTIP_WIDTH);
    let skill_id = key.skill_id;
    let name = display.map_or_else(|| format!("Skill {skill_id}"), |d| d.skill_name.clone());
    ui.horizontal(|ui| {
        ui.label(RichText::new(plain_skill_name(&name)).font(theme::bold(theme::BODY_SIZE)));
        ui.label(RichText::new(format!("#{skill_id} · Lv {}", key.level)).color(color::TEXT_MUTED));
    });

    match cache.get(key) {
        Some(Ok(tooltip)) if !tooltip.markup.trim().is_empty() => {
            ui.separator();
            render(ui, &tooltip.markup, TOOLTIP_WIDTH, textures);
            ui.label(
                RichText::new("Preview stats: 1,000 attack and MP, +0 card")
                    .font(theme::caption())
                    .color(color::TEXT_MUTED),
            );
        }
        Some(Ok(_)) => {
            ui.label(RichText::new("This skill has no tooltip text.").color(color::TEXT_MUTED));
        }
        Some(Err(failure)) => {
            ui.label(RichText::new("The game tooltip could not be loaded.").color(color::WARNING))
                .on_hover_text(&failure.message);
        }
        None if display.is_none() => {
            ui.label(RichText::new("This skill does not exist in SkillResource.").color(color::WARNING));
        }
        None => {
            ui.label(RichText::new("Loading game tooltip…").color(color::TEXT_MUTED));
            if let Some(display) = display.filter(|_| cache.needs_request(key)) {
                actions.push(Action::RequestSkillHover(key, display.clone()));
            }
        }
    }
}

/// Tooltip contents for a random group badge: state and candidate skills.
pub fn random_group(ui: &mut Ui, session: &EditSession, group_id: i32) {
    ui.set_max_width(TOOLTIP_WIDTH);
    ui.label(RichText::new(format!("Random group {group_id}")).font(theme::bold(theme::BODY_SIZE)));

    let (state_text, tint) = match session.group_state(group_id) {
        GroupState::Pending => ("Staged — will be written on save", color::DIRTY_MARK),
        GroupState::Loaded => ("Loaded from the database", color::TEXT_MUTED),
        GroupState::MissingInDb => ("Missing in SummonRandomSkillResource", color::WARNING),
        GroupState::Loading => ("Loading…", color::TEXT_MUTED),
    };
    ui.label(RichText::new(state_text).color(tint));

    if let Some(group) = session.overlay_group(group_id) {
        candidates(ui, session, group);
    }
}

fn candidates(ui: &mut Ui, session: &EditSession, group: &RandomSkillGroup) {
    ui.separator();
    ui.label(RichText::new(format!("UseCode: {}", group.use_code())).color(color::TEXT_MUTED));
    if group.skill_ids().is_empty() {
        ui.label(RichText::new("No candidate skills.").color(color::TEXT_MUTED));
        return;
    }
    egui::Grid::new(("group-candidates", group.group_id)).num_columns(2).spacing([10.0, 2.0]).show(ui, |ui| {
        for skill_id in group.skill_ids() {
            ui.label(RichText::new(skill_id.to_string()).color(color::TEXT_MUTED));
            ui.label(plain_skill_name(&session.skill_name(*skill_id)));
            ui.end_row();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staged_edits_ignore_hover_results_from_older_values() {
        let mut cache = HoverTooltips::default();
        let key = SkillHoverKey::new(7, 4);
        let stale = cache.begin(key).unwrap();
        assert!(cache.begin(key).is_none());
        assert!(cache.needs_request(SkillHoverKey::new(7, 5)));
        cache.invalidate_skill(7);
        let current = cache.begin(key).unwrap();
        let view = |text: &str| SkillTooltipView { markup: text.into(), ..Default::default() };
        cache.complete(key, stale, Ok(view("old")));
        assert!(cache.get(key).is_none());
        cache.complete(key, current, Ok(view("new")));
        assert_eq!(cache.get(key).unwrap().as_ref().unwrap().markup, "new");
    }

    #[test]
    fn skill_names_keep_annotations_and_remove_formatting() {
        assert_eq!(
            plain_skill_name("<size:9><B>Hit</B></size> <Physical><BR><#FFA010>Mastery</#FFA010>"),
            "Hit <Physical> Mastery"
        );
        assert_eq!(plain_skill_name("<size=12>Hit</size> <> 5 < 6"), "Hit <> 5 < 6");
    }
}
