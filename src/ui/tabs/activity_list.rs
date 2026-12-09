use std::sync::Arc;

use deimos_data::activity::SActivity;
use egui::{Color32, CornerRadius, FontId, Rect, Stroke, TextStyle, Vec2, include_image, vec2};
use google_material_symbols::GoogleMaterialSymbols;
use tiger_parse::TigerReadable;
use tiger_pkg::{TagHash, package_manager};

use crate::{
    app::SharedData,
    ui::{
        tabs::{Tab, TabResult, activity::ActivityTab},
        util::DButton,
    },
};

pub struct ActivityListTab {
    shared_state: Arc<SharedData>,

    activities: Vec<Activity>,

    category: ActivityCategory,
    show_ambient: bool,
}

impl ActivityListTab {
    pub fn new(shared_state: &Arc<SharedData>) -> Self {
        let mut activities = vec![];

        for (activity_string, tag) in
            package_manager().get_named_tags_by_class(SActivity::ID.unwrap())
        {
            let Some((destination, activity)) = activity_string.split_once(".") else {
                continue;
            };

            activities.push(Activity {
                title: format!("{activity} ({destination})"),
                name: activity.to_string(),
                package_name: package_manager()
                    .package_paths
                    .get(&tag.pkg_id())
                    .map_or_else(|| "???".to_string(), |p| p.name.clone()),
                tag,
            });
        }

        Self {
            shared_state: shared_state.clone(),
            activities,
            category: ActivityCategory::Expeditions,
            show_ambient: false,
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) -> TabResult {
        let mut result = TabResult::Continue;

        egui::Panel::left("activity category list").show(ui, |ui| {
            ui.style_mut().text_styles.insert(
                TextStyle::Body,
                FontId::new(24.0, egui::FontFamily::Name("khinterference".into())),
            );

            for category in ActivityCategory::VARIANTS {
                let btn = if category == &self.category {
                    DButton::new_black(category.label())
                } else {
                    DButton::new(category.label())
                };

                if btn.min_size(vec2(320.0, 32.0)).ui(ui).clicked() {
                    self.category = *category;
                }
            }
        });

        egui::CentralPanel::default().show(ui, |ui: &mut egui::Ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(8.0);
            if self.category == ActivityCategory::All {
                ui.horizontal(|ui| {
                    ui.style_mut().interaction.tooltip_delay = 0.0;
                        ui.checkbox(&mut self.show_ambient, "Show ambient activities");
                    let (_,  info_point) = ui.allocate_exact_size(Vec2::splat(16.0),egui::Sense::hover());
                    ui.painter().text(
                        info_point.rect.center(),
                        egui::Align2::CENTER_CENTER,
                        GoogleMaterialSymbols::Info.to_string(),
                        egui::FontId::proportional(16.0),
                        if info_point.hovered() { Color32::WHITE } else { Color32::DARK_GRAY }
                    );
                    if info_point.hovered() {
                        info_point.show_tooltip_text("Ambient activities are used as base for other activities, and generally won't contain gameplay elements");
                    }
                });
            }
            ui.spacing_mut().item_spacing = Vec2::splat(16.0);

            egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for a in self
                        .activities
                        .iter()
                        .filter(|a| self.show_ambient || !a.name.ends_with("ambient"))
                    {
                        if let Some(category_kind) = self.category.kind() && a.kind() != Some(category_kind) {
                            continue;
                        }

                        if let Some(res) = self.activity_card(ui, a) {
                            result = res;
                        }
                    }
                });
            });
        });

        result
    }

    fn activity_card(&self, ui: &mut egui::Ui, activity: &Activity) -> Option<TabResult> {
        let banner_size = vec2(440.0, 136.0) * 1.25;
        let banner = match activity.package_name.as_str() {
            "outpost" => include_image!("../../../assets/ui/maps/outpost.png"),
            "t4_marsh" => include_image!("../../../assets/ui/maps/dire_marsh.png"),
            "perimeter" => include_image!("../../../assets/ui/maps/perimeter.png"),
            "marathon_deck_001" => include_image!("../../../assets/ui/maps/cryo_archive.png"),
            "orbit_goliath" => include_image!("../../../assets/ui/maps/orbit.png"),
            "sanctuary" => include_image!("../../../assets/ui/maps/limbo.png"),
            _ => include_image!("../../../assets/ui/maps/unknown.png"),
        };

        let (rect, mut response) =
            ui.allocate_exact_size(banner_size + vec2(0.0, 36.0), egui::Sense::click());
        response = response.on_hover_cursor(egui::CursorIcon::PointingHand);

        ui.painter().rect(
            rect,
            CornerRadius::same(8),
            Color32::BLACK,
            Stroke::new(
                if response.hovered() { 1.0 } else { 0.0 },
                Color32::DARK_GRAY,
            ),
            egui::StrokeKind::Outside,
        );

        egui::Image::new(banner)
            .corner_radius(CornerRadius {
                ne: 8,
                nw: 8,
                sw: 0,
                se: 0,
            })
            .paint_at(ui, Rect::from_min_size(rect.min, banner_size));

        ui.painter().text(
            rect.min + vec2(8.0, banner_size.y + 18.0),
            egui::Align2::LEFT_CENTER,
            &activity.title,
            egui::FontId::proportional(if activity.title.len() > 24 {
                14.0
            } else {
                16.0
            }),
            Color32::WHITE,
        );

        if response.clicked() {
            match ActivityTab::new(&self.shared_state, activity.tag, activity.name.clone()) {
                Ok(o) => Some(TabResult::Open(Tab::Activity(o))),
                Err(e) => {
                    // TODO(cohae): Report this in UI
                    error!("Failed to load activity {}: {e}", activity.tag);
                    None
                }
            }
        } else {
            None
        }
    }
}

struct Activity {
    /// Text displayed under the card
    title: String,
    /// The raw activity name
    name: String,
    package_name: String,
    tag: TagHash,
}

impl Activity {
    fn kind(&self) -> Option<ActivityKind> {
        let kind = match self.name.to_lowercase().as_str() {
            v if v.starts_with("exp_") || v.contains("expedition") => ActivityKind::Expedition,
            _ => return None,
        };

        Some(kind)
    }
}

#[derive(PartialEq, Eq)]
enum ActivityKind {
    Expedition,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ActivityCategory {
    Expeditions,
    All,
}

impl ActivityCategory {
    const VARIANTS: &[Self] = &[Self::Expeditions, Self::All];

    const fn kind(&self) -> Option<ActivityKind> {
        match self {
            Self::Expeditions => Some(ActivityKind::Expedition),
            Self::All => None,
        }
    }

    fn label(&self) -> String {
        match self {
            Self::Expeditions => {
                format!("{} Expeditions", GoogleMaterialSymbols::Explore)
            }
            Self::All => format!("{} All", GoogleMaterialSymbols::Package2),
        }
    }
}
